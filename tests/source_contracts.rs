//! Source and serialized-request contracts for the current client boundaries.

#[test]
fn client_never_mentions_agent_routes() {
    let src = include_str!("../src/client.rs");
    assert!(
        !src.contains("/api/agent"),
        "client.rs must not mention /api/agent"
    );
    assert!(
        !src.contains("loop_turn"),
        "client.rs must not send loop_turn"
    );
}

#[test]
fn client_never_sets_forwarding_headers() {
    let src = include_str!("../src/client.rs");
    for h in [
        "X-Forwarded-For",
        "X-Forwarded-Host",
        "X-Forwarded-Proto",
        "X-Real-Ip",
        "Forwarded",
    ] {
        assert!(!src.contains(h), "must not set {h}");
    }
}

#[test]
fn home_never_reads_dotenv() {
    let src = include_str!("../src/home.rs");
    let prod = src.split("#[cfg(test)]").next().expect("prod");
    assert!(
        !prod.contains(".env"),
        "home.rs production must not mention .env"
    );
    assert!(!prod.contains("CGAGENTHARNESS_API_KEY"));
}

#[test]
fn forbidden_paths_are_documented() {
    for p in cg_agent::paths::FORBIDDEN {
        assert!(p.starts_with("/api/"));
        assert!(!cg_agent::paths::is_allowed_get(p));
        assert!(!cg_agent::paths::is_allowed_post(p));
    }
}

#[test]
fn harness_allowlist_is_limited_to_read_chat_and_self_auth() {
    assert_eq!(
        cg_agent::paths::ALLOWED_GET,
        ["/", "/api/status", "/api/sessions"]
    );
    assert_eq!(
        cg_agent::paths::ALLOWED_POST,
        [
            "/api/sessions",
            "/api/chat",
            "/api/auth/login",
            "/api/auth/password",
        ]
    );
}

#[test]
fn chat_serializer_cannot_grow_a_loop_field() {
    let v = cg_agent::client::chat_post_json("hi", "sid");
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["message", "session_id"]);
}

#[test]
fn discover_does_not_scan_or_touch_focus_socket() {
    let src = include_str!("../src/discover.rs");
    let prod = src.split("#[cfg(test)]").next().expect("prod");
    assert!(prod.contains("lsof"));
    assert!(!prod.contains("cgah-desktop"));
    assert!(!prod.contains("/_desktop/ready"));
    assert!(!prod.contains("0.0.0.0"));
}

#[test]
fn launch_uses_bundle_identifier_never_a_hardcoded_path() {
    let src = include_str!("../src/launch.rs");
    assert!(
        !src.contains("/Applications"),
        "launch.rs must resolve the harness app by bundle identifier, not a hardcoded path"
    );
    assert!(
        !src.contains("Command::new"),
        "launch.rs must not spawn a process"
    );
    assert_eq!(
        cg_agent::launch::HARNESS_BUNDLE_ID,
        "com.cgfixit.agent-harness"
    );
}

#[test]
fn ollama_relay_is_loopback_openai_compat_only() {
    let src = include_str!("../src/ollama.rs");
    let prod = src.split("#[cfg(test)]").next().expect("prod");
    assert!(prod.contains("/v1/chat/completions"));
    assert!(!prod.contains("/api/generate"));
    let v = cg_agent::ollama::chat_body_json("hi");
    assert_eq!(v["model"], "qwen3.8:27b-mlx");
    assert!(v.get("loop").is_none());
    // The reply is streamed on that same route, with a token budget that
    // keeps a full reply under the response cap.
    assert_eq!(v["stream"], true);
    assert_eq!(v["max_tokens"], 4096);
}

#[test]
fn streamed_replies_are_read_only_through_the_capped_reader() {
    for (name, src) in [
        ("client.rs", include_str!("../src/client.rs")),
        ("ollama.rs", include_str!("../src/ollama.rs")),
    ] {
        let prod = src.split("#[cfg(test)]").next().expect("prod");
        // One reader per backend, bound to the response cap and the turn's
        // deadline.
        assert_eq!(
            prod.matches("EventStream::new(reader, MAX_BODY, deadline)")
                .count(),
            1,
            "{name}"
        );
        assert_eq!(prod.matches("EventStream::new(").count(), 1, "{name}");
        // Nothing else in a streaming backend reads a body line by line or
        // whole: every other read goes through `http::read_bounded`.
        for unbounded in [
            "BufReader",
            ".lines()",
            "read_line(",
            "read_until(",
            "read_to_string(",
            "read_to_end(",
            ".text()",
            ".bytes()",
            ".chunk()",
            "copy_to(",
        ] {
            assert!(!prod.contains(unbounded), "{name} reads with {unbounded}");
        }
    }
    // The cap itself is the one every other response has.
    let http = include_str!("../src/http.rs");
    assert!(http.contains("pub(crate) const MAX_BODY: u64 = 1_048_576;"));
}

#[test]
fn ollama_web_lookups_stay_on_the_loopback_daemon() {
    let src = include_str!("../src/ollama.rs");
    let prod = src.split("#[cfg(test)]").next().expect("prod");
    // Web access exists only as the local daemon's experimental routes, which
    // the daemon signs with its own `ollama signin` identity.
    assert!(prod.contains("\"/api/experimental/web_search\""));
    assert!(prod.contains("\"/api/experimental/web_fetch\""));
    // The app never talks to Ollama's cloud directly, carries no key, and
    // never offers the model tools.
    for banned in [
        "ollama.com",
        "OLLAMA_API_KEY",
        "Authorization",
        "Bearer",
        "\"tools\"",
        "tool_choice",
    ] {
        assert!(!prod.contains(banned), "ollama.rs mentions {banned}");
    }
    // A fresh chat is still exactly the Soul prompt plus the user's message;
    // a follow-up adds only remembered user/assistant text, never tools.
    let v = cg_agent::ollama::chat_body_json("hi");
    assert_eq!(v["messages"].as_array().map(Vec::len), Some(2));
    let earlier = [cg_agent::memory::Exchange {
        user: "what is rust?".into(),
        assistant: "A language.".into(),
    }];
    let v = cg_agent::ollama::chat_body_json_after(&earlier, "who made it?");
    let roles: Vec<_> = v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
    assert!(v.get("tools").is_none());
    // Presentation preferences never replace the capability/lookup rules.
    for style in cg_agent::settings::OutputStyle::ALL {
        assert!(style
            .system_prompt("Prefer short sentences.")
            .unwrap()
            .starts_with(cg_agent::ollama::SYSTEM_PROMPT));
    }
    // Lookups happen only on an explicit request.
    use cg_agent::web_intent::{parse, Intent};
    assert_eq!(parse("what happened in the news today?"), Intent::Chat);
    assert_eq!(parse("tell me about ollama.com"), Intent::Chat);
}

#[test]
fn pasteboard_is_write_only_host_only_and_sanitized() {
    let src = include_str!("../src/app.rs");
    let prod = src.split("#[cfg(test)]").next().expect("prod");
    // One write path: the explicit Copy Reply command.
    assert_eq!(prod.matches("NSPasteboard::generalPasteboard()").count(), 1);
    assert!(prod.contains("NSPasteboardContentsOptions::CurrentHostOnly"));
    assert!(!prod.contains("clearContents"), "use the host-only reset");
    // Avatar never reads what other apps copied.
    for read in [
        "stringForType",
        "dataForType",
        "propertyListForType",
        "readObjectsForClasses",
        "pasteboardItems",
        "availableTypeFromArray",
    ] {
        assert!(!prod.contains(read), "app.rs reads the pasteboard: {read}");
    }
    // What is copied goes through the display sanitizer first.
    assert!(prod.contains("display::copyable_reply("));
    assert_eq!(
        cg_agent::display::copyable_reply("a\u{1b}[2Jb\u{202e}", "a\u{1b}[2Jb\u{202e}", false)
            .as_deref(),
        Some("ab")
    );
}

#[test]
fn unanswered_message_stays_in_memory_and_returns_only_to_the_field() {
    let draft = include_str!("../src/draft.rs");
    let draft = draft.split("#[cfg(test)]").next().expect("prod");
    // The slot is a plain in-memory handoff: no disk, network, environment,
    // preferences, or logging.
    for io in [
        "std::fs",
        "std::io",
        "std::env",
        "std::net",
        "reqwest",
        "NSUserDefaults",
        "println!",
        "eprintln!",
        "dbg!",
        "log::",
        "tracing",
    ] {
        assert!(!draft.contains(io), "draft.rs reaches past memory: {io}");
    }
    let app = include_str!("../src/app.rs");
    let prod = app.split("#[cfg(test)]").next().expect("prod");
    // One way out: the main-thread tick puts it back in the chat field, never
    // resending it by itself.
    assert_eq!(prod.matches(".restore(|| input.stringValue()").count(), 1);
    assert!(prod.contains("input.setStringValue(&NSString::from_str(&message))"));
    // Saved preferences never carry it.
    let persist = prod
        .split("fn persist_settings")
        .nth(1)
        .and_then(|rest| rest.split("\n    fn ").next())
        .expect("persist_settings");
    assert!(!persist.contains("unanswered"));
    // A draft typed while waiting always wins.
    let slot = cg_agent::draft::Unanswered::default();
    slot.hold("old".into());
    assert_eq!(slot.restore(|| "new draft".into()), None);
}

#[test]
fn sent_messages_recall_stays_in_memory_and_only_fills_the_field() {
    let recall = include_str!("../src/recall.rs");
    let recall = recall.split("#[cfg(test)]").next().expect("prod");
    // The history is plain memory: no disk, network, environment,
    // preferences, or logging.
    for io in [
        "std::fs",
        "std::io",
        "std::env",
        "std::net",
        "reqwest",
        "NSUserDefaults",
        "println!",
        "eprintln!",
        "dbg!",
        "log::",
        "tracing",
    ] {
        assert!(!recall.contains(io), "recall.rs reaches past memory: {io}");
    }
    let app = include_str!("../src/app.rs");
    let prod = app.split("#[cfg(test)]").next().expect("prod");
    // A message is recorded once, only after it is queued to send.
    assert_eq!(prod.matches(".sent(").count(), 1);
    let send_chat = prod
        .split("fn send_chat(&self)")
        .nth(1)
        .and_then(|rest| rest.split("\n    fn ").next())
        .expect("send_chat");
    let queued = send_chat
        .find("*pending = Some(PendingChat")
        .expect("queued");
    let recorded = send_chat
        .find("self.ivars().recall.borrow_mut().sent(trimmed);")
        .expect("recorded");
    assert!(queued < recorded);
    // Up and Down only write the chat field's editor; Return still sends
    // through validate::message.
    assert!(prod.contains("f.setDelegate(Some(ProtocolObject::from_ref(self)));"));
    assert!(send_chat.contains("validate::message(&value)"));
    // Saved preferences never carry it.
    let persist = prod
        .split("fn persist_settings")
        .nth(1)
        .and_then(|rest| rest.split("\n    fn ").next())
        .expect("persist_settings");
    assert!(!persist.contains("recall"));
    // An edited message is never replaced, and Down past the newest brings
    // the draft back.
    let mut history = cg_agent::recall::Recall::default();
    history.sent("first");
    history.sent("second");
    assert_eq!(history.older("draft").as_deref(), Some("second"));
    assert_eq!(history.newer("second, edited"), None);
    assert_eq!(history.newer("second").as_deref(), Some("draft"));
}

#[test]
fn stop_only_drops_the_stream_and_reaches_only_its_turn() {
    let app = include_str!("../src/app.rs");
    let prod = app.split("#[cfg(test)]").next().expect("prod");
    // Stop ends a turn by refusing the next piece of the reply, which drops
    // the connection; it never calls Harness's cancel route.
    assert!(cg_agent::paths::FORBIDDEN.contains(&"/api/chat/cancel"));
    for src in [prod, include_str!("../src/client.rs")] {
        assert!(!src.contains("chat/cancel"));
    }
    // Both backends' stream callbacks check this turn's stop request.
    assert_eq!(
        prod.matches("if shared.turns.stop_requested(turn) {\n")
            .count(),
        2
    );
    // The turn is numbered under the queue lock that Stop also takes.
    assert!(prod.contains("shared.in_flight.store(true, Ordering::SeqCst);\n                            shared.turns.begin()"));
    // Return in the field only ever sends; the button alone switches to Stop.
    assert!(prod.contains("f.setAction(Some(sel!(sendChat:)));"));
    let turns = cg_agent::turn::Turns::default();
    let first = turns.begin();
    turns.request_stop();
    assert!(!turns.stop_requested(turns.begin()));
    assert!(turns.stop_requested(first));
}

#[test]
fn follow_up_memory_stays_in_process_and_only_reaches_direct_ollama() {
    let memory = include_str!("../src/memory.rs");
    let memory = memory.split("#[cfg(test)]").next().expect("prod");
    // Remembered exchanges are a plain in-memory list: no disk, network,
    // environment, preferences, or logging.
    for io in [
        "std::fs",
        "std::io",
        "std::env",
        "std::net",
        "reqwest",
        "NSUserDefaults",
        "println!",
        "eprintln!",
        "dbg!",
        "log::",
        "tracing",
    ] {
        assert!(!memory.contains(io), "memory.rs reaches past memory: {io}");
    }
    let app = include_str!("../src/app.rs");
    let prod = app.split("#[cfg(test)]").next().expect("prod");
    // Read once, for the Direct Ollama turn; written once, after a finished
    // reply, with the epoch it was read under, so New Chat during a reply wins.
    assert_eq!(
        prod.matches("shared.memory.lock().unwrap().recall()")
            .count(),
        1
    );
    assert_eq!(
        prod.matches(".remember(epoch, &message, &partial)").count(),
        1
    );
    // The Harness client never sees it: Harness keeps its own session.
    let client = include_str!("../src/client.rs");
    assert!(!client.contains("crate::memory") && !client.contains("Exchange"));
    // Switching backends forgets it, and saved preferences never carry it.
    let switch = prod
        .split("fn set_backend")
        .nth(1)
        .and_then(|rest| rest.split("\n    fn ").next())
        .expect("set_backend");
    assert!(switch.contains("shared.memory.lock().unwrap().forget();"));
    let persist = prod
        .split("fn persist_settings")
        .nth(1)
        .and_then(|rest| rest.split("\n    fn ").next())
        .expect("persist_settings");
    assert!(!persist.contains("memory"));
    // Bounded, whatever the conversation.
    let mut m = cg_agent::memory::Memory::default();
    for _ in 0..50 {
        let (epoch, _) = m.recall();
        m.remember(epoch, &"q".repeat(40_000), &"a".repeat(40_000));
    }
    let total: usize = m
        .recall()
        .1
        .iter()
        .map(|e| e.user.chars().count() + e.assistant.chars().count())
        .sum();
    assert!(m.len() <= cg_agent::memory::MAX_EXCHANGES);
    assert!(total <= cg_agent::memory::MAX_CHARS);
}

#[test]
fn global_hotkey_is_one_carbon_registration_without_accessibility() {
    let app = include_str!("../src/app.rs");
    let prod = app.split("#[cfg(test)]").next().expect("prod");
    // One handler and one hot key, each declared once and called once.
    for call in ["RegisterEventHotKey(", "InstallEventHandler("] {
        let declared = prod.matches(&format!("fn {call}")).count();
        let called = prod.matches(call).count() - declared;
        assert_eq!((declared, called), (1, 1), "{call}");
    }
    // Carbon delivers only that combination. Nothing watches other
    // keystrokes or asks for Accessibility.
    for monitor in [
        "CGEventTap",
        "addGlobalMonitorForEvents",
        "addLocalMonitorForEvents",
        "AXIsProcessTrusted",
        "NSAccessibilityUsageDescription",
    ] {
        assert!(!prod.contains(monitor), "app.rs monitors input: {monitor}");
    }
    let plist = include_str!("../resources/Info.plist");
    for permission in ["NSAppleEventsUsageDescription", "Accessibility"] {
        assert!(!plist.contains(permission), "Info.plist asks: {permission}");
    }
    // Every preset is Space plus a modifier, so it never swallows typing;
    // Off registers nothing.
    use cg_agent::settings::Hotkey;
    assert_eq!(Hotkey::Off.carbon(), None);
    for hotkey in Hotkey::ALL.into_iter().filter(|h| *h != Hotkey::Off) {
        let (key_code, modifiers) = hotkey.carbon().expect("registered");
        assert_eq!(key_code, 0x31, "{hotkey:?} is not Space");
        assert_ne!(modifiers, 0, "{hotkey:?} has no modifier");
    }
}

#[test]
fn focus_handback_only_reactivates_the_recorded_running_app() {
    let app = include_str!("../src/app.rs");
    let prod = app.split("#[cfg(test)]").next().expect("prod");
    let body = |name: &str| {
        prod.split(&format!("fn {name}(&self)"))
            .nth(1)
            .and_then(|rest| rest.split("\n    fn ").next())
            .unwrap_or_else(|| panic!("{name}"))
    };
    // The app to return to is read once, as the chat opens, and activated
    // once, as it closes.
    assert_eq!(prod.matches("frontmostApplication()").count(), 1);
    assert!(body("open_talk").contains("frontmostApplication()"));
    assert_eq!(prod.matches("activateWithOptions(").count(), 1);
    let close = body("close_talk");
    assert!(close.contains("activateWithOptions("));
    // Only while Avatar is still in front, Settings is closed, and the app
    // is still running.
    for guard in ["isActive()", "isVisible()", "isTerminated()"] {
        assert!(close.contains(guard), "close_talk does not check {guard}");
    }
    // Leaving Avatar forgets the recorded app.
    let resign = prod
        .split("applicationDidResignActive:")
        .nth(1)
        .and_then(|rest| rest.split("#[unsafe(method(").next())
        .expect("applicationDidResignActive:");
    assert!(resign.contains("previous_app.borrow_mut() = None"));
    // Handing focus back never launches anything: Launch Services is
    // reached only from launch.rs, by bundle identifier.
    for launch in [
        "openApplicationAtURL",
        "launchApplication",
        "URLForApplicationWithBundleIdentifier",
        "Command::new",
    ] {
        assert!(!prod.contains(launch), "app.rs launches: {launch}");
    }
    let launch = include_str!("../src/launch.rs");
    assert_eq!(launch.matches("openApplicationAtURL").count(), 1);
    assert!(!launch.contains("launchApplication"));
}
