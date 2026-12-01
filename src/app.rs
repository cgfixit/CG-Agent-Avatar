//! Menu-bar extra + top-of-screen creature. macOS only.

#![allow(non_snake_case)]

use std::cell::{Cell, RefCell};
use std::ffi::{c_ulong, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityButtonRole, NSAlert, NSAlertFirstButtonReturn, NSAppearance,
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSBackingStoreType, NSBezelStyle, NSButton, NSColor, NSCompositingOperation, NSControl,
    NSControlStateValueOff, NSControlStateValueOn, NSControlTextEditingDelegate, NSEvent,
    NSEventModifierFlags, NSFont, NSImage, NSMenu, NSMenuItem, NSMenuItemValidation,
    NSNormalWindowLevel, NSPanel, NSPasteboard, NSPasteboardContentsOptions,
    NSPasteboardTypeString, NSPopUpButton, NSRunningApplication, NSScreen, NSScrollView,
    NSSecureTextField, NSSquareStatusItemLength, NSStatusBar, NSStatusItem, NSStatusWindowLevel,
    NSTextField, NSTextFieldDelegate, NSTextView, NSView, NSWindow, NSWindowCollectionBehavior,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    ns_string, MainThreadMarker, NSData, NSNotification, NSObject, NSObjectProtocol, NSPoint,
    NSRange, NSRect, NSSize, NSString, NSTimer, NSUserDefaults,
};

use crate::client::{ChatEvent, Client, ClientError, Flow, SessionJar, Status};
use crate::discover;
use crate::display;
use crate::draft::Unanswered;
use crate::harness_setup::{self, BackendDetail, Guide, Phase};
use crate::home;
use crate::memory::Memory;
use crate::mood::{self, Health, Mood};
use crate::ollama::{self, Ollama, OllamaError};
use crate::origin::LoopbackOrigin;
use crate::recall::Recall;
use crate::settings::{Hotkey, OutputStyle, Settings};
use crate::theme;
use crate::turn::Turns;
use crate::validate;

const PNG: &[u8] = include_bytes!("../assets/creature.png");
const BACKEND_HARNESS: u8 = 0;
const BACKEND_OLLAMA: u8 = 1;
const DEFAULT_BACKEND: u8 = BACKEND_OLLAMA;
/// How often the selected backend is checked over the network. Harness counts
/// these against its per-IP API budget (60/min by default), shared with its
/// own console, so this stays well under it.
const POLL_EVERY: Duration = Duration::from_secs(5);
/// How often the mood is re-derived from the last check plus chat state.
const MOOD_EVERY: Duration = Duration::from_millis(250);

// Carbon's global hot key API (HIToolbox/CarbonEvents.h). macOS delivers only
// the one registered combination to this app, so it needs no Accessibility
// permission: Avatar never sees any other keystroke.
#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

/// `EventHandlerUPP`: (EventHandlerCallRef, EventRef, user data) -> OSStatus.
type EventHandler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: EventHandler,
        type_count: c_ulong,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        out_handler: *mut *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: *mut c_void,
        options: u32,
        out_hot_key: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hot_key: *mut c_void) -> i32;
}

const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
/// Fails the registration when another app already holds the combination, so
/// Settings can say so, instead of both apps reacting to one press.
const K_EVENT_HOT_KEY_EXCLUSIVE: u32 = 1;

/// Carbon calls this on the main run loop when the hot key is pressed.
extern "C" fn hotkey_pressed(_call: *mut c_void, _event: *mut c_void, _data: *mut c_void) -> i32 {
    if let Some(mtm) = MainThreadMarker::new() {
        if let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() {
            let () = unsafe { msg_send![&*delegate, toggleTalk: None::<&AnyObject>] };
        }
    }
    0 // noErr
}

struct Shared {
    mood: Mutex<Mood>,
    last_reply: Mutex<String>,
    /// The latest finished model answer, exactly as written to `last_reply`.
    /// **Copy Reply** is offered only while the two match, so any status
    /// note that later replaces the answer turns it off without every writer
    /// of `last_reply` having to clear this.
    last_answer: Mutex<String>,
    pending: Mutex<Option<PendingChat>>,
    /// The message of a turn that ended without an answer, on its way back
    /// to the chat field so Return can send it again.
    unanswered: Unanswered,
    /// Numbers chat turns so **Stop** reaches only the reply in flight.
    turns: Turns,
    /// Direct Ollama's earlier exchanges, sent with each follow-up. Memory
    /// only; **New Chat** and a backend switch forget it.
    memory: Mutex<Memory>,
    pending_login: Mutex<Option<(u64, String, String)>>,
    pending_password_change: Mutex<Option<(u64, String, String)>>,
    in_flight: AtomicBool,
    /// A pending reply has text to show, so `last_reply` holds the reply so
    /// far instead of the previous answer.
    streaming: AtomicBool,
    talking: AtomicBool,
    click: AtomicBool,
    backend: AtomicU8,
    guide: Mutex<Guide>,
    /// The confirmed Harness model, for the panel's backend label. `None`
    /// until a status response names one, and after Harness goes away.
    harness_detail: Mutex<Option<BackendDetail>>,
    /// One in-memory cookie jar for every harness client, so the status
    /// check sees the chat worker's login instead of the pre-login view.
    jar: Arc<SessionJar>,
    /// Set after login or a password change to re-check status right away.
    repoll: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Self {
            mood: Mutex::new(Mood::Asleep),
            last_reply: Mutex::new(String::new()),
            last_answer: Mutex::new(String::new()),
            pending: Mutex::new(None),
            unanswered: Unanswered::default(),
            turns: Turns::default(),
            memory: Mutex::new(Memory::default()),
            pending_login: Mutex::new(None),
            pending_password_change: Mutex::new(None),
            in_flight: AtomicBool::new(false),
            streaming: AtomicBool::new(false),
            talking: AtomicBool::new(false),
            click: AtomicBool::new(false),
            backend: AtomicU8::new(DEFAULT_BACKEND),
            guide: Mutex::new(Guide::default()),
            harness_detail: Mutex::new(None),
            jar: Arc::default(),
            repoll: AtomicBool::new(false),
        }
    }
}

struct PendingChat {
    backend: u8,
    generation: u64,
    message: String,
    style: OutputStyle,
    custom_style: String,
}

struct SettingsWindow {
    window: Retained<NSWindow>,
    style: Retained<NSPopUpButton>,
    custom: Retained<NSTextView>,
    reduce_motion: Retained<NSButton>,
    all_spaces: Retained<NSButton>,
    keep_above: Retained<NSButton>,
    hotkey: Retained<NSPopUpButton>,
    hotkey_status: Retained<NSTextField>,
    error: Retained<NSTextField>,
}

struct Walk {
    x: f64,
    dir: f64,
    t: f64,
    strip_on: bool,
    bubble_on: bool,
    reply_expanded: bool,
    last_mood: Mood,
}

/// Text and height are independent of the creature's animation. Retain them
/// until the reply or thinking state changes; replacing NSTextView's contents
/// on each tick also discards a user's selection.
struct ReplyPresentation {
    raw: String,
    in_flight: bool,
    preview: String,
    full: String,
    heights: (f64, f64),
}

impl ReplyPresentation {
    fn new(metrics: &theme::Metrics) -> Self {
        let full = reply_text("", false);
        Self {
            raw: String::new(),
            in_flight: false,
            preview: fitted_preview("", false, metrics),
            heights: expanded_reply_heights(&full, metrics),
            full,
        }
    }

    fn update(&mut self, reply: &str, in_flight: bool, metrics: &theme::Metrics) -> bool {
        if self.raw == reply && self.in_flight == in_flight {
            return false;
        }
        self.raw.clear();
        self.raw.push_str(reply);
        self.in_flight = in_flight;
        self.preview = fitted_preview(reply, in_flight, metrics);
        self.full = reply_text(reply, in_flight);
        self.heights = expanded_reply_heights(&self.full, metrics);
        true
    }
}

struct OverlayLayout {
    panel: NSRect,
    creature: NSPoint,
    card: NSRect,
    bubble: NSRect,
    button: NSPoint,
    close: NSPoint,
    backend: NSRect,
    style: NSRect,
    settings: NSPoint,
    input: NSRect,
    send: NSPoint,
    text_size: NSSize,
}

impl OverlayLayout {
    fn content_width(bubble_on: bool, metrics: &theme::Metrics) -> f64 {
        if bubble_on {
            metrics.bubble_w
        } else {
            creature_width(metrics)
        }
    }

    // `screen` is the usable visibleFrame, excluding the menu bar and Dock.
    #[allow(clippy::too_many_arguments)]
    fn new(
        screen: NSRect,
        x: f64,
        bob: f64,
        bubble_on: bool,
        reply_expanded: bool,
        reply_height: f64,
        text_height: f64,
        metrics: &theme::Metrics,
    ) -> Self {
        let m = metrics;
        let margin = m.screen_margin;
        let width =
            Self::content_width(bubble_on, m).min((screen.size.width - margin * 2.0).max(1.0));
        let card_y = m.creature_h + m.gap;
        let toolbar_y = card_y + m.padding;
        let reply_y = toolbar_y + m.toolbar_h + m.gap;
        let available_reply_h = (screen.size.height - margin * 2.0 - reply_y - m.padding).max(1.0);
        let visible_reply_h = if reply_expanded {
            reply_height
        } else {
            m.bubble_h
        }
        .min(available_reply_h);
        let height = if bubble_on {
            reply_y + visible_reply_h + m.padding
        } else {
            m.creature_h
        };
        let panel_x = x.clamp(margin, (screen.size.width - width - margin).max(margin));
        let panel_y = if bubble_on {
            screen.size.height - margin - height
        } else {
            screen.size.height - m.strip_h + m.creature_y + bob
        }
        .clamp(0.0, (screen.size.height - height).max(0.0));
        let close_x = width - m.padding - m.action_w;
        let button_x = close_x - m.gap - m.see_more_w;
        let settings_x = button_x - m.gap - m.action_w;
        let style_x = settings_x - m.gap - m.style_w;
        let input_x = creature_width(m) + m.gap;
        let send_x = width - m.action_w;
        let reply_w = (width - m.padding * 2.0).max(1.0);
        Self {
            panel: NSRect::new(
                NSPoint::new(screen.origin.x + panel_x, screen.origin.y + panel_y),
                NSSize::new(width, height),
            ),
            creature: NSPoint::ZERO,
            card: NSRect::new(
                NSPoint::new(0.0, card_y),
                NSSize::new(width, reply_y + visible_reply_h + m.padding - card_y),
            ),
            bubble: NSRect::new(
                NSPoint::new(m.padding, reply_y),
                NSSize::new(reply_w, visible_reply_h),
            ),
            button: NSPoint::new(button_x, toolbar_y),
            close: NSPoint::new(close_x, toolbar_y),
            backend: NSRect::new(
                NSPoint::new(m.padding, toolbar_y + (m.toolbar_h - m.reply_line_h) / 2.0),
                NSSize::new((style_x - m.padding - m.gap).max(1.0), m.reply_line_h),
            ),
            style: NSRect::new(
                NSPoint::new(style_x, toolbar_y),
                NSSize::new(m.style_w, m.see_more_h),
            ),
            settings: NSPoint::new(settings_x, toolbar_y),
            input: NSRect::new(
                NSPoint::new(input_x, m.input_y),
                NSSize::new((send_x - m.gap - input_x).max(1.0), m.input_h),
            ),
            send: NSPoint::new(send_x, m.input_y),
            text_size: NSSize::new(
                reply_w,
                text_height * (m.bubble_w - m.padding * 2.0) / reply_w,
            ),
        }
    }
}

struct DelegateIvars {
    status_item: RefCell<Option<Retained<NSStatusItem>>>,
    panel: RefCell<Option<Retained<KeyPanel>>>,
    overlay: RefCell<Option<Retained<OverlayView>>>,
    creature: RefCell<Option<Retained<CreatureView>>>,
    reply_card: RefCell<Option<Retained<NSTextField>>>,
    bubble: RefCell<Option<Retained<NSTextField>>>,
    reply_scroll: RefCell<Option<Retained<NSScrollView>>>,
    reply_text: RefCell<Option<Retained<NSTextView>>>,
    see_more: RefCell<Option<Retained<NSButton>>>,
    input: RefCell<Option<Retained<NSTextField>>>,
    send: RefCell<Option<Retained<NSButton>>>,
    close: RefCell<Option<Retained<NSButton>>>,
    backend_label: RefCell<Option<Retained<NSTextField>>>,
    harness_item: RefCell<Option<Retained<NSMenuItem>>>,
    ollama_item: RefCell<Option<Retained<NSMenuItem>>>,
    style_control: RefCell<Option<Retained<NSPopUpButton>>>,
    settings_button: RefCell<Option<Retained<NSButton>>>,
    style_items: RefCell<Vec<Retained<NSMenuItem>>>,
    settings_window: RefCell<Option<SettingsWindow>>,
    settings: RefCell<Settings>,
    /// The registered global hot key (an `EventHotKeyRef`); null when none.
    hotkey: Cell<*mut c_void>,
    /// What Carbon answered the last registration; 0 (noErr) when it took.
    hotkey_status: Cell<i32>,
    /// The app in front when the chat opened from outside Avatar. Closing
    /// the chat gives focus back to it.
    previous_app: RefCell<Option<Retained<NSRunningApplication>>>,
    walk: RefCell<Walk>,
    reply_presentation: RefCell<ReplyPresentation>,
    /// Messages sent this run, for Up and Down in the chat field.
    recall: RefCell<Recall>,
    shared: Arc<Shared>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSMenuItemValidation for Delegate {
        // AppKit asks before showing a menu or running a key equivalent.
        // Every other Delegate item stays enabled, as before.
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            match item.action() {
                Some(action) if action == sel!(copyReply:) => self.copyable_reply().is_some(),
                Some(action) if action == sel!(stopReply:) => self.stoppable(),
                Some(action) if action == sel!(newChat:) => self.has_memory(),
                _ => true,
            }
        }
    }

    unsafe impl NSControlTextEditingDelegate for Delegate {
        // Up and Down in the chat field step through the messages sent this
        // run, as in a shell. Any other command, or an arrow with nothing to
        // show, keeps AppKit's own caret movement.
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn control_text_view_do_command(
            &self,
            _control: &NSControl,
            editor: &NSTextView,
            command: Sel,
        ) -> bool {
            let field = editor.string();
            let entry = {
                let mut recall = self.ivars().recall.borrow_mut();
                if command == sel!(moveUp:) {
                    recall.older(&field.to_string())
                } else if command == sel!(moveDown:) {
                    recall.newer(&field.to_string())
                } else {
                    None
                }
            };
            // The field editor holds the text while the field is focused. It
            // is replaced there as an undoable edit, so ⌘Z brings back what
            // was in the field, and the caret goes to the end.
            match entry {
                Some(entry) => {
                    let text = NSString::from_str(&entry);
                    let all = NSRange::new(0, field.length());
                    if editor.shouldChangeTextInRange_replacementString(all, Some(&text)) {
                        editor.replaceCharactersInRange_withString(all, &text);
                        editor.didChangeText();
                        editor.setSelectedRange(NSRange::new(text.length(), 0));
                    }
                    true
                }
                None => false,
            }
        }
    }

    unsafe impl NSTextFieldDelegate for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _n: &NSNotification) {
            self.setup();
        }
        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _n: &NSNotification) {}
        // Once the user leaves Avatar, the app recorded when the chat opened
        // is stale. Clicking Close after that must not pull focus back to it.
        #[unsafe(method(applicationDidResignActive:))]
        fn did_resign_active(&self, _n: &NSNotification) {
            *self.ivars().previous_app.borrow_mut() = None;
        }
    }

    impl Delegate {
        #[unsafe(method(tick:))]
        fn tick(&self, _timer: Option<&NSTimer>) {
            self.on_tick();
        }

        #[unsafe(method(talk:))]
        fn talk_action(&self, _sender: Option<&AnyObject>) {
            self.open_talk();
        }

        // The global hot key: opens the chat from any app, and closes it
        // when it is already open in front.
        #[unsafe(method(toggleTalk:))]
        fn toggle_talk_action(&self, _sender: Option<&AnyObject>) {
            let open = self.ivars().walk.borrow().bubble_on;
            if open && NSApplication::sharedApplication(self.mtm()).isActive() {
                self.close_talk();
            } else {
                self.open_talk();
            }
        }

        #[unsafe(method(copyReply:))]
        fn copy_reply_action(&self, _sender: Option<&AnyObject>) {
            self.copy_reply();
        }

        #[unsafe(method(stopReply:))]
        fn stop_reply_action(&self, _sender: Option<&AnyObject>) {
            self.stop_reply();
        }

        #[unsafe(method(newChat:))]
        fn new_chat_action(&self, _sender: Option<&AnyObject>) {
            self.new_chat();
        }

        #[unsafe(method(useHarness:))]
        fn use_harness_action(&self, _sender: Option<&AnyObject>) {
            self.set_backend(BACKEND_HARNESS);
            if !crate::launch::launch_harness_app() {
                *self.ivars().shared.last_reply.lock().unwrap() =
                    "CG Agent Harness.app not found — install it, or run `cgagentharness serve`"
                        .into();
            }
        }

        #[unsafe(method(openHarness:))]
        fn open_harness_action(&self, _sender: Option<&AnyObject>) {
            // Brings the Harness app forward without changing the backend or
            // restarting setup, so a fix made there is picked up by the next
            // status check.
            if !crate::launch::launch_harness_app() {
                *self.ivars().shared.last_reply.lock().unwrap() =
                    "CG Agent Harness.app not found — install it, or use the console of your `cgagentharness serve`"
                        .into();
                self.open_talk();
            }
        }

        #[unsafe(method(useOllama:))]
        fn use_ollama_action(&self, _sender: Option<&AnyObject>) {
            self.set_backend(BACKEND_OLLAMA);
        }

        #[unsafe(method(harnessLogin:))]
        fn harness_login_action(&self, _sender: Option<&AnyObject>) {
            self.prompt_harness_login();
        }

        #[unsafe(method(harnessPasswordReset:))]
        fn harness_password_reset_action(&self, _sender: Option<&AnyObject>) {
            self.prompt_harness_password_reset();
        }

        #[unsafe(method(sendChat:))]
        fn send_chat_action(&self, _sender: Option<&AnyObject>) {
            self.send_chat();
        }

        #[unsafe(method(closeTalk:))]
        fn close_talk_action(&self, _sender: Option<&AnyObject>) {
            self.close_talk();
        }

        #[unsafe(method(toggleReply:))]
        fn toggle_reply_action(&self, _sender: Option<&AnyObject>) {
            self.toggle_reply();
        }

        #[unsafe(method(openSettings:))]
        fn settings_action(&self, _sender: Option<&AnyObject>) {
            self.open_settings();
        }

        #[unsafe(method(saveSettings:))]
        fn save_settings_action(&self, _sender: Option<&AnyObject>) {
            self.save_settings();
        }

        #[unsafe(method(cancelSettings:))]
        fn cancel_settings_action(&self, _sender: Option<&AnyObject>) {
            if let Some(settings) = self.ivars().settings_window.borrow().as_ref() {
                settings.window.orderOut(None);
            }
        }

        #[unsafe(method(changeStyle:))]
        fn change_style(&self, sender: &NSPopUpButton) {
            self.select_style(sender.indexOfSelectedItem());
        }

        #[unsafe(method(changeMenuStyle:))]
        fn change_menu_style(&self, sender: &NSMenuItem) {
            self.select_style(sender.tag());
        }

        #[unsafe(method(editStyle:))]
        fn edit_style(&self, sender: &NSPopUpButton) {
            if let Some(settings) = self.ivars().settings_window.borrow().as_ref() {
                settings.custom.setEditable(sender.indexOfSelectedItem() == 3);
                settings.error.setStringValue(ns_string!(""));
            }
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            let mtm = self.mtm();
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    }
);

struct CreatureIvars {
    image: Retained<NSImage>,
    shared: Arc<Shared>,
}

define_class!(
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = CreatureIvars]
    struct CreatureView;

    unsafe impl NSObjectProtocol for CreatureView {}

    impl CreatureView {
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            false
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let image = &self.ivars().image;
            let bounds = self.bounds();
            let mood = *self.ivars().shared.mood.lock().unwrap_or_else(|p| p.into_inner());
            let motion = theme::active().motion;
            let fraction = match mood {
                Mood::Asleep => motion.asleep_opacity,
                Mood::Sick => motion.sick_opacity,
                _ => motion.awake_opacity,
            };
            image.drawInRect_fromRect_operation_fraction(
                bounds,
                NSRect::ZERO,
                NSCompositingOperation::SourceOver,
                fraction,
            );
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            self.ivars().shared.click.store(true, Ordering::SeqCst);
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: Option<&NSEvent>) {
            self.ivars().shared.click.store(true, Ordering::SeqCst);
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }
    }
);

struct OverlayIvars;

define_class!(
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = OverlayIvars]
    struct OverlayView;

    unsafe impl NSObjectProtocol for OverlayView {}

    impl OverlayView {
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            false
        }

        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *mut NSView {
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            let Some(view) = hit else {
                return std::ptr::null_mut();
            };
            let self_ptr = std::ptr::from_ref(self) as *const NSView;
            let hit_ptr = Retained::as_ptr(&view);
            if std::ptr::eq(self_ptr, hit_ptr) {
                std::ptr::null_mut()
            } else {
                Retained::autorelease_return(view)
            }
        }
    }
);

struct KeyPanelIvars;

define_class!(
    #[unsafe(super = NSPanel)]
    #[thread_kind = MainThreadOnly]
    #[ivars = KeyPanelIvars]
    struct KeyPanel;

    unsafe impl NSObjectProtocol for KeyPanel {}

    impl KeyPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            true
        }
    }
);

impl CreatureView {
    fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        image: Retained<NSImage>,
        shared: Arc<Shared>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(CreatureIvars { image, shared });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

impl OverlayView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(OverlayIvars);
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

impl KeyPanel {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(KeyPanelIvars);
        unsafe {
            msg_send![
                super(this),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Borderless,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        }
    }
}

impl Delegate {
    fn new(mtm: MainThreadMarker, shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateIvars {
            status_item: RefCell::new(None),
            panel: RefCell::new(None),
            overlay: RefCell::new(None),
            creature: RefCell::new(None),
            reply_card: RefCell::new(None),
            bubble: RefCell::new(None),
            reply_scroll: RefCell::new(None),
            reply_text: RefCell::new(None),
            see_more: RefCell::new(None),
            input: RefCell::new(None),
            send: RefCell::new(None),
            close: RefCell::new(None),
            backend_label: RefCell::new(None),
            harness_item: RefCell::new(None),
            ollama_item: RefCell::new(None),
            style_control: RefCell::new(None),
            settings_button: RefCell::new(None),
            style_items: RefCell::new(Vec::new()),
            settings_window: RefCell::new(None),
            settings: RefCell::new(
                NSUserDefaults::standardUserDefaults()
                    .stringForKey(ns_string!("AvatarSettings"))
                    .map(|value| Settings::from_json(&value.to_string()))
                    .unwrap_or_default(),
            ),
            hotkey: Cell::new(ptr::null_mut()),
            hotkey_status: Cell::new(0),
            previous_app: RefCell::new(None),
            walk: RefCell::new(Walk {
                x: 24.0,
                dir: 1.0,
                t: 0.0,
                strip_on: true,
                bubble_on: false,
                reply_expanded: false,
                last_mood: Mood::Asleep,
            }),
            reply_presentation: RefCell::new(ReplyPresentation::new(&theme::active().metrics)),
            recall: RefCell::new(Recall::default()),
            shared,
        });
        unsafe { msg_send![super(this), init] }
    }

    fn load_image() -> Retained<NSImage> {
        let data = NSData::with_bytes(PNG);
        NSImage::initWithData(NSImage::alloc(), &data).expect("creature png")
    }

    fn menu_item(mtm: MainThreadMarker, title: &NSString, action: Sel) -> Retained<NSMenuItem> {
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                title,
                Some(action),
                ns_string!(""),
            )
        }
    }

    /// **Copy Reply** (⇧⌘C), for both the status menu and the Edit menu.
    fn copy_reply_item(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
        let item = Self::menu_item(mtm, ns_string!("Copy Reply"), sel!(copyReply:));
        item.setKeyEquivalent(ns_string!("c"));
        item.setKeyEquivalentModifierMask(
            NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
        );
        item.setToolTip(Some(ns_string!(
            "Copy the whole reply as plain text, without hidden control characters"
        )));
        item
    }

    /// The finished answer on screen, sanitized and uncapped, if there is one.
    fn copyable_reply(&self) -> Option<String> {
        let shared = &self.ivars().shared;
        let shown = shared.last_reply.lock().unwrap();
        let answer = shared.last_answer.lock().unwrap();
        display::copyable_reply(&shown, &answer, shared.in_flight.load(Ordering::SeqCst))
    }

    /// Writes the answer to the general pasteboard as plain text, marked
    /// current-host-only so Universal Clipboard does not sync it to the
    /// user's other devices. Avatar only writes, on this explicit command;
    /// it never reads the pasteboard.
    fn copy_reply(&self) {
        let Some(text) = self.copyable_reply() else {
            return;
        };
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
        let _ = pasteboard.setString_forType(&NSString::from_str(&text), unsafe {
            NSPasteboardTypeString
        });
    }

    /// **Stop Reply** (⌘.), for both the status menu and the Edit menu.
    fn stop_reply_item(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
        let item = Self::menu_item(mtm, ns_string!("Stop Reply"), sel!(stopReply:));
        item.setKeyEquivalent(ns_string!("."));
        item.setToolTip(Some(ns_string!(
            "Stop the reply in progress; what arrived so far stays on screen"
        )));
        item
    }

    /// A reply is queued or being answered, and no stop is pending for it.
    fn stoppable(&self) -> bool {
        let shared = &self.ivars().shared;
        let pending = shared.pending.lock().unwrap();
        pending.is_some() || (shared.in_flight.load(Ordering::SeqCst) && !shared.turns.stopping())
    }

    /// A queued message comes straight back to the field. A turn in flight
    /// ends at the backend's next piece of the reply, when the worker drops
    /// the connection; until then Stop stays disabled.
    fn stop_reply(&self) {
        let shared = &self.ivars().shared;
        let queued = {
            let mut pending = shared.pending.lock().unwrap();
            let queued = pending.take();
            if queued.is_none() && shared.in_flight.load(Ordering::SeqCst) {
                shared.turns.request_stop();
            }
            queued
        };
        if let Some(queued) = queued {
            shared.unanswered.hold(queued.message);
            *shared.last_reply.lock().unwrap() = display::STOPPED_BEFORE_REPLY.into();
        }
        self.on_tick();
    }

    /// **New Chat**, for both the status menu and the app menu (⌘N).
    fn new_chat_item(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
        let item = Self::menu_item(mtm, ns_string!("New Chat"), sel!(newChat:));
        item.setKeyEquivalent(ns_string!("n"));
        item.setToolTip(Some(ns_string!(
            "Forget the earlier messages Direct Ollama sends with each follow-up"
        )));
        item
    }

    /// Direct Ollama is selected and has earlier exchanges to forget.
    fn has_memory(&self) -> bool {
        let shared = &self.ivars().shared;
        shared.backend.load(Ordering::SeqCst) == BACKEND_OLLAMA
            && !shared.memory.lock().unwrap().is_empty()
    }

    /// Forgets the conversation. A reply already on its way still shows, but
    /// is not remembered; otherwise the bubble confirms the fresh start.
    fn new_chat(&self) {
        let shared = &self.ivars().shared;
        shared.memory.lock().unwrap().forget();
        let busy =
            shared.pending.lock().unwrap().is_some() || shared.in_flight.load(Ordering::SeqCst);
        if !busy {
            *shared.last_reply.lock().unwrap() = display::NEW_CHAT.into();
            self.ivars().walk.borrow_mut().reply_expanded = false;
        }
        self.open_talk();
    }

    fn setup(&self) {
        let active = theme::active();
        let theme::Metrics {
            bubble_w: BUBBLE_W,
            bubble_h: BUBBLE_H,
            creature_h: CREATURE_H,
            see_more_w: SEE_MORE_W,
            see_more_h: SEE_MORE_H,
            input_h: INPUT_H,
            ..
        } = active.metrics;
        let mtm = self.mtm();
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

        let image = Self::load_image();
        image.setSize(NSSize::new(18.0, 18.0));

        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSSquareStatusItemLength);
        if let Some(button) = item.button(mtm) {
            button.setImage(Some(&image));
            button.setToolTip(Some(ns_string!("CG Agent — open the companion menu")));
        }

        let menu = NSMenu::new(mtm);
        let talk = Self::menu_item(mtm, ns_string!("Talk"), sel!(talk:));
        let copy_reply = Self::copy_reply_item(mtm);
        let stop_reply = Self::stop_reply_item(mtm);
        let new_chat = Self::new_chat_item(mtm);
        let harness = Self::menu_item(
            mtm,
            ns_string!("Harness (127.0.0.1:8790)"),
            sel!(useHarness:),
        );
        let ollama = Self::menu_item(
            mtm,
            ns_string!("Direct Ollama (qwen3.8:27b-mlx)"),
            sel!(useOllama:),
        );
        let login = Self::menu_item(mtm, ns_string!("Harness Login…"), sel!(harnessLogin:));
        let reset = Self::menu_item(
            mtm,
            ns_string!("Harness Password Reset…"),
            sel!(harnessPasswordReset:),
        );
        let open_harness = Self::menu_item(mtm, ns_string!("Open Harness"), sel!(openHarness:));
        let quit = Self::menu_item(mtm, ns_string!("Quit CG-Agent-MacOS-Avatar"), sel!(quit:));
        unsafe {
            open_harness.setTarget(Some(self.as_ref()));
            talk.setTarget(Some(self.as_ref()));
            copy_reply.setTarget(Some(self.as_ref()));
            stop_reply.setTarget(Some(self.as_ref()));
            new_chat.setTarget(Some(self.as_ref()));
            harness.setTarget(Some(self.as_ref()));
            ollama.setTarget(Some(self.as_ref()));
            login.setTarget(Some(self.as_ref()));
            reset.setTarget(Some(self.as_ref()));
            quit.setTarget(Some(self.as_ref()));
        }
        harness.setState(NSControlStateValueOff);
        ollama.setState(NSControlStateValueOn);
        menu.addItem(&talk);
        menu.addItem(&copy_reply);
        menu.addItem(&stop_reply);
        menu.addItem(&new_chat);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&harness);
        menu.addItem(&ollama);
        menu.addItem(&login);
        menu.addItem(&reset);
        menu.addItem(&open_harness);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let styles = Self::menu_item(mtm, ns_string!("Ollama Output Style"), sel!(openSettings:));
        let style_menu = NSMenu::new(mtm);
        for (index, style) in OutputStyle::ALL.iter().enumerate() {
            let entry = Self::menu_item(
                mtm,
                &NSString::from_str(style.label()),
                sel!(changeMenuStyle:),
            );
            entry.setTag(index as isize);
            unsafe {
                entry.setTarget(Some(self.as_ref()));
            }
            style_menu.addItem(&entry);
            self.ivars().style_items.borrow_mut().push(entry);
        }
        styles.setSubmenu(Some(&style_menu));
        menu.addItem(&styles);
        let settings = Self::menu_item(mtm, ns_string!("Settings…"), sel!(openSettings:));
        settings.setKeyEquivalent(ns_string!(","));
        unsafe {
            settings.setTarget(Some(self.as_ref()));
        }
        menu.addItem(&settings);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&quit);
        item.setMenu(Some(&menu));
        // Status-menu key equivalents do not run while a text window is active.
        let main_menu = NSMenu::new(mtm);
        for (title, entries, target) in [
            (
                "CG Agent",
                vec![
                    ("New Chat", sel!(newChat:), "n"),
                    ("Settings…", sel!(openSettings:), ","),
                    ("Quit CG Agent", sel!(quit:), "q"),
                ],
                Some(self.as_ref()),
            ),
            (
                "Edit",
                vec![
                    ("Cut", sel!(cut:), "x"),
                    ("Copy", sel!(copy:), "c"),
                    ("Paste", sel!(paste:), "v"),
                    ("Select All", sel!(selectAll:), "a"),
                ],
                None,
            ),
        ] {
            let root = NSMenuItem::new(mtm);
            root.setTitle(&NSString::from_str(title));
            let submenu = NSMenu::new(mtm);
            submenu.setTitle(&NSString::from_str(title));
            for (label, action, key) in entries {
                let entry = Self::menu_item(mtm, &NSString::from_str(label), action);
                entry.setKeyEquivalent(&NSString::from_str(key));
                unsafe {
                    entry.setTarget(target);
                }
                submenu.addItem(&entry);
            }
            if title == "Edit" {
                // Status-menu key equivalents never fire, so ⇧⌘C lives here
                // too, where it works while the chat panel is key.
                let entry = Self::copy_reply_item(mtm);
                let stop = Self::stop_reply_item(mtm);
                unsafe {
                    entry.setTarget(Some(self.as_ref()));
                    stop.setTarget(Some(self.as_ref()));
                }
                submenu.addItem(&NSMenuItem::separatorItem(mtm));
                submenu.addItem(&entry);
                submenu.addItem(&stop);
            }
            root.setSubmenu(Some(&submenu));
            main_menu.addItem(&root);
        }
        app.setMainMenu(Some(&main_menu));
        *self.ivars().harness_item.borrow_mut() = Some(harness);
        *self.ivars().ollama_item.borrow_mut() = Some(ollama);

        let screen = NSScreen::mainScreen(mtm).expect("screen");
        let sf = screen.visibleFrame();
        let layout = OverlayLayout::new(
            sf,
            24.0,
            0.0,
            false,
            false,
            BUBBLE_H,
            BUBBLE_H,
            &active.metrics,
        );
        let panel = KeyPanel::new(mtm, layout.panel);
        unsafe {
            panel.setReleasedWhenClosed(false);
            panel.setOpaque(false);
            panel.setBackgroundColor(Some(&NSColor::clearColor()));
            panel.setHasShadow(false);
            panel.setLevel(NSStatusWindowLevel);
            panel.setFloatingPanel(true);
            panel.setBecomesKeyOnlyIfNeeded(false);
            panel.setHidesOnDeactivate(false);
            panel.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::Stationary
                    | NSWindowCollectionBehavior::IgnoresCycle
                    | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
            panel.setIgnoresMouseEvents(false);
        }

        let overlay = OverlayView::new(mtm, NSRect::new(NSPoint::ZERO, layout.panel.size));
        overlay.setWantsLayer(true);
        // Native control ink and bezels must match the fixed reply surface,
        // rather than inheriting a conflicting system-wide dark/light mode.
        let background = active.palette.bubble_background;
        let appearance_name = unsafe {
            if background.r + background.g + background.b < 1.5 {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        };
        overlay.setAppearance(NSAppearance::appearanceNamed(appearance_name).as_deref());
        panel.setContentView(Some(&overlay));

        let cw = creature_width(&active.metrics);
        let creature_img = Self::load_image();
        creature_img.setSize(NSSize::new(cw, CREATURE_H));
        let creature = CreatureView::new(
            mtm,
            NSRect::new(layout.creature, NSSize::new(cw, CREATURE_H)),
            creature_img,
            Arc::clone(&self.ivars().shared),
        );
        creature.setToolTip(Some(ns_string!("Click to talk")));
        creature.setAccessibilityElement(true);
        creature.setAccessibilityLabel(Some(ns_string!("Talk to CG Agent")));
        creature.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
        overlay.addSubview(&creature);

        let reply_card = NSTextField::labelWithString(ns_string!(""), mtm);
        reply_card.setFrame(layout.card);
        reply_card.setDrawsBackground(true);
        reply_card.setBackgroundColor(Some(&ns_color(active.palette.bubble_background)));
        reply_card.setHidden(true);
        overlay.addSubview(&reply_card);

        let bubble = {
            let b = NSTextField::wrappingLabelWithString(
                &NSString::from_str(&self.ivars().reply_presentation.borrow().preview),
                mtm,
            );
            b.setMaximumNumberOfLines(0);
            b.setFrame(layout.bubble);
            b.setFont(Some(&NSFont::systemFontOfSize(active.palette.font_size)));
            b.setTextColor(Some(&text_color(active)));
            b.setDrawsBackground(false);
            b.setSelectable(true);
            b.setAccessibilityLabel(Some(ns_string!("Reply preview")));
            b.setHidden(true);
            overlay.addSubview(&b);
            b
        };
        let reply_text = {
            let text = NSTextView::initWithFrame(
                NSTextView::alloc(mtm),
                NSRect::new(NSPoint::ZERO, NSSize::new(BUBBLE_W, BUBBLE_H)),
            );
            text.setTextContainerInset(NSSize::new(0.0, 4.0));
            text.setAccessibilityLabel(Some(ns_string!("Full reply")));
            text.setEditable(false);
            text.setSelectable(true);
            text.setRichText(false);
            text.setString(&NSString::from_str(
                &self.ivars().reply_presentation.borrow().full,
            ));
            text.setDrawsBackground(false);
            text.setFont(Some(&NSFont::systemFontOfSize(active.palette.font_size)));
            text.setTextColor(Some(&text_color(active)));
            text
        };
        let reply_scroll = {
            let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), layout.bubble);
            scroll.setHasVerticalScroller(true);
            scroll.setHasHorizontalScroller(false);
            scroll.setAutohidesScrollers(true);
            scroll.setDrawsBackground(false);
            scroll.setDocumentView(Some(&reply_text));
            scroll.setHidden(true);
            overlay.addSubview(&scroll);
            scroll
        };
        let see_more = {
            let button = NSButton::initWithFrame(
                NSButton::alloc(mtm),
                NSRect::new(layout.button, NSSize::new(SEE_MORE_W, SEE_MORE_H)),
            );
            button.setTitle(ns_string!("See More"));
            button.setBezelStyle(NSBezelStyle::Push);
            button.setBordered(true);
            button.setToolTip(Some(ns_string!("Expand or collapse the full reply")));
            unsafe {
                button.setTarget(Some(self.as_ref()));
                button.setAction(Some(sel!(toggleReply:)));
            }
            button.setHidden(true);
            overlay.addSubview(&button);
            button
        };
        let input = unsafe {
            let f = NSTextField::initWithFrame(NSTextField::alloc(mtm), layout.input);
            f.setEditable(true);
            f.setSelectable(true);
            f.setEnabled(true);
            f.setBezeled(true);
            f.setDrawsBackground(true);
            f.setPlaceholderString(Some(ns_string!("Ask anything…")));
            f.setFont(Some(&NSFont::systemFontOfSize(active.palette.font_size)));
            f.setAccessibilityLabel(Some(ns_string!("Message")));
            f.setToolTip(Some(ns_string!(
                "Return to send; Up and Down bring back earlier messages. Your draft stays here while a reply is pending."
            )));
            f.setTarget(Some(self.as_ref()));
            f.setAction(Some(sel!(sendChat:)));
            f.setDelegate(Some(ProtocolObject::from_ref(self)));
            f.setHidden(true);
            overlay.addSubview(&f);
            f
        };

        let make_button = |title: &NSString, origin: NSPoint, action: Sel| {
            let button = NSButton::initWithFrame(
                NSButton::alloc(mtm),
                NSRect::new(origin, NSSize::new(active.metrics.action_w, INPUT_H)),
            );
            button.setTitle(title);
            button.setBezelStyle(NSBezelStyle::Push);
            button.setBordered(true);
            unsafe {
                button.setTarget(Some(self.as_ref()));
                button.setAction(Some(action));
            }
            button.setHidden(true);
            overlay.addSubview(&button);
            button
        };
        let send = make_button(ns_string!("Send"), layout.send, sel!(sendChat:));
        // Send sits over the desktop, outside the fixed reply surface.
        // Keep its native light bezel and dark label readable in either theme.
        send.setAppearance(
            NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua }).as_deref(),
        );
        send.setToolTip(Some(ns_string!("Send message (Return)")));
        let close = make_button(ns_string!("Close"), layout.close, sel!(closeTalk:));
        close.setToolTip(Some(ns_string!("Hide chat and keep your draft and reply")));
        let backend_label = NSTextField::labelWithString(ns_string!("Direct Ollama"), mtm);
        backend_label.setFrame(layout.backend);
        backend_label.setFont(Some(&NSFont::systemFontOfSize(
            active.palette.font_size - 2.0,
        )));
        backend_label.setTextColor(Some(&text_color(active)));
        backend_label.setAccessibilityLabel(Some(ns_string!("Selected backend")));
        backend_label.setHidden(true);
        overlay.addSubview(&backend_label);

        let style_control = self.style_popup(layout.style, sel!(changeStyle:), true);
        style_control.setHidden(true);
        style_control.setToolTip(Some(ns_string!(
            "Output style for the next Direct Ollama message"
        )));
        overlay.addSubview(&style_control);
        let settings_button = make_button(
            ns_string!("Settings…"),
            layout.settings,
            sel!(openSettings:),
        );
        settings_button.setToolTip(Some(ns_string!("Output style and macOS window settings")));
        *self.ivars().style_control.borrow_mut() = Some(style_control);
        *self.ivars().settings_button.borrow_mut() = Some(settings_button);
        *self.ivars().status_item.borrow_mut() = Some(item);
        *self.ivars().panel.borrow_mut() = Some(panel.clone());
        *self.ivars().overlay.borrow_mut() = Some(overlay);
        *self.ivars().creature.borrow_mut() = Some(creature);
        *self.ivars().reply_card.borrow_mut() = Some(reply_card);
        *self.ivars().bubble.borrow_mut() = Some(bubble);
        *self.ivars().reply_scroll.borrow_mut() = Some(reply_scroll);
        *self.ivars().reply_text.borrow_mut() = Some(reply_text);
        *self.ivars().see_more.borrow_mut() = Some(see_more);
        *self.ivars().input.borrow_mut() = Some(input);
        *self.ivars().send.borrow_mut() = Some(send);
        *self.ivars().close.borrow_mut() = Some(close);
        *self.ivars().backend_label.borrow_mut() = Some(backend_label);

        self.apply_settings();
        panel.orderFront(None);

        let pressed = EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOT_KEY_PRESSED,
        };
        unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                hotkey_pressed,
                1,
                &pressed,
                ptr::null_mut(),
                ptr::null_mut(),
            );
        }
        self.apply_hotkey();

        unsafe {
            let _ = NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                active.motion.tick_interval,
                self.as_ref(),
                sel!(tick:),
                None,
                true,
            );
        }
        let _ = app;
    }

    fn style_popup(&self, frame: NSRect, action: Sel, toolbar: bool) -> Retained<NSPopUpButton> {
        let popup =
            NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(self.mtm()), frame, false);
        for style in OutputStyle::ALL {
            let title = if toolbar {
                format!("Style: {}", style.label())
            } else {
                style.label().into()
            };
            popup.addItemWithTitle(&NSString::from_str(&title));
        }
        popup.setAccessibilityLabel(Some(ns_string!("Direct Ollama output style")));
        unsafe {
            popup.setTarget(Some(self.as_ref()));
            popup.setAction(Some(action));
        }
        popup
    }

    fn persist_settings(&self) {
        let value = serde_json::to_string(&*self.ivars().settings.borrow()).expect("settings JSON");
        unsafe {
            NSUserDefaults::standardUserDefaults().setObject_forKey(
                Some(&NSString::from_str(&value)),
                ns_string!("AvatarSettings"),
            );
        }
        self.apply_settings();
    }

    fn apply_settings(&self) {
        let settings = self.ivars().settings.borrow();
        if let Some(panel) = self.ivars().panel.borrow().as_ref() {
            panel.setLevel(if settings.keep_above {
                NSStatusWindowLevel
            } else {
                NSNormalWindowLevel
            });
            panel.setCollectionBehavior(
                NSWindowCollectionBehavior::Stationary
                    | NSWindowCollectionBehavior::IgnoresCycle
                    | if settings.all_spaces {
                        NSWindowCollectionBehavior::CanJoinAllSpaces
                            | NSWindowCollectionBehavior::FullScreenAuxiliary
                    } else {
                        NSWindowCollectionBehavior::empty()
                    },
            );
        }
        let index = OutputStyle::ALL
            .iter()
            .position(|style| *style == settings.output_style)
            .unwrap();
        if let Some(popup) = self.ivars().style_control.borrow().as_ref() {
            popup.selectItemAtIndex(index as isize);
        }
        for (i, item) in self.ivars().style_items.borrow().iter().enumerate() {
            item.setState(if i == index {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
        }
    }

    /// Swaps the registered global hot key for the saved one. Runs at launch
    /// and after Settings saves.
    fn apply_hotkey(&self) {
        let ivars = self.ivars();
        let previous = ivars.hotkey.replace(ptr::null_mut());
        if !previous.is_null() {
            unsafe { UnregisterEventHotKey(previous) };
        }
        let mut status = 0;
        if let Some((key_code, modifiers)) = ivars.settings.borrow().hotkey.carbon() {
            let id = EventHotKeyID {
                signature: u32::from_be_bytes(*b"CGav"),
                id: 1,
            };
            let mut hotkey = ptr::null_mut();
            status = unsafe {
                RegisterEventHotKey(
                    key_code,
                    modifiers,
                    id,
                    GetApplicationEventTarget(),
                    K_EVENT_HOT_KEY_EXCLUSIVE,
                    &mut hotkey,
                )
            };
            if status == 0 {
                ivars.hotkey.set(hotkey);
            }
        }
        ivars.hotkey_status.set(status);
    }

    /// What Settings shows under the shortcut: empty unless the saved one
    /// could not be registered.
    fn hotkey_notice(&self) -> String {
        if self.ivars().hotkey_status.get() == 0 {
            return String::new();
        }
        format!(
            "{} is taken by another app. Pick another shortcut.",
            self.ivars().settings.borrow().hotkey.label()
        )
    }

    fn select_style(&self, index: isize) {
        let Some(style) = usize::try_from(index)
            .ok()
            .and_then(|i| OutputStyle::ALL.get(i))
            .copied()
        else {
            return;
        };
        if style == OutputStyle::Custom
            && validate::output_style(&self.ivars().settings.borrow().custom_style).is_err()
        {
            self.apply_settings();
            self.open_settings();
            if let Some(settings) = self.ivars().settings_window.borrow().as_ref() {
                settings.style.selectItemAtIndex(3);
                settings.custom.setEditable(true);
                let _ = settings.window.makeFirstResponder(Some(&settings.custom));
            }
            return;
        }
        self.ivars().settings.borrow_mut().output_style = style;
        self.persist_settings();
    }

    fn open_settings(&self) {
        let mtm = self.mtm();
        if self.ivars().settings_window.borrow().is_none() {
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(mtm),
                    NSRect::new(NSPoint::ZERO, NSSize::new(560.0, 574.0)),
                    NSWindowStyleMask::Titled
                        | NSWindowStyleMask::Closable
                        | NSWindowStyleMask::Miniaturizable,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            unsafe {
                window.setReleasedWhenClosed(false);
            }
            window.setTitle(ns_string!("CG Agent Settings"));
            window.center();
            let view = window.contentView().expect("settings content view");
            let label = |text: &str, y: f64, height: f64| {
                let label = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
                label.setFrame(NSRect::new(
                    NSPoint::new(24.0, y),
                    NSSize::new(512.0, height),
                ));
                view.addSubview(&label);
                label
            };
            label("General", 538.0, 22.0).setFont(Some(&NSFont::boldSystemFontOfSize(15.0)));
            let checkbox = |title: &str, y: f64| {
                let button = unsafe {
                    NSButton::checkboxWithTitle_target_action(
                        &NSString::from_str(title),
                        None,
                        None,
                        mtm,
                    )
                };
                button.setFrame(NSRect::new(NSPoint::new(24.0, y), NSSize::new(512.0, 24.0)));
                view.addSubview(&button);
                button
            };
            let reduce_motion = checkbox("Reduce motion (also follows macOS Reduce Motion)", 504.0);
            let all_spaces = checkbox("Show avatar on all Spaces", 472.0);
            let keep_above = checkbox("Keep avatar above other windows", 440.0);
            let hotkey_label =
                NSTextField::labelWithString(ns_string!("Open chat from anywhere"), mtm);
            hotkey_label.setFrame(NSRect::new(
                NSPoint::new(24.0, 412.0),
                NSSize::new(180.0, 17.0),
            ));
            view.addSubview(&hotkey_label);
            let hotkey = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                NSRect::new(NSPoint::new(208.0, 406.0), NSSize::new(160.0, 28.0)),
                false,
            );
            for choice in Hotkey::ALL {
                hotkey.addItemWithTitle(&NSString::from_str(choice.label()));
            }
            hotkey.setAccessibilityLabel(Some(ns_string!("Open chat from anywhere")));
            view.addSubview(&hotkey);
            let hotkey_status = label("", 380.0, 20.0);
            hotkey_status.setFont(Some(&NSFont::systemFontOfSize(11.0)));
            hotkey_status.setTextColor(Some(&NSColor::systemRedColor()));
            hotkey_status.setAccessibilityLabel(Some(ns_string!("Shortcut status")));
            label("Direct Ollama", 330.0, 22.0).setFont(Some(&NSFont::boldSystemFontOfSize(15.0)));
            let style = self.style_popup(
                NSRect::new(NSPoint::new(24.0, 292.0), NSSize::new(220.0, 28.0)),
                sel!(editStyle:),
                false,
            );
            view.addSubview(&style);
            label(
                "Applies to your next Direct Ollama message. Harness uses its own style.",
                250.0,
                34.0,
            );
            label("Custom instructions (1–2,048 characters)", 222.0, 22.0);
            let scroll = NSScrollView::initWithFrame(
                NSScrollView::alloc(mtm),
                NSRect::new(NSPoint::new(24.0, 108.0), NSSize::new(512.0, 110.0)),
            );
            scroll.setHasVerticalScroller(true);
            scroll.setAutohidesScrollers(true);
            let custom = NSTextView::initWithFrame(
                NSTextView::alloc(mtm),
                NSRect::new(NSPoint::ZERO, NSSize::new(492.0, 110.0)),
            );
            custom.setRichText(false);
            custom.setFont(Some(&NSFont::systemFontOfSize(13.0)));
            custom.setTextContainerInset(NSSize::new(6.0, 6.0));
            custom.setVerticallyResizable(true);
            custom.setAccessibilityLabel(Some(ns_string!("Custom output instructions")));
            scroll.setDocumentView(Some(&custom));
            view.addSubview(&scroll);
            label(
                "Saved on this Mac. Custom instructions are sent only to local Ollama.",
                80.0,
                22.0,
            )
            .setFont(Some(&NSFont::systemFontOfSize(11.0)));
            let error = label("", 46.0, 32.0);
            error.setTextColor(Some(&NSColor::systemRedColor()));
            error.setAccessibilityLabel(Some(ns_string!("Settings validation")));
            for (title, x, action, key) in [
                ("Cancel", 344.0, sel!(cancelSettings:), "\u{1b}"),
                ("Save", 444.0, sel!(saveSettings:), "\r"),
            ] {
                let button = unsafe {
                    NSButton::buttonWithTitle_target_action(
                        &NSString::from_str(title),
                        Some(self.as_ref()),
                        Some(action),
                        mtm,
                    )
                };
                button.setFrame(NSRect::new(NSPoint::new(x, 10.0), NSSize::new(92.0, 32.0)));
                button.setKeyEquivalent(&NSString::from_str(key));
                view.addSubview(&button);
            }
            *self.ivars().settings_window.borrow_mut() = Some(SettingsWindow {
                window,
                style,
                custom,
                reduce_motion,
                all_spaces,
                keep_above,
                hotkey,
                hotkey_status,
                error,
            });
        }
        let window = self.ivars().settings_window.borrow();
        let controls = window.as_ref().unwrap();
        if !controls.window.isVisible() {
            let settings = self.ivars().settings.borrow();
            let index = OutputStyle::ALL
                .iter()
                .position(|style| *style == settings.output_style)
                .unwrap();
            controls.style.selectItemAtIndex(index as isize);
            controls
                .custom
                .setString(&NSString::from_str(&settings.custom_style));
            controls
                .custom
                .setEditable(settings.output_style == OutputStyle::Custom);
            for (control, value) in [
                (&controls.reduce_motion, settings.reduce_motion),
                (&controls.all_spaces, settings.all_spaces),
                (&controls.keep_above, settings.keep_above),
            ] {
                control.setState(if value {
                    NSControlStateValueOn
                } else {
                    NSControlStateValueOff
                });
            }
            let hotkey = Hotkey::ALL
                .iter()
                .position(|hotkey| *hotkey == settings.hotkey)
                .unwrap();
            controls.hotkey.selectItemAtIndex(hotkey as isize);
            controls
                .hotkey_status
                .setStringValue(&NSString::from_str(&self.hotkey_notice()));
            controls.error.setStringValue(ns_string!(""));
            let _ = controls.window.makeFirstResponder(Some(&controls.style));
        }
        NSApplication::sharedApplication(mtm).activate();
        controls.window.makeKeyAndOrderFront(None);
    }

    fn save_settings(&self) {
        let window = self.ivars().settings_window.borrow();
        let Some(controls) = window.as_ref() else {
            return;
        };
        let settings = Settings {
            output_style: OutputStyle::ALL[controls.style.indexOfSelectedItem() as usize],
            custom_style: controls.custom.string().to_string(),
            reduce_motion: controls.reduce_motion.state() == NSControlStateValueOn,
            all_spaces: controls.all_spaces.state() == NSControlStateValueOn,
            keep_above: controls.keep_above.state() == NSControlStateValueOn,
            hotkey: Hotkey::ALL[controls.hotkey.indexOfSelectedItem() as usize],
        };
        if let Err(error) = settings.validate() {
            controls
                .error
                .setStringValue(&NSString::from_str(&error.to_string()));
            return;
        }
        *self.ivars().settings.borrow_mut() = settings;
        self.persist_settings();
        self.apply_hotkey();
        // Everything else is saved; a taken shortcut keeps the window open
        // so another can be picked.
        let notice = self.hotkey_notice();
        controls
            .hotkey_status
            .setStringValue(&NSString::from_str(&notice));
        if notice.is_empty() {
            controls.window.orderOut(None);
        }
        self.on_tick();
    }

    fn set_backend(&self, backend: u8) {
        let shared = &self.ivars().shared;
        let harness_on = backend == BACKEND_HARNESS;
        shared.guide.lock().unwrap().select(harness_on);
        *shared.harness_detail.lock().unwrap() = None;
        // Each backend keeps its own conversation; Harness's is server-side.
        shared.memory.lock().unwrap().forget();
        shared.backend.store(backend, Ordering::SeqCst);
        shared.in_flight.store(false, Ordering::SeqCst);
        shared.streaming.store(false, Ordering::SeqCst);
        shared.talking.store(false, Ordering::SeqCst);
        shared.repoll.store(true, Ordering::SeqCst);
        self.ivars().walk.borrow_mut().reply_expanded = false;
        if let Some(h) = self.ivars().harness_item.borrow().as_ref() {
            h.setState(if harness_on {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
        }
        if let Some(o) = self.ivars().ollama_item.borrow().as_ref() {
            o.setState(if harness_on {
                NSControlStateValueOff
            } else {
                NSControlStateValueOn
            });
        }
        let note = shared.guide.lock().unwrap().guidance();
        *self.ivars().shared.last_reply.lock().unwrap() = note;
        self.open_talk();
    }

    /// Login runs on the chat worker because it is a blocking network call.
    /// That worker also owns the client and cookie jar used for later chats.
    fn prompt_harness_login(&self) {
        let (generation, endpoint) = {
            let guide = self.ivars().shared.guide.lock().unwrap();
            let generation = guide.generation();
            (generation, guide.endpoint(generation))
        };
        if endpoint.is_none() {
            let guidance = self.ivars().shared.guide.lock().unwrap().guidance();
            *self.ivars().shared.last_reply.lock().unwrap() = guidance;
            self.open_talk();
            return;
        }
        let mtm = self.mtm();
        let Some(username) = Self::prompt_plain_text(mtm, "Harness Login", "Username") else {
            return;
        };
        let Some(password) = Self::prompt_secure_text(mtm, "Harness Login", "Password") else {
            return;
        };
        if username.trim().is_empty() || password.is_empty() {
            return;
        }
        *self.ivars().shared.pending_login.lock().unwrap() = Some((generation, username, password));
        *self.ivars().shared.last_reply.lock().unwrap() = "logging in…".into();
        self.open_talk();
    }

    /// The harness permits an account flagged for bootstrap replacement to
    /// change only its own password. The request runs on the chat worker.
    fn prompt_harness_password_reset(&self) {
        let generation = {
            let guide = self.ivars().shared.guide.lock().unwrap();
            if !matches!(guide.phase(), Phase::Reset(_)) {
                *self.ivars().shared.last_reply.lock().unwrap() = guide.guidance();
                self.open_talk();
                return;
            }
            guide.generation()
        };
        let mtm = self.mtm();
        let Some(current_password) =
            Self::prompt_secure_text(mtm, "Harness Password Reset", "Current password")
        else {
            return;
        };
        let Some(password) = Self::prompt_secure_text(
            mtm,
            "Harness Password Reset",
            "New password (at least 12 characters)",
        ) else {
            return;
        };
        if current_password.is_empty() || password.chars().count() < 12 {
            *self.ivars().shared.last_reply.lock().unwrap() =
                "new password needs at least 12 characters".into();
            self.open_talk();
            return;
        }
        *self.ivars().shared.pending_password_change.lock().unwrap() =
            Some((generation, current_password, password));
        *self.ivars().shared.last_reply.lock().unwrap() = "changing password…".into();
        self.open_talk();
    }

    fn prompt_plain_text(mtm: MainThreadMarker, message: &str, info: &str) -> Option<String> {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(message));
        alert.setInformativeText(&NSString::from_str(info));
        alert.addButtonWithTitle(ns_string!("OK"));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        let field = NSTextField::initWithFrame(
            NSTextField::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(240.0, 24.0)),
        );
        alert.setAccessoryView(Some(&field));
        if alert.runModal() != NSAlertFirstButtonReturn {
            return None;
        }
        Some(field.stringValue().to_string())
    }

    fn prompt_secure_text(mtm: MainThreadMarker, message: &str, info: &str) -> Option<String> {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(message));
        alert.setInformativeText(&NSString::from_str(info));
        alert.addButtonWithTitle(ns_string!("OK"));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        let field = NSSecureTextField::initWithFrame(
            NSSecureTextField::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(240.0, 24.0)),
        );
        alert.setAccessoryView(Some(&field));
        if alert.runModal() != NSAlertFirstButtonReturn {
            return None;
        }
        Some(field.stringValue().to_string())
    }

    fn open_talk(&self) {
        // Remember the app the user was in before Avatar takes focus.
        // Reopening from inside Avatar keeps the app recorded earlier.
        if !NSApplication::sharedApplication(self.mtm()).isActive() {
            let avatar = NSRunningApplication::currentApplication().processIdentifier();
            if let Some(app) = NSWorkspace::sharedWorkspace()
                .frontmostApplication()
                .filter(|app| app.processIdentifier() != avatar)
            {
                *self.ivars().previous_app.borrow_mut() = Some(app);
            }
        }
        {
            let mut walk = self.ivars().walk.borrow_mut();
            walk.strip_on = true;
            walk.bubble_on = true;
        }
        self.on_tick();
        if let Some(panel) = self.ivars().panel.borrow().as_ref() {
            panel.makeKeyAndOrderFront(None);
        }
        if let Some(i) = self.ivars().input.borrow().as_ref() {
            NSApplication::sharedApplication(self.mtm()).activate();
            if let Some(panel) = self.ivars().panel.borrow().as_ref() {
                let _ = panel.makeFirstResponder(Some(i));
            }
        }
    }

    fn close_talk(&self) {
        self.ivars().walk.borrow_mut().bubble_on = false;
        if let Some(panel) = self.ivars().panel.borrow().as_ref() {
            let _ = panel.makeFirstResponder(None);
        }
        self.on_tick();
        // Give focus back to the app the chat was opened from, unless the
        // user has already left Avatar or Settings is open. This only
        // activates that running app; it never launches one.
        let Some(app) = self.ivars().previous_app.take() else {
            return;
        };
        let settings_open = self
            .ivars()
            .settings_window
            .borrow()
            .as_ref()
            .is_some_and(|settings| settings.window.isVisible());
        if NSApplication::sharedApplication(self.mtm()).isActive()
            && !settings_open
            && !app.isTerminated()
        {
            app.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }

    fn send_chat(&self) {
        let input = self.ivars().input.borrow();
        let Some(field) = input.as_ref() else {
            return;
        };
        let value = field.stringValue().to_string();
        let trimmed = match validate::message(&value) {
            Ok(trimmed) => trimmed,
            Err(err) => {
                // A silent no-op reads as a frozen Send button; say why. The
                // draft stays in the field.
                if let Some(notice) = validate::rejection_notice(&err) {
                    *self.ivars().shared.last_reply.lock().unwrap() = notice.into();
                    self.open_talk();
                }
                return;
            }
        };
        let backend = self.ivars().shared.backend.load(Ordering::SeqCst);
        let generation = if backend == BACKEND_HARNESS {
            let guide = self.ivars().shared.guide.lock().unwrap();
            let generation = guide.generation();
            if guide.ready_endpoint(generation).is_none() {
                *self.ivars().shared.last_reply.lock().unwrap() = guide.guidance();
                self.open_talk();
                return;
            }
            generation
        } else {
            self.ivars().shared.guide.lock().unwrap().generation()
        };
        {
            let mut pending = self.ivars().shared.pending.lock().unwrap();
            if pending.is_some() || self.ivars().shared.in_flight.load(Ordering::SeqCst) {
                return;
            }
            let settings = self.ivars().settings.borrow();
            *pending = Some(PendingChat {
                backend,
                generation,
                message: trimmed.to_string(),
                style: settings.output_style,
                custom_style: settings.custom_style.clone(),
            });
        }
        self.ivars().recall.borrow_mut().sent(trimmed);
        self.ivars().walk.borrow_mut().reply_expanded = false;
        field.setStringValue(ns_string!(""));
        self.open_talk();
    }

    fn toggle_reply(&self) {
        let mut walk = self.ivars().walk.borrow_mut();
        if !walk.bubble_on {
            return;
        }
        walk.reply_expanded = !walk.reply_expanded;
        drop(walk);
        self.on_tick();
    }

    fn on_tick(&self) {
        if self.ivars().shared.click.swap(false, Ordering::SeqCst) {
            self.open_talk();
        }
        // Send cleared the field; an unanswered message goes back into it
        // unless a new draft is already there.
        if let Some(input) = self.ivars().input.borrow().as_ref() {
            let restored = self
                .ivars()
                .shared
                .unanswered
                .restore(|| input.stringValue().to_string());
            if let Some(message) = restored {
                input.setStringValue(&NSString::from_str(&message));
            }
        }

        let active = theme::active();
        let motion = active.motion;
        let mood = *self
            .ivars()
            .shared
            .mood
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let screen = self
            .ivars()
            .panel
            .borrow()
            .as_ref()
            .and_then(|panel| panel.screen())
            .or_else(|| NSScreen::mainScreen(self.mtm()))
            .expect("screen")
            .visibleFrame();
        let in_flight = {
            let pending = self.ivars().shared.pending.lock().unwrap();
            pending.is_some() || self.ivars().shared.in_flight.load(Ordering::SeqCst)
        };
        let mut presentation = self.ivars().reply_presentation.borrow_mut();
        // Once a streamed reply has text, show it instead of "…thinking".
        let thinking = in_flight && !self.ivars().shared.streaming.load(Ordering::SeqCst);
        let text_changed = presentation.update(
            &self.ivars().shared.last_reply.lock().unwrap(),
            thinking,
            &active.metrics,
        );
        let (reply_height, text_height) = presentation.heights;
        if text_changed {
            if let Some(b) = self.ivars().bubble.borrow().as_ref() {
                b.setStringValue(&NSString::from_str(&presentation.preview));
            }
            if let Some(text) = self.ivars().reply_text.borrow().as_ref() {
                text.setString(&NSString::from_str(&presentation.full));
            }
        }
        let reduce_motion = self.ivars().settings.borrow().reduce_motion
            || NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        let mut walk = self.ivars().walk.borrow_mut();
        if !walk.strip_on {
            drop(walk);
            return;
        }
        walk.t += 1.0;
        let max_x = (screen.size.width
            - OverlayLayout::content_width(walk.bubble_on, &active.metrics)
            - 16.0)
            .max(16.0);
        match mood {
            _ if walk.bubble_on || reduce_motion => {}
            Mood::Thinking | Mood::Asleep => {}
            _ => {
                walk.x += walk.dir * motion.walk_speed;
                if walk.x > max_x {
                    walk.x = max_x;
                    walk.dir = -1.0;
                } else if walk.x < 16.0 {
                    walk.x = 16.0;
                    walk.dir = 1.0;
                }
            }
        }
        let bob = match mood {
            _ if walk.bubble_on || reduce_motion => 0.0,
            Mood::Thinking => (walk.t * motion.thinking_bob_freq).sin() * motion.thinking_bob_amp,
            Mood::Talking => motion.talking_bob_offset,
            _ => ((walk.t * motion.idle_bob_freq).sin() * motion.idle_bob_amp).abs(),
        };
        let x = walk.x;
        let bubble_on = walk.bubble_on;
        let reply_expanded = walk.reply_expanded;
        let mood_changed = walk.last_mood != mood;
        walk.last_mood = mood;
        drop(walk);

        self.apply_layout(OverlayLayout::new(
            screen,
            x,
            bob,
            bubble_on,
            reply_expanded,
            reply_height,
            text_height,
            &active.metrics,
        ));
        if mood_changed {
            if let Some(c) = self.ivars().creature.borrow().as_ref() {
                c.setNeedsDisplay(true);
            }
        }

        if let Some(card) = self.ivars().reply_card.borrow().as_ref() {
            card.setHidden(!bubble_on);
        }
        if let Some(b) = self.ivars().bubble.borrow().as_ref() {
            b.setHidden(!bubble_on || reply_expanded);
        }
        if let Some(scroll) = self.ivars().reply_scroll.borrow().as_ref() {
            scroll.setHidden(!bubble_on || !reply_expanded);
        }
        if let Some(input) = self.ivars().input.borrow().as_ref() {
            input.setHidden(!bubble_on);
        }
        if let Some(send) = self.ivars().send.borrow().as_ref() {
            send.setHidden(!bubble_on);
            // While a reply is pending the button stops it; Return in the
            // field still only sends, so typing ahead never stops a reply.
            let stopping = self.ivars().shared.in_flight.load(Ordering::SeqCst)
                && self.ivars().shared.turns.stopping();
            send.setEnabled(!stopping);
            let (title, action, tip) = if !in_flight {
                (
                    ns_string!("Send"),
                    sel!(sendChat:),
                    ns_string!("Send message (Return)"),
                )
            } else if stopping {
                (
                    ns_string!("Stop"),
                    sel!(stopReply:),
                    ns_string!("Stopping at the backend's next piece of the reply"),
                )
            } else {
                (
                    ns_string!("Stop"),
                    sel!(stopReply:),
                    ns_string!("Stop this reply (⌘.)"),
                )
            };
            if !send.title().isEqualToString(title) || send.action() != Some(action) {
                send.setTitle(title);
                unsafe {
                    send.setAction(Some(action));
                }
            }
            if send
                .toolTip()
                .is_none_or(|current| !current.isEqualToString(tip))
            {
                send.setToolTip(Some(tip));
            }
        }
        if let Some(close) = self.ivars().close.borrow().as_ref() {
            close.setHidden(!bubble_on);
        }
        if let Some(style) = self.ivars().style_control.borrow().as_ref() {
            style.setHidden(!bubble_on);
            style.setEnabled(self.ivars().shared.backend.load(Ordering::Relaxed) == BACKEND_OLLAMA);
        }
        if let Some(settings) = self.ivars().settings_button.borrow().as_ref() {
            settings.setHidden(!bubble_on);
        }
        if let Some(label) = self.ivars().backend_label.borrow().as_ref() {
            label.setHidden(!bubble_on);
            let harness = self.ivars().shared.backend.load(Ordering::Relaxed) == BACKEND_HARNESS;
            let detail = self.ivars().shared.harness_detail.lock().unwrap().clone();
            let remembered = self.ivars().shared.memory.lock().unwrap().len();
            let (label_text, tooltip) =
                harness_setup::panel_label(harness, detail.as_ref(), in_flight, remembered);
            if label.stringValue().to_string() != label_text {
                label.setStringValue(&NSString::from_str(&label_text));
                label.setToolTip(Some(&NSString::from_str(&tooltip)));
            }
        }
        if let Some(button) = self.ivars().see_more.borrow().as_ref() {
            button.setHidden(!bubble_on || in_flight || presentation.raw.is_empty());
            let title = if reply_expanded {
                ns_string!("See Less")
            } else {
                ns_string!("See More")
            };
            if !button.title().isEqualToString(title) {
                button.setTitle(title);
            }
        }
    }

    fn apply_layout(&self, layout: OverlayLayout) {
        if let Some(panel) = self.ivars().panel.borrow().as_ref() {
            panel.setFrame_display(layout.panel, false);
        }
        if let Some(overlay) = self.ivars().overlay.borrow().as_ref() {
            overlay.setFrame(NSRect::new(NSPoint::ZERO, layout.panel.size));
        }
        if let Some(creature) = self.ivars().creature.borrow().as_ref() {
            creature.setFrameOrigin(layout.creature);
        }
        if let Some(card) = self.ivars().reply_card.borrow().as_ref() {
            card.setFrame(layout.card);
        }
        if let Some(bubble) = self.ivars().bubble.borrow().as_ref() {
            bubble.setFrame(layout.bubble);
        }
        let mut text_size = layout.text_size;
        if let Some(scroll) = self.ivars().reply_scroll.borrow().as_ref() {
            scroll.setFrame(layout.bubble);
            // The scroller can consume part of the outer viewport. Wrap at
            // the actual content width so the last glyphs remain readable.
            let content_width = scroll.contentSize().width.max(1.0);
            text_size.height *= text_size.width / content_width;
            text_size.width = content_width;
        }
        if let Some(text) = self.ivars().reply_text.borrow().as_ref() {
            text.setFrame(NSRect::new(NSPoint::ZERO, text_size));
        }
        if let Some(button) = self.ivars().see_more.borrow().as_ref() {
            button.setFrameOrigin(layout.button);
        }
        if let Some(input) = self.ivars().input.borrow().as_ref() {
            input.setFrame(layout.input);
        }
        if let Some(send) = self.ivars().send.borrow().as_ref() {
            send.setFrameOrigin(layout.send);
        }
        if let Some(close) = self.ivars().close.borrow().as_ref() {
            close.setFrameOrigin(layout.close);
        }
        if let Some(style) = self.ivars().style_control.borrow().as_ref() {
            style.setFrame(layout.style);
        }
        if let Some(settings) = self.ivars().settings_button.borrow().as_ref() {
            settings.setFrameOrigin(layout.settings);
        }
        if let Some(label) = self.ivars().backend_label.borrow().as_ref() {
            label.setFrame(layout.backend);
        }
    }
}

fn creature_width(metrics: &theme::Metrics) -> f64 {
    metrics.creature_h * (589.0 / 778.0)
}

fn ns_color(c: theme::Rgba) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.r, c.g, c.b, c.a)
}

/// The theme's ink, or the system's adaptive label color when the theme
/// tracks Appearance instead of fixing one.
fn text_color(active: &theme::Theme) -> Retained<NSColor> {
    match active.palette.text_color {
        Some(c) => ns_color(c),
        None => NSColor::labelColor(),
    }
}

/// Build a client for the resolved scheme without hiding certificate rejection.
fn build_harness_client(
    endpoint: discover::Reachable,
    cert: Option<&[u8]>,
    jar: &Arc<SessionJar>,
) -> Result<Client, ClientError> {
    let origin = match endpoint {
        discover::Reachable::Http(port) => {
            return Client::with_jar(LoopbackOrigin::from_port(port), Arc::clone(jar));
        }
        discover::Reachable::Https(port) => LoopbackOrigin::from_port_https(port),
        discover::Reachable::HttpsV6(port) => {
            LoopbackOrigin::parse_https(&format!("https://[::1]:{port}"))?
        }
    };
    Client::https_with_jar(
        origin,
        cert.ok_or(ClientError::CertMismatch)?,
        Arc::clone(jar),
    )
}

/// The status worker's client, kept until the harness stops answering or its
/// pinned certificate changes, so a healthy check is one request.
struct StatusClient {
    cert: Option<Vec<u8>>,
    endpoint: discover::Reachable,
    client: Client,
}

enum HarnessProbe {
    Confirmed(discover::Reachable, Status),
    RateLimited,
    CertMismatch,
    Unavailable,
}

fn ollama_health(ollama: Option<&Ollama>) -> Health {
    match ollama
        .ok_or(OllamaError::Unreachable)
        .and_then(Ollama::tags_ok)
    {
        Ok(true) => Health::Ready {
            api_key_optional: true,
            model: ollama::MODEL.into(),
            provider: "ollama".into(),
        },
        Err(OllamaError::Unreachable) => Health::Asleep,
        Ok(false) | Err(_) => Health::Sick,
    }
}

fn harness_probe(
    cache: &mut Option<StatusClient>,
    http_fallback: &mut discover::HttpFallback,
    preferred: u16,
    home_dir: &std::path::Path,
    jar: &Arc<SessionJar>,
) -> HarnessProbe {
    let probe = harness_probe_once(cache, *http_fallback, preferred, home_dir, jar);
    match &probe {
        HarnessProbe::CertMismatch => {
            *cache = None;
            *http_fallback = discover::HttpFallback::Forbidden;
        }
        HarnessProbe::Confirmed(
            discover::Reachable::Https(_) | discover::Reachable::HttpsV6(_),
            _,
        ) => {
            *http_fallback = discover::HttpFallback::Allowed;
        }
        _ => {}
    }
    probe
}

fn harness_probe_once(
    cache: &mut Option<StatusClient>,
    http_fallback: discover::HttpFallback,
    preferred: u16,
    home_dir: &std::path::Path,
    jar: &Arc<SessionJar>,
) -> HarnessProbe {
    let cert = home::read_pinned_cert(home_dir);
    // A pin that exists but cannot be read right now (mid-rotation, bad
    // permissions) is still a TLS home: never probe plain HTTP for it.
    let http_fallback = if cert.is_none() && home::pinned_cert_present(home_dir) {
        discover::HttpFallback::Forbidden
    } else {
        http_fallback
    };
    if let Some(cached) = cache.as_ref().filter(|c| c.cert == cert) {
        match cached.client.status() {
            Ok(status) => return HarnessProbe::Confirmed(cached.endpoint, status),
            Err(ClientError::RateLimited) => return HarnessProbe::RateLimited,
            Err(ClientError::CertMismatch) => return HarnessProbe::CertMismatch,
            _ => {}
        }
    }
    *cache = None;
    let reachable = match discover::resolve_reachable(preferred, cert.as_deref(), http_fallback) {
        Ok(Some(reachable)) => reachable,
        Err(ClientError::CertMismatch) => return HarnessProbe::CertMismatch,
        _ if http_fallback == discover::HttpFallback::Forbidden => {
            return HarnessProbe::CertMismatch
        }
        _ => return HarnessProbe::Unavailable,
    };
    let client = build_harness_client(reachable, cert.as_deref(), jar);
    let client = match client {
        Ok(client) => client,
        Err(ClientError::CertMismatch) => return HarnessProbe::CertMismatch,
        Err(_) => return HarnessProbe::Unavailable,
    };
    let probe = match client.status() {
        Ok(status) => HarnessProbe::Confirmed(reachable, status),
        Err(ClientError::RateLimited) => HarnessProbe::RateLimited,
        Err(ClientError::CertMismatch) => return HarnessProbe::CertMismatch,
        Err(_) => HarnessProbe::Unavailable,
    };
    *cache = Some(StatusClient {
        cert,
        endpoint: reachable,
        client,
    });
    probe
}

/// The bubble preview, held to the rows its fixed-height frame can show.
fn fitted_preview(reply: &str, in_flight: bool, metrics: &theme::Metrics) -> String {
    let rows = (metrics.bubble_h / metrics.reply_line_h).floor() as usize;
    display::fit_lines(
        &preview_text(reply, in_flight),
        metrics.reply_chars_per_line,
        rows.max(1),
    )
}

fn preview_text(reply: &str, in_flight: bool) -> String {
    if in_flight {
        "…thinking".into()
    } else if reply.is_empty() {
        "A little company for your next idea.\nAsk a question below — Return or Send starts the conversation.".into()
    } else {
        display::bubble_text(reply)
    }
}

fn reply_text(reply: &str, in_flight: bool) -> String {
    if in_flight {
        "…thinking".into()
    } else if reply.is_empty() {
        "A little company for your next idea.\nAsk a question below — Return or Send starts the conversation.".into()
    } else {
        display::expanded_text(reply)
    }
}

fn expanded_reply_heights(text: &str, metrics: &theme::Metrics) -> (f64, f64) {
    let theme::Metrics {
        reply_chars_per_line: REPLY_CHARS_PER_LINE,
        reply_line_h: REPLY_LINE_H,
        bubble_h: BUBBLE_H,
        max_expanded_reply_h: MAX_EXPANDED_REPLY_H,
        ..
    } = *metrics;
    let lines = text
        .lines()
        .map(|line| line.chars().count().max(1).div_ceil(REPLY_CHARS_PER_LINE))
        .sum::<usize>()
        .max(1);
    let full = (lines as f64 * REPLY_LINE_H + 12.0).max(BUBBLE_H);
    (full.min(MAX_EXPANDED_REPLY_H), full)
}

/// How often a streamed reply is copied into the bubble. The reply so far is
/// re-rendered whole, so every delta would be wasted work.
const STREAM_REDRAW: Duration = Duration::from_millis(60);

/// Shows one step of a streamed reply, unless the user has since picked
/// another backend: then the turn is stopped, which closes the connection
/// and makes Harness or Ollama abort it. The backend selection is checked
/// and the bubble written under the guide lock, so a late event can never
/// overwrite the note a new selection just put there.
fn stream_event(
    shared: &Shared,
    backend: u8,
    generation: u64,
    shown: &mut Option<Instant>,
    event: ChatEvent<'_>,
) -> Flow {
    let guide = shared.guide.lock().unwrap();
    if shared.backend.load(Ordering::SeqCst) != backend
        || !guide.still_selected(generation, backend == BACKEND_HARNESS)
    {
        return Flow::Stop;
    }
    let text = match event {
        ChatEvent::Text(_) if shown.is_some_and(|at| at.elapsed() < STREAM_REDRAW) => {
            return Flow::Continue
        }
        ChatEvent::Text(text) => text.to_string(),
        ChatEvent::ConfirmFetch { origin, wait_sec } => {
            harness_setup::confirm_fetch_notice(&origin, wait_sec)
        }
    };
    *shown = Some(Instant::now());
    *shared.last_reply.lock().unwrap() = text;
    shared.streaming.store(true, Ordering::SeqCst);
    Flow::Continue
}

/// After **Stop**: what arrived stays on screen, marked, and can be copied;
/// the message is already on its way back to the field.
fn keep_stopped_reply(shared: &Shared, partial: &str) {
    match display::stopped_reply(partial) {
        Some(text) => {
            *shared.last_answer.lock().unwrap() = text.clone();
            *shared.last_reply.lock().unwrap() = text;
        }
        None => {
            *shared.last_reply.lock().unwrap() = display::STOPPED_BEFORE_REPLY.into();
        }
    }
}

// ponytail: auth waits delay expiry; use the status worker if strict timing is needed.
fn expire_talking(deadline: &mut Option<Instant>, talking: &AtomicBool, now: Instant) {
    if deadline.is_some_and(|at| now >= at) {
        *deadline = None;
        talking.store(false, Ordering::SeqCst);
    }
}

fn spawn_workers(shared: Arc<Shared>) {
    let home_dir = home::default_home();
    let preferred = home::port_from_home(&home_dir);
    let status_ollama = Ollama::new().ok();
    std::thread::Builder::new()
        .name("cg-agent-status".into())
        .spawn({
            let shared = Arc::clone(&shared);
            let home_dir = home_dir.clone();
            move || {
                let mut cache = None::<StatusClient>;
                let mut http_fallback = discover::HttpFallback::Allowed;
                let mut health = Health::Asleep;
                let mut polled = None::<(u8, Instant)>;
                loop {
                    let backend = shared.backend.load(Ordering::Relaxed);
                    let due = shared.repoll.swap(false, Ordering::SeqCst)
                        || polled.is_none_or(|(b, at)| b != backend || at.elapsed() >= POLL_EVERY);
                    if due {
                        if polled.is_some_and(|(previous, _)| previous != backend) {
                            health = Health::Asleep;
                        }
                        health = if backend == BACKEND_OLLAMA {
                            ollama_health(status_ollama.as_ref())
                        } else {
                            let generation = shared.guide.lock().unwrap().generation();
                            let probe = harness_probe(&mut cache, &mut http_fallback, preferred, &home_dir, &shared.jar);
                            let mut guide = shared.guide.lock().unwrap();
                            if !guide.current(generation) {
                                Health::Asleep
                            } else {
                                let next = match probe {
                                    HarnessProbe::Confirmed(endpoint, status) => {
                                        *shared.harness_detail.lock().unwrap() =
                                            harness_setup::describe(&status);
                                        let changed =
                                            guide.observe(generation, Some((endpoint, &status)));
                                        if changed {
                                            *shared.last_reply.lock().unwrap() =
                                                guide.guidance();
                                        }
                                        if matches!(guide.phase(), Phase::Ready(_)) {
                                            Health::Ready {
                                                api_key_optional: status.api_key_optional,
                                                model: status.model,
                                                provider: status.provider,
                                            }
                                        } else {
                                            Health::Sick
                                        }
                                    }
                                    HarnessProbe::CertMismatch => {
                                        *shared.harness_detail.lock().unwrap() = None;
                                        guide.observe(generation, None);
                                        *shared.last_reply.lock().unwrap() =
                                            "harness certificate changed — verify it, then re-check trust".into();
                                        Health::Sick
                                    }
                                    HarnessProbe::RateLimited => health.clone(),
                                    HarnessProbe::Unavailable => {
                                        *shared.harness_detail.lock().unwrap() = None;
                                        if guide.observe(generation, None) {
                                            *shared.last_reply.lock().unwrap() =
                                                guide.guidance();
                                        }
                                        Health::Asleep
                                    }
                                };
                                next
                            }
                        };
                        polled = Some((backend, Instant::now()));
                    }
                    // The creature talks while a streamed reply is arriving.
                    let streaming = shared.streaming.load(Ordering::Relaxed);
                    let input = health.input(
                        shared.in_flight.load(Ordering::Relaxed) && !streaming,
                        shared.talking.load(Ordering::Relaxed) || streaming,
                    );
                    *shared.mood.lock().unwrap_or_else(PoisonError::into_inner) = mood::mood(input);
                    std::thread::sleep(MOOD_EVERY);
                }
            }
        })
        .expect("status thread");

    std::thread::Builder::new()
        .name("cg-agent-chat".into())
        .spawn({
            let shared = Arc::clone(&shared);
            let home_dir = home_dir.clone();
            move || {
                let mut last_endpoint = None;
                let mut harness = None::<Client>;
                let ollama = Ollama::new().ok();
                let mut session = None::<String>;
                let mut talking_deadline = None;
                loop {
                    expire_talking(&mut talking_deadline, &shared.talking, Instant::now());
                    let password_change = {
                        shared
                            .pending_password_change
                            .lock()
                            .unwrap()
                            .take()
                    };
                    if let Some((generation, current_password, password)) = password_change {
                        let endpoint = shared.guide.lock().unwrap().reset_endpoint(generation);
                        if let Some(endpoint) = endpoint {
                            if last_endpoint != Some(endpoint) || harness.is_none() {
                                let cert = home::read_pinned_cert(&home_dir);
                                harness = build_harness_client(endpoint, cert.as_deref(), &shared.jar).ok();
                                session = None;
                                last_endpoint = Some(endpoint);
                            }
                            let result = harness.as_mut().ok_or(ClientError::Unreachable)
                                .and_then(|client| client.change_password(&current_password, &password));
                            let mut guide = shared.guide.lock().unwrap();
                            if guide.current(generation) {
                                match result {
                                    Ok(()) if guide.password_changed(generation) => {
                                        session = None;
                                        shared.repoll.store(true, Ordering::SeqCst);
                                        *shared.last_reply.lock().unwrap() =
                                            "password changed — verifying Harness…".into();
                                    }
                                    Err(e) => {
                                        *shared.last_reply.lock().unwrap() =
                                            format!("password reset failed: {e}");
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    let login = { shared.pending_login.lock().unwrap().take() };
                    if let Some((generation, username, password)) = login {
                        let endpoint = shared.guide.lock().unwrap().endpoint(generation);
                        if let Some(endpoint) = endpoint {
                            if last_endpoint != Some(endpoint) || harness.is_none() {
                                let cert = home::read_pinned_cert(&home_dir);
                                harness = build_harness_client(endpoint, cert.as_deref(), &shared.jar).ok();
                                session = None;
                                last_endpoint = Some(endpoint);
                            }
                            let result = harness.as_mut().ok_or(ClientError::Unreachable)
                                .and_then(|client| client.login(&username, &password));
                            let mut guide = shared.guide.lock().unwrap();
                            if guide.current(generation) {
                                match result {
                                    Ok(info) if guide.login_result(generation, info.must_change_password) => {
                                        session = None;
                                        if !info.must_change_password {
                                            shared.repoll.store(true, Ordering::SeqCst);
                                        }
                                        *shared.last_reply.lock().unwrap() = if info.must_change_password {
                                            guide.guidance()
                                        } else {
                                            format!("logged in as {} — verifying Harness…", info.username)
                                        };
                                    }
                                    Err(e) => {
                                        *shared.last_reply.lock().unwrap() = format!("login failed: {e}");
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }

                    let (msg, turn) = {
                        let mut pending = shared.pending.lock().unwrap();
                        let msg = pending.take();
                        // Publish busy before releasing the queue lock: Return and
                        // Send must never slip a second message into this handoff,
                        // and Stop sees either the queued message or this turn.
                        let turn = if msg.is_some() {
                            shared.in_flight.store(true, Ordering::SeqCst);
                            shared.turns.begin()
                        } else {
                            0
                        };
                        (msg, turn)
                    };
                    if let Some(PendingChat { backend, generation, message, style, custom_style }) = msg {
                        if shared.backend.load(Ordering::SeqCst) != backend
                            || shared.guide.lock().unwrap().generation() != generation
                        {
                            shared.unanswered.hold(message);
                            shared.in_flight.store(false, Ordering::SeqCst);
                            continue;
                        }
                        let endpoint = if backend == BACKEND_HARNESS {
                            let guide = shared.guide.lock().unwrap();
                            let Some(endpoint) = guide.ready_endpoint(generation) else {
                                *shared.last_reply.lock().unwrap() = guide.guidance();
                                shared.unanswered.hold(message);
                                shared.in_flight.store(false, Ordering::SeqCst);
                                continue;
                            };
                            Some(endpoint)
                        } else {
                            None
                        };
                        talking_deadline = None;
                        shared.talking.store(false, Ordering::SeqCst);
                        if backend == BACKEND_OLLAMA {
                            let mut shown = None::<Instant>;
                            let mut partial = String::new();
                            let (epoch, earlier) = shared.memory.lock().unwrap().recall();
                            let result = ollama
                                .as_ref()
                                .ok_or(OllamaError::Unreachable)
                                .and_then(|o| {
                                    o.chat_turn(&message, &earlier, style, &custom_style, &mut |text| {
                                        partial.clear();
                                        partial.push_str(text);
                                        if shared.turns.stop_requested(turn) {
                                            return Flow::Stop;
                                        }
                                        stream_event(&shared, backend, generation, &mut shown, ChatEvent::Text(text))
                                    })
                                });
                            // Held while the result is written, like the
                            // Harness branch: a selection made meanwhile
                            // either lands first and is seen here, or waits.
                            let guide = shared.guide.lock().unwrap();
                            if shared.backend.load(Ordering::SeqCst) != backend
                                || !guide.still_selected(generation, false)
                            {
                                shared.unanswered.hold(message);
                                shared.in_flight.store(false, Ordering::SeqCst);
                                shared.streaming.store(false, Ordering::SeqCst);
                                continue;
                            }
                            if result.is_ok() {
                                // `partial` is the model's own words, without
                                // the notes appended to the reply.
                                shared.memory.lock().unwrap().remember(epoch, &message, &partial);
                            } else {
                                shared.unanswered.hold(message);
                            }
                            match result {
                                Ok(reply) => {
                                    *shared.last_answer.lock().unwrap() = reply.clone();
                                    *shared.last_reply.lock().unwrap() = reply;
                                    talking_deadline = Some(Instant::now() + Duration::from_secs(8));
                                    shared.talking.store(true, Ordering::SeqCst);
                                }
                                Err(OllamaError::Unreachable) => {
                                    *shared.last_reply.lock().unwrap() = "ollama asleep".into();
                                }
                                Err(OllamaError::ModelMissing) => {
                                    *shared.last_reply.lock().unwrap() =
                                        "pull qwen3.8:27b-mlx".into();
                                }
                                Err(OllamaError::Cancelled) if shared.turns.stop_requested(turn) => {
                                    keep_stopped_reply(&shared, &partial);
                                }
                                Err(e) => {
                                    *shared.last_reply.lock().unwrap() = format!("ollama: {e}");
                                }
                            }
                        } else {
                            let mut partial = String::new();
                            let result = (|| {
                                let endpoint = endpoint.unwrap();
                                if last_endpoint != Some(endpoint) || harness.is_none() {
                                    let cert = home::read_pinned_cert(&home_dir);
                                    harness = build_harness_client(endpoint, cert.as_deref(), &shared.jar).ok();
                                    session = None;
                                    last_endpoint = Some(endpoint);
                                }
                                let client = harness.as_mut().ok_or(ClientError::Unreachable)?;
                                if session.is_none() {
                                    session = Some(client.ensure_session()?);
                                }
                                let mut shown = None::<Instant>;
                                let mut on_event = |event: ChatEvent<'_>| {
                                    if let ChatEvent::Text(text) = &event {
                                        partial.clear();
                                        partial.push_str(text);
                                    }
                                    if shared.turns.stop_requested(turn) {
                                        return Flow::Stop;
                                    }
                                    stream_event(&shared, backend, generation, &mut shown, event)
                                };
                                match client.chat_stream(session.as_deref().unwrap(), &message, &mut on_event) {
                                    // Cleared in the console or owned by another
                                    // account now: pick up (or create) ours, once.
                                    Err(ClientError::SessionGone) => {
                                        let id = session.insert(client.ensure_session()?);
                                        client.chat_stream(id, &message, &mut on_event)
                                    }
                                    other => other,
                                }
                            })();
                            // Rebuild next time: the harness may have restarted
                            // elsewhere or renewed its certificate.
                            if matches!(
                                result,
                                Err(ClientError::Unreachable | ClientError::CertMismatch)
                            ) {
                                harness = None;
                            }
                            let mut guide = shared.guide.lock().unwrap();
                            if !guide.current(generation) {
                                shared.unanswered.hold(message);
                                shared.in_flight.store(false, Ordering::SeqCst);
                                shared.streaming.store(false, Ordering::SeqCst);
                                continue;
                            }
                            if result.is_err() {
                                shared.unanswered.hold(message);
                            }
                            match result {
                                Ok(reply) => {
                                    let mut text = reply.reply;
                                    if !reply.web_tools.is_empty() {
                                        text = display::with_web_tools_note(&text, reply.web_tools.len());
                                    }
                                    *shared.last_answer.lock().unwrap() = text.clone();
                                    *shared.last_reply.lock().unwrap() = text;
                                    talking_deadline = Some(Instant::now() + Duration::from_secs(8));
                                    shared.talking.store(true, Ordering::SeqCst);
                                }
                                Err(ClientError::RateLimited) => {
                                    *shared.last_reply.lock().unwrap() =
                                        "harness is rate limiting — wait a few seconds".into();
                                }
                                Err(ClientError::ChatBusy) => {
                                    *shared.last_reply.lock().unwrap() =
                                        "Harness is finishing another reply — try again in a moment".into();
                                }
                                Err(ClientError::LoginRequired) => {
                                    guide.auth_required(generation, false);
                                    *shared.last_reply.lock().unwrap() = guide.guidance();
                                }
                                Err(ClientError::PasswordChangeRequired) => {
                                    guide.auth_required(generation, true);
                                    *shared.last_reply.lock().unwrap() = guide.guidance();
                                }
                                Err(ClientError::CertMismatch) => {
                                    *shared.last_reply.lock().unwrap() =
                                        "harness certificate changed — verify it, then re-check trust".into();
                                }
                                Err(ClientError::KeyRequired) => {
                                    *shared.last_reply.lock().unwrap() =
                                        "key required — use the console".into();
                                }
                                Err(ClientError::Unreachable) => {
                                    *shared.last_reply.lock().unwrap() = "harness asleep".into();
                                }
                                Err(ClientError::Cancelled) if shared.turns.stop_requested(turn) => {
                                    keep_stopped_reply(&shared, &partial);
                                }
                                Err(ClientError::StreamInterrupted) => {
                                    *shared.last_reply.lock().unwrap() =
                                        "Harness stopped before finishing that reply — send it again".into();
                                }
                                Err(e) => {
                                    *shared.last_reply.lock().unwrap() = format!("harness error: {e}");
                                }
                            }
                        }
                        // Busy ends first: while it is set, clearing `streaming`
                        // would flash "…thinking" over the finished reply.
                        shared.in_flight.store(false, Ordering::SeqCst);
                        shared.streaming.store(false, Ordering::SeqCst);
                    } else {
                        std::thread::sleep(Duration::from_millis(80));
                    }
                }
            }
        })
        .expect("chat thread");
}

pub fn run() {
    let shared = Arc::new(Shared::new());
    spawn_workers(Arc::clone(&shared));

    let mtm = MainThreadMarker::new().expect("GUI on main thread");
    let app = NSApplication::sharedApplication(mtm);
    let delegate = Delegate::new(mtm, shared);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_reply_keeps_talking_until_its_own_deadline() {
        let start = Instant::now();
        let talking = AtomicBool::new(true);
        let mut deadline = Some(start + Duration::from_secs(8));
        expire_talking(&mut deadline, &talking, start + Duration::from_secs(7));
        assert!(talking.load(Ordering::SeqCst));
        deadline = Some(start + Duration::from_secs(15));
        expire_talking(&mut deadline, &talking, start + Duration::from_secs(8));
        assert!(talking.load(Ordering::SeqCst));
        expire_talking(&mut deadline, &talking, start + Duration::from_secs(15));
        assert!(!talking.load(Ordering::SeqCst));
        assert!(deadline.is_none());
    }

    #[test]
    fn certificate_rejection_survives_missing_cert_on_later_poll() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("tls")).unwrap();
        let cert_path = home.path().join("tls/server.pem");
        std::fs::write(
            &cert_path,
            "-----BEGIN CERTIFICATE-----\ninvalid\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        let mut server = mockito::Server::new();
        let request = server.mock("GET", "/api/status").expect(0).create();
        let port = url::Url::parse(&server.url()).unwrap().port().unwrap();
        let mut cache = None;
        let mut fallback = discover::HttpFallback::Allowed;
        let jar = Arc::default();
        assert!(matches!(
            harness_probe(&mut cache, &mut fallback, port, home.path(), &jar),
            HarnessProbe::CertMismatch
        ));
        assert_eq!(fallback, discover::HttpFallback::Forbidden);
        assert!(cache.is_none());
        std::fs::remove_file(cert_path).unwrap();
        assert!(matches!(
            harness_probe(&mut cache, &mut fallback, port, home.path(), &jar),
            HarnessProbe::CertMismatch
        ));
        assert_eq!(fallback, discover::HttpFallback::Forbidden);
        assert!(cache.is_none());
        request.assert();
    }

    #[test]
    fn ipv6_discovery_client_keeps_the_confirmed_address() {
        let cert = b"-----BEGIN CERTIFICATE-----
MIIDQDCCAiigAwIBAgIUMDtxYF827xGvesjv4aFLv9ZggHQwDQYJKoZIhvcNAQEL
BQAwFDESMBAGA1UEAwwJMTI3LjAuMC4xMB4XDTI2MDkyODA0NTgyM1oXDTI2MDkz
MDA0NTgyM1owFDESMBAGA1UEAwwJMTI3LjAuMC4xMIIBIjANBgkqhkiG9w0BAQEF
AAOCAQ8AMIIBCgKCAQEAtx90E9cLXevCuzJlXkBXTPxbkuFkCcWw17WtHpkqE+ax
a8T1miE/MI8tS2cmzEWMEsBVch1rSFK9zjvxkBjSzUl9c0UjdWV7ZBRnPrwKUxp6
rJKjhnBQV2PdMu/aN75TinbQ2zrZwxF3z7YyuYzJF51JhUJwLgEk5dHja6/JcAlS
3DvrYkX+reHWIy7gEjrmnmIKIGZLSFns7gNCX/6u3M/A1MFMCf3XHPtgCdlobLZD
KfjtU/r0lC6SPJOQjxMxHUz+npjXZm8KP5Fqr7QdL0MbnoXctRbcYfLzBIzqgOg5
hLyziukAhKukDEiWxFAr+XDsXGix4P/suzpFXurKRQIDAQABo4GJMIGGMB0GA1Ud
DgQWBBRkBEC+lim2enZdrkBUZP3pAN0KxzAfBgNVHSMEGDAWgBRkBEC+lim2enZd
rkBUZP3pAN0KxzAhBgNVHREEGjAYhwR/AAABhxAAAAAAAAAAAAAAAAAAAAABMAwG
A1UdEwEB/wQCMAAwEwYDVR0lBAwwCgYIKwYBBQUHAwEwDQYJKoZIhvcNAQELBQAD
ggEBAHauA2ZHhmy1oPcBTW9IQ/m58RJikYBQAEyDRXoTmNo2HvsVtLi0VuBP3F4M
acma09lv7uJ5F/KjbM83pH5rGHUga3+Fm4/I5czFv58Exd6uNPsM18+BWrAsDg1v
nFYebmD1Ass8QhA9teyrZN3B33DXplUnIL1O/jh5nQTBbhJ6zYGnc0His67zrLwg
pdXGPUOUoW4Iq3GjnZmGmV49C57yRSrtaic/Lq94YIjbZXQbnHr375ZBQLkzivTq
dCutk0xvqDJOMQPzR8ekTw8sktOTFh8y14QdaI93uPOTudcG0Sp0PlxXiQncElcc
a+VhHbrWdvoCoROeKF3msYiqjFE=
-----END CERTIFICATE-----
";
        let client = build_harness_client(
            discover::Reachable::HttpsV6(8790),
            Some(cert),
            &Arc::default(),
        )
        .unwrap();
        assert_eq!(client.origin().as_str(), "https://[::1]:8790");
    }

    #[test]
    fn a_streamed_reply_reaches_the_bubble_until_another_backend_is_picked() {
        let shared = Shared::new();
        let shown_text = || shared.last_reply.lock().unwrap().clone();
        let generation = shared.guide.lock().unwrap().generation();
        let mut shown = None;
        let step = |shown: &mut Option<Instant>, text| {
            stream_event(
                &shared,
                BACKEND_OLLAMA,
                generation,
                shown,
                ChatEvent::Text(text),
            )
        };
        // Direct Ollama, the launch default, streams into the bubble.
        assert_eq!(step(&mut shown, "Hel"), Flow::Continue);
        assert_eq!(shown_text(), "Hel");
        assert!(shared.streaming.load(Ordering::SeqCst));
        // Inside the redraw interval the read goes on without a redraw.
        assert_eq!(step(&mut shown, "Hell"), Flow::Continue);
        assert_eq!(shown_text(), "Hel");
        shown = Some(Instant::now() - STREAM_REDRAW);
        assert_eq!(step(&mut shown, "Hello"), Flow::Continue);
        assert_eq!(shown_text(), "Hello");
        // Picking Harness stops the turn and keeps that selection's note.
        shared.guide.lock().unwrap().select(true);
        shared.backend.store(BACKEND_HARNESS, Ordering::SeqCst);
        *shared.last_reply.lock().unwrap() = "note".into();
        assert_eq!(step(&mut None, "Hello!"), Flow::Stop);
        assert_eq!(shown_text(), "note");
        // A Harness stream under the new selection is live; the old
        // selection's generation is not, on either backend.
        let harness = shared.guide.lock().unwrap().generation();
        let harness_step = |generation, text| {
            stream_event(
                &shared,
                BACKEND_HARNESS,
                generation,
                &mut None,
                ChatEvent::Text(text),
            )
        };
        assert_eq!(harness_step(generation, "stale"), Flow::Stop);
        assert_eq!(harness_step(harness, "hi"), Flow::Continue);
        assert_eq!(shown_text(), "hi");
        // Back to Direct Ollama: the Harness stream stops in turn.
        shared.guide.lock().unwrap().select(false);
        shared.backend.store(BACKEND_OLLAMA, Ordering::SeqCst);
        assert_eq!(harness_step(harness, "late"), Flow::Stop);
        assert_eq!(shown_text(), "hi");
    }

    #[test]
    fn direct_ollama_is_the_launch_default() {
        assert_eq!(DEFAULT_BACKEND, BACKEND_OLLAMA);
    }

    #[test]
    fn panel_is_only_as_large_as_the_interactive_views() {
        // Pinned to the classic theme's own numbers via an explicit
        // `&theme::CLASSIC.metrics` argument (not `theme::active()`), so
        // this stays a fixed characterization of that theme no matter what
        // `CG_AGENT_THEME` is set to in the test environment.
        let metrics = theme::CLASSIC.metrics;
        let theme::Metrics {
            bubble_w: BUBBLE_W,
            bubble_h: BUBBLE_H,
            creature_h: CREATURE_H,
            ..
        } = metrics;
        let screen = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0));
        let idle = OverlayLayout::new(
            screen, 100.0, 0.0, false, false, BUBBLE_H, BUBBLE_H, &metrics,
        );
        assert_eq!(idle.panel.size.width, creature_width(&metrics));
        assert_eq!(idle.panel.size.height, CREATURE_H);

        let talk = OverlayLayout::new(
            screen, 100.0, 8.0, true, false, BUBBLE_H, BUBBLE_H, &metrics,
        );
        assert_eq!(talk.panel.size.width, BUBBLE_W);
        assert_eq!(
            talk.panel.size.height,
            BUBBLE_H + CREATURE_H + metrics.gap * 2.0 + metrics.toolbar_h + metrics.padding * 2.0
        );
        assert_eq!(talk.creature.x, 0.0);
        assert!(talk.input.origin.y >= 0.0);
        assert!(talk.bubble.origin.y + BUBBLE_H <= talk.panel.size.height);
        assert!(idle.card.size.height > 0.0);
        assert!(talk.button.y + metrics.see_more_h < talk.bubble.origin.y);
        assert!(talk.close.y + metrics.input_h < talk.bubble.origin.y);
        assert!(talk.backend.origin.y + talk.backend.size.height < talk.bubble.origin.y);
        assert!(talk.input.origin.x + talk.input.size.width < talk.send.x);
    }

    #[test]
    fn expanded_chat_stays_inside_visible_frames_with_negative_origins() {
        for metrics in [theme::CLASSIC.metrics, theme::FABLE_PROTOCOL.metrics] {
            for screen in [
                NSRect::new(NSPoint::new(0.0, 48.0), NSSize::new(1440.0, 828.0)),
                NSRect::new(NSPoint::new(-1680.0, -120.0), NSSize::new(1680.0, 970.0)),
                NSRect::new(NSPoint::new(100.0, 200.0), NSSize::new(600.0, 480.0)),
            ] {
                for x in [-100.0, 100.0, screen.size.width + 100.0] {
                    let layout = OverlayLayout::new(
                        screen,
                        x,
                        8.0,
                        true,
                        true,
                        metrics.max_expanded_reply_h,
                        2_000.0,
                        &metrics,
                    );
                    assert!(layout.panel.origin.x >= screen.origin.x);
                    assert!(layout.panel.origin.y >= screen.origin.y);
                    assert!(
                        layout.panel.origin.x + layout.panel.size.width
                            <= screen.origin.x + screen.size.width
                    );
                    assert!(
                        layout.panel.origin.y + layout.panel.size.height
                            <= screen.origin.y + screen.size.height
                    );
                    assert!(
                        layout.bubble.origin.y + layout.bubble.size.height
                            < layout.panel.size.height
                    );
                    assert!(layout.text_size.height > layout.bubble.size.height);
                    assert!(layout.button.y + metrics.see_more_h < layout.bubble.origin.y);
                    assert!(layout.input.origin.x + layout.input.size.width < layout.send.x);
                    assert!(
                        layout.backend.origin.x + layout.backend.size.width < layout.style.origin.x
                    );
                    assert!(layout.style.origin.x + layout.style.size.width < layout.settings.x);
                    assert!(layout.settings.x + metrics.action_w < layout.button.x);
                    assert!(layout.button.x + metrics.see_more_w < layout.close.x);
                    let without_bob = OverlayLayout::new(
                        screen,
                        x,
                        0.0,
                        true,
                        true,
                        metrics.max_expanded_reply_h,
                        2_000.0,
                        &metrics,
                    );
                    assert_eq!(layout.panel, without_bob.panel);
                }
            }
        }
    }

    #[test]
    fn expanded_reply_grows_then_scrolls() {
        let metrics = theme::CLASSIC.metrics;
        let theme::Metrics {
            bubble_h: BUBBLE_H,
            max_expanded_reply_h: MAX_EXPANDED_REPLY_H,
            ..
        } = metrics;
        let (short_visible, short_full) = expanded_reply_heights("short reply", &metrics);
        assert_eq!(short_visible, BUBBLE_H);
        assert_eq!(short_full, BUBBLE_H);

        let (visible, full) = expanded_reply_heights(&"x".repeat(8_000), &metrics);
        assert_eq!(visible, MAX_EXPANDED_REPLY_H);
        assert!(full > visible);
    }

    #[test]
    fn both_backends_share_the_same_reply_renderer() {
        assert_eq!(reply_text("harness reply", false), "harness reply");
        assert_eq!(reply_text("ollama reply", false), "ollama reply");
    }

    #[test]
    fn unchanged_reply_does_not_replace_native_text_on_animation_ticks() {
        let metrics = theme::CLASSIC.metrics;
        let mut presentation = ReplyPresentation::new(&metrics);
        assert_eq!(presentation.preview, "A little company for your next idea.\nAsk a question below — Return or Send starts the conversation.");
        assert!(presentation.update("a completed reply", false, &metrics));
        for _ in 0..60 {
            assert!(!presentation.update("a completed reply", false, &metrics));
        }
        assert_eq!(presentation.full, "a completed reply");

        // A repeated answer still needs rendering when a thinking turn ends.
        assert!(presentation.update("a completed reply", true, &metrics));
        assert_eq!(presentation.full, "…thinking");
        assert!(presentation.update("a completed reply", false, &metrics));
        assert_eq!(presentation.full, "a completed reply");
        assert!(presentation.update("", false, &metrics));
        assert_eq!(presentation.full, "A little company for your next idea.\nAsk a question below — Return or Send starts the conversation.");
    }

    #[test]
    fn changed_replies_refresh_sanitization_limits_and_height_for_both_themes() {
        for metrics in [theme::CLASSIC.metrics, theme::FABLE_PROTOCOL.metrics] {
            let mut presentation = ReplyPresentation::new(&metrics);
            let raw = format!("\u{1b}[31m{}\0", "界".repeat(9_000));
            assert!(presentation.update(&raw, false, &metrics));
            assert_eq!(presentation.preview.chars().count(), 401);
            assert_eq!(presentation.full.chars().count(), 8_001);
            assert!(!presentation.full.contains('\u{1b}'));
            assert!(!presentation.full.contains('\0'));
            assert_eq!(presentation.heights.0, metrics.max_expanded_reply_h);
            assert!(presentation.heights.1 > presentation.heights.0);

            assert!(presentation.update("short", false, &metrics));
            assert_eq!(presentation.full, "short");
            assert_eq!(presentation.heights, (metrics.bubble_h, metrics.bubble_h));
        }
    }

    #[test]
    fn fable_protocol_lays_out_differently_from_classic() {
        let screen = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0));
        let for_theme = |metrics: &theme::Metrics| {
            OverlayLayout::new(
                screen,
                100.0,
                0.0,
                true,
                false,
                metrics.bubble_h,
                metrics.bubble_h,
                metrics,
            )
        };
        let classic = for_theme(&theme::CLASSIC.metrics);
        let fable = for_theme(&theme::FABLE_PROTOCOL.metrics);
        assert_ne!(classic.panel.size.width, fable.panel.size.width);
        assert_ne!(classic.panel.size.height, fable.panel.size.height);
    }
}
