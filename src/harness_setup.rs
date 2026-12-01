//! User-driven Harness setup, advanced only by a confirmed status response.

use crate::client::Status;
use crate::discover::Reachable;
use crate::display;

/// Most characters of a model name shown in the panel's backend label.
const LABEL_MODEL_CHARS: usize = 24;
const CLOUD_PREFIX: &str = "Harness · cloud · ";
/// Most characters of a model or provider name shown in its tooltip.
const TOOLTIP_NAME_CHARS: usize = 64;

/// What the chat panel says about the confirmed Harness: a short label and a
/// longer tooltip. Names come from the Harness status response, so they are
/// sanitized and clipped like any other backend text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendDetail {
    pub label: String,
    pub tooltip: String,
}

/// Describes the selected Harness model. The cloud marker comes before the
/// model name, so a narrow label loses the name's tail, never the marker.
/// `None` before login, when Harness reports no model.
pub fn describe(status: &Status) -> Option<BackendDetail> {
    let model = display::one_line(&status.model, TOOLTIP_NAME_CHARS);
    if model.is_empty() {
        return None;
    }
    let short = display::one_line(&status.model, LABEL_MODEL_CHARS);
    let provider = display::one_line(&status.provider, TOOLTIP_NAME_CHARS);
    let by = if provider.is_empty() {
        String::new()
    } else {
        format!(" ({provider})")
    };
    Some(if status.model_status.cloud {
        BackendDetail {
            label: format!("{CLOUD_PREFIX}{short}"),
            tooltip: format!(
                "Harness is set to the cloud model {model}{by}. Messages you send leave this Mac."
            ),
        }
    } else {
        BackendDetail {
            label: format!("Harness · {short}"),
            tooltip: format!(
                "Harness is set to the local model {model}{by}. Its web tools, when enabled in Harness, can still go online."
            ),
        }
    })
}

/// The backend label and tooltip for the chat panel. While a reply is pending
/// the model name gives way to the activity, but the cloud marker stays.
/// `remembered` counts the earlier Direct Ollama exchanges the next message
/// carries (see `memory`), so the label says when a follow-up has context.
pub fn panel_label(
    harness: bool,
    detail: Option<&BackendDetail>,
    in_flight: bool,
    remembered: usize,
) -> (String, String) {
    let (label, tooltip) =
        match (harness, detail) {
            (false, _) if remembered > 0 => (
                format!("Direct Ollama · {remembered} earlier"),
                format!(
                "Direct Ollama on this Mac. Your next message also sends the last {remembered} \
                 {} of this chat, kept only in memory; New Chat (⌘N) forgets {}. \
                 A web lookup you ask for goes out through Ollama.",
                if remembered == 1 { "exchange" } else { "exchanges" },
                if remembered == 1 { "it" } else { "them" },
            ),
            ),
            (false, _) => (
                "Direct Ollama".to_string(),
                "Direct Ollama on this Mac. A web lookup you ask for goes out through Ollama."
                    .to_string(),
            ),
            (true, None) => (
                "Harness".to_string(),
                "Harness has not confirmed a model yet.".to_string(),
            ),
            (true, Some(detail)) => (detail.label.clone(), detail.tooltip.clone()),
        };
    if !in_flight {
        return (label, tooltip);
    }
    let cloud = detail.is_some_and(|d| d.label.starts_with(CLOUD_PREFIX));
    let busy = match (harness, cloud) {
        (false, _) => "Direct Ollama · Thinking…",
        (true, true) => "Harness · cloud · Thinking…",
        (true, false) => "Harness · Thinking…",
    };
    (busy.to_string(), tooltip)
}

/// Shown while a streamed turn waits on Harness's link confirmation. Avatar
/// has no route to answer it (`/api/chat/fetch-confirm` is not allowlisted),
/// so say what will happen and how to get the read: name the link yourself.
pub fn confirm_fetch_notice(origin: &str, wait_sec: u64) -> String {
    let origin = display::one_line(origin, 80);
    let site = if origin.is_empty() {
        "a link".to_string()
    } else {
        format!("a link on {origin}")
    };
    format!(
        "Harness wants to read {site} that the model wrote itself. Avatar cannot approve reads, so Harness will decline it within {wait_sec} seconds. To have it read, put the full link in your message."
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Off,
    Waiting,
    Login(Reachable),
    Reset(Reachable),
    Configure(Reachable),
    /// A cloud model is selected and its provider key is missing or cloud
    /// chat is off: Harness would refuse the turn.
    CloudSetup(Reachable),
    /// A cloud model is selected and this account has not approved sending
    /// chats to its provider.
    CloudConsent(Reachable),
    Ready(Reachable),
}

impl Phase {
    pub fn guidance(self) -> &'static str {
        match self {
            Self::Off => "direct ollama — qwen3.8:27b-mlx on :11434",
            Self::Waiting => "waiting for Harness on loopback…",
            Self::Login(_) => "Harness ready — use Harness Login… in the menu",
            Self::Reset(_) => "bootstrap password must be changed — use Harness Password Reset…",
            Self::Configure(_) => "configure a usable model, provider, and key in Harness",
            // `Guide::guidance` says more for these two: it names the provider.
            Self::CloudSetup(_) => "Harness cannot use its cloud model yet",
            Self::CloudConsent(_) => "cloud chat is not approved in Harness yet",
            Self::Ready(_) => "Harness ready — type below, Return to send",
        }
    }
}

#[derive(Debug)]
pub struct Guide {
    generation: u64,
    phase: Phase,
    /// The cloud provider Harness named while a cloud phase holds, sanitized
    /// and clipped, so the guidance can spell out the step that clears it.
    provider: String,
}

impl Default for Guide {
    fn default() -> Self {
        Self {
            generation: 0,
            phase: Phase::Off,
            provider: String::new(),
        }
    }
}

/// Most characters of a provider name quoted in guidance.
const GUIDANCE_PROVIDER_CHARS: usize = 32;

/// The provider name, if it is safe to quote inside a command the user is
/// told to run: a short plain token. Anything else (spaces, controls, an
/// over-long name) yields nothing, and the guidance stays generic rather
/// than quoting a command that would be wrong.
fn command_token(provider: &str) -> String {
    let provider = provider.trim();
    let plain = !provider.is_empty()
        && provider.chars().count() <= GUIDANCE_PROVIDER_CHARS
        && provider
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if plain {
        provider.to_string()
    } else {
        String::new()
    }
}

impl Guide {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// What the bubble says for the current phase. The cloud phases name the
    /// provider and the way out: Harness itself refuses these chats, and only
    /// Harness can approve a provider or hold its key, so the fix is always
    /// made there (`Open Harness` in the menu brings it forward).
    pub fn guidance(&self) -> String {
        let provider = if self.provider.is_empty() {
            "the cloud provider"
        } else {
            &self.provider
        };
        match self.phase {
            Phase::CloudSetup(_) => format!(
                "Harness cannot use its cloud model ({provider}): the key is missing or cloud chat is off. Choose Open Harness in the menu to fix that, or pick a local model there."
            ),
            Phase::CloudConsent(_) if self.provider.is_empty() => {
                "Cloud chat is not approved yet. Choose Open Harness in the menu and approve the cloud model there, or pick a local model.".into()
            }
            Phase::CloudConsent(_) => format!(
                "Cloud chat with {provider} is not approved yet. Choose Open Harness in the menu, then confirm \"/model use {provider}\" there, or pick a local model."
            ),
            other => other.guidance().into(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn select(&mut self, harness: bool) {
        self.generation = self.generation.wrapping_add(1);
        self.phase = if harness { Phase::Waiting } else { Phase::Off };
        self.provider.clear();
    }

    pub fn current(&self, generation: u64) -> bool {
        self.generation == generation && self.phase != Phase::Off
    }

    /// Whether the backend a turn started under is still the selected one:
    /// no selection since `generation`, and Harness on or off as it was.
    /// A streamed reply checks this before each write to the bubble.
    pub fn still_selected(&self, generation: u64, harness: bool) -> bool {
        self.generation == generation && (self.phase != Phase::Off) == harness
    }

    pub fn endpoint(&self, generation: u64) -> Option<Reachable> {
        if !self.current(generation) {
            return None;
        }
        match self.phase {
            Phase::Login(endpoint)
            | Phase::Reset(endpoint)
            | Phase::Configure(endpoint)
            | Phase::CloudSetup(endpoint)
            | Phase::CloudConsent(endpoint)
            | Phase::Ready(endpoint) => Some(endpoint),
            Phase::Off | Phase::Waiting => None,
        }
    }

    pub fn ready_endpoint(&self, generation: u64) -> Option<Reachable> {
        if !self.current(generation) {
            return None;
        }
        match self.phase {
            Phase::Ready(endpoint) => Some(endpoint),
            _ => None,
        }
    }

    pub fn reset_endpoint(&self, generation: u64) -> Option<Reachable> {
        if !self.current(generation) {
            return None;
        }
        match self.phase {
            Phase::Reset(endpoint) => Some(endpoint),
            _ => None,
        }
    }

    /// Return whether the visible guide changed. Late status from an earlier
    /// backend selection cannot advance the new selection.
    pub fn observe(&mut self, generation: u64, confirmed: Option<(Reachable, &Status)>) -> bool {
        if !self.current(generation) {
            return false;
        }
        let next = match confirmed {
            None => Phase::Waiting,
            Some((endpoint, _)) if matches!(self.phase, Phase::Reset(_)) => Phase::Reset(endpoint),
            Some((endpoint, status)) if status.auth_enabled && status.model.is_empty() => {
                Phase::Login(endpoint)
            }
            Some((endpoint, status))
                if status.model.trim().is_empty()
                    || status.provider.trim().is_empty()
                    || !status.api_key_optional =>
            {
                Phase::Configure(endpoint)
            }
            // Harness reports `api_key_optional: true` unconditionally now, so
            // a cloud selection's readiness is read from `model_status`.
            Some((endpoint, status))
                if status.model_status.disabled || status.model_status.key_missing =>
            {
                Phase::CloudSetup(endpoint)
            }
            Some((endpoint, status)) if status.model_status.consent_required => {
                Phase::CloudConsent(endpoint)
            }
            Some((endpoint, _)) => Phase::Ready(endpoint),
        };
        let provider = match (next, confirmed) {
            (Phase::CloudSetup(_) | Phase::CloudConsent(_), Some((_, status))) => {
                command_token(&status.provider)
            }
            _ => String::new(),
        };
        // A different provider under the same phase changes what the bubble
        // should say, so it counts as a change too.
        let changed = self.phase != next || self.provider != provider;
        self.phase = next;
        self.provider = provider;
        changed
    }

    pub fn login_result(&mut self, generation: u64, must_change_password: bool) -> bool {
        if !self.current(generation) {
            return false;
        }
        let Some(endpoint) = self.endpoint(generation) else {
            return false;
        };
        self.phase = if must_change_password {
            Phase::Reset(endpoint)
        } else {
            Phase::Waiting
        };
        true
    }

    pub fn password_changed(&mut self, generation: u64) -> bool {
        if self.reset_endpoint(generation).is_none() {
            return false;
        }
        self.phase = Phase::Waiting;
        true
    }

    pub fn auth_required(&mut self, generation: u64, reset: bool) -> bool {
        let Some(endpoint) = self.endpoint(generation) else {
            return false;
        };
        self.phase = if reset {
            Phase::Reset(endpoint)
        } else {
            Phase::Login(endpoint)
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ModelStatus;

    fn status(model: &str, provider: &str, key: bool, auth: bool) -> Status {
        Status {
            model: model.into(),
            provider: provider.into(),
            api_key_optional: key,
            version: "1".into(),
            auth_enabled: auth,
            model_status: ModelStatus::default(),
        }
    }

    fn cloud(disabled: bool, key_missing: bool, consent_required: bool) -> Status {
        Status {
            model_status: ModelStatus {
                cloud: true,
                disabled,
                key_missing,
                consent_required,
            },
            ..status("claude-opus-5-5", "claude", true, false)
        }
    }

    #[test]
    fn a_streamed_turn_is_live_only_under_the_selection_it_started_with() {
        // Direct Ollama is the selection with Harness off, where `current`
        // is false by design: a stream must not use it to mean "still mine".
        let mut guide = Guide::default();
        let ollama = guide.generation();
        assert!(guide.still_selected(ollama, false));
        assert!(!guide.still_selected(ollama, true));
        assert!(!guide.current(ollama));
        guide.select(true);
        let harness = guide.generation();
        assert!(!guide.still_selected(ollama, false));
        assert!(guide.still_selected(harness, true));
        assert!(!guide.still_selected(harness, false));
        // Picking the same backend again is a new selection too.
        guide.select(true);
        assert!(!guide.still_selected(harness, true));
        guide.select(false);
        assert!(guide.still_selected(guide.generation(), false));
    }

    #[test]
    fn cloud_selection_is_ready_only_with_key_and_consent() {
        let mut guide = Guide::default();
        guide.select(true);
        let epoch = guide.generation();
        let endpoint = Reachable::Https(8790);
        for (status, expected) in [
            (cloud(false, true, true), Phase::CloudSetup(endpoint)),
            (cloud(true, false, false), Phase::CloudSetup(endpoint)),
            (cloud(false, false, true), Phase::CloudConsent(endpoint)),
            (cloud(false, false, false), Phase::Ready(endpoint)),
        ] {
            guide.observe(epoch, Some((endpoint, &status)));
            println!(
                "{:?} -> {:?}: {}",
                status.model_status,
                guide.phase(),
                guide.guidance()
            );
            assert_eq!(guide.phase(), expected);
            assert_eq!(
                guide.ready_endpoint(epoch).is_some(),
                expected == Phase::Ready(endpoint)
            );
            // Login and password reset still reach the confirmed endpoint.
            assert_eq!(guide.endpoint(epoch), Some(endpoint));
        }
    }

    #[test]
    fn confirm_fetch_notice_names_the_site_and_never_offers_approval() {
        let notice = confirm_fetch_notice("https://example.com\u{1b}[2J\n", 120);
        println!("{notice}");
        assert!(notice.contains("a link on https://example.com that"));
        assert!(notice.contains("within 120 seconds"));
        assert!(!notice.contains('\u{1b}'));
        assert!(confirm_fetch_notice("", 5).contains("read a link that"));
    }

    #[test]
    fn ollama_label_says_when_a_follow_up_carries_earlier_messages() {
        let (label, tooltip) = panel_label(false, None, false, 0);
        assert_eq!(label, "Direct Ollama");
        assert!(!tooltip.contains("New Chat"));
        let (label, tooltip) = panel_label(false, None, false, 1);
        assert_eq!(label, "Direct Ollama · 1 earlier");
        assert!(tooltip.contains("the last 1 exchange of this chat"));
        assert!(tooltip.contains("New Chat (⌘N) forgets it."));
        let (label, tooltip) = panel_label(false, None, false, 3);
        println!("{label}\n{tooltip}");
        assert_eq!(label, "Direct Ollama · 3 earlier");
        assert!(tooltip.contains("last 3 exchanges") && tooltip.contains("forgets them"));
        // Harness keeps its own server-side session; the count never shows there.
        assert_eq!(panel_label(true, None, false, 3).0, "Harness");
        assert_eq!(
            panel_label(false, None, true, 3).0,
            "Direct Ollama · Thinking…"
        );
    }

    #[test]
    fn label_marks_cloud_before_the_model_and_sanitizes_names() {
        assert_eq!(describe(&status("", "", true, true)), None);
        let local = describe(&status("qwen3.8:27b", "ollama", true, false)).unwrap();
        assert_eq!(local.label, "Harness · qwen3.8:27b");
        assert!(local.tooltip.contains("local model qwen3.8:27b (ollama)"));
        let remote = describe(&cloud(false, false, false)).unwrap();
        assert_eq!(remote.label, "Harness · cloud · claude-opus-5-5");
        assert!(remote.tooltip.contains("leave this Mac"));
        let hostile = describe(&Status {
            model: format!("\u{1b}[31mevil\nname\u{202e}{}", "x".repeat(200)),
            ..cloud(false, false, false)
        })
        .unwrap();
        println!(
            "{}\n{}\n{}\n{}",
            local.label, local.tooltip, remote.label, hostile.label
        );
        assert_eq!(
            panel_label(false, None, true, 0).0,
            "Direct Ollama · Thinking…"
        );
        assert_eq!(panel_label(true, None, false, 0).0, "Harness");
        assert_eq!(
            panel_label(true, Some(&local), true, 0).0,
            "Harness · Thinking…"
        );
        assert_eq!(panel_label(true, Some(&remote), false, 0).0, remote.label);
        // The cloud marker outlives the model name while a reply is pending.
        assert_eq!(
            panel_label(true, Some(&remote), true, 0).0,
            "Harness · cloud · Thinking…"
        );
        assert!(hostile.label.starts_with("Harness · cloud · evil name"));
        assert!(hostile.label.chars().count() <= "Harness · cloud · ".chars().count() + 25);
        assert!(!hostile.tooltip.contains(['\u{1b}', '\n', '\u{202e}']));
    }

    #[test]
    fn setup_requires_confirmed_status_and_reset_repoll() {
        let mut guide = Guide::default();
        let endpoint = Reachable::Https(51234);
        guide.select(true);
        let epoch = guide.generation();
        assert_eq!(guide.phase(), Phase::Waiting);
        assert_eq!(guide.ready_endpoint(epoch), None);
        guide.observe(epoch, Some((endpoint, &status("", "", false, true))));
        assert_eq!(guide.phase(), Phase::Login(endpoint));
        assert_eq!(guide.ready_endpoint(epoch), None);
        assert!(guide.login_result(epoch, true));
        assert_eq!(guide.phase(), Phase::Reset(endpoint));
        guide.observe(epoch, Some((endpoint, &status("m", "p", true, false))));
        assert_eq!(guide.phase(), Phase::Reset(endpoint));
        assert!(guide.password_changed(epoch));
        assert_eq!(guide.phase(), Phase::Waiting);
        assert_eq!(guide.ready_endpoint(epoch), None);
        guide.observe(epoch, Some((endpoint, &status("m", "p", true, false))));
        assert_eq!(guide.ready_endpoint(epoch), Some(endpoint));
    }

    #[test]
    fn stale_results_and_incomplete_configuration_never_unlock_chat() {
        let mut guide = Guide::default();
        guide.select(true);
        let old = guide.generation();
        guide.select(false);
        guide.select(true);
        let epoch = guide.generation();
        let endpoint = Reachable::Http(8790);
        assert!(!guide.observe(old, Some((endpoint, &status("m", "p", true, false)))));
        assert!(!guide.login_result(old, false));
        assert_eq!(guide.phase(), Phase::Waiting);
        guide.observe(epoch, Some((endpoint, &status("m", "", true, false))));
        assert_eq!(guide.phase(), Phase::Configure(endpoint));
        guide.observe(epoch, Some((endpoint, &status("m", "p", false, false))));
        assert_eq!(guide.ready_endpoint(epoch), None);
        guide.observe(epoch, Some((endpoint, &status("m", "p", true, false))));
        assert_eq!(guide.ready_endpoint(epoch), Some(endpoint));
        guide.observe(epoch, None);
        assert_eq!(guide.ready_endpoint(epoch), None);
    }

    #[test]
    fn cloud_guidance_names_the_provider_and_the_way_out() {
        let mut guide = Guide::default();
        guide.select(true);
        let epoch = guide.generation();
        let endpoint = Reachable::Https(8790);
        assert!(guide.observe(epoch, Some((endpoint, &cloud(false, false, true)))));
        assert_eq!(
            guide.guidance(),
            "Cloud chat with claude is not approved yet. Choose Open Harness in the menu, then confirm \"/model use claude\" there, or pick a local model."
        );
        // Same phase, same provider: nothing new to say.
        assert!(!guide.observe(epoch, Some((endpoint, &cloud(false, false, true)))));
        // Same phase, another provider: the bubble must be rewritten.
        let grok = Status {
            provider: "grok".into(),
            ..cloud(false, false, true)
        };
        assert!(guide.observe(epoch, Some((endpoint, &grok))));
        assert!(guide.guidance().contains("\"/model use grok\""));
        assert!(guide.observe(epoch, Some((endpoint, &cloud(false, true, false)))));
        assert!(guide
            .guidance()
            .starts_with("Harness cannot use its cloud model (claude)"));
        // A provider name that is not a plain token is never quoted as a
        // command: the guidance falls back to the generic wording.
        for odd in [
            format!("\u{1b}[31mx\ny{}", "z".repeat(100)),
            "two words".to_string(),
            "z".repeat(33),
        ] {
            let hostile = Status {
                provider: odd,
                ..cloud(false, false, true)
            };
            guide.observe(epoch, Some((endpoint, &hostile)));
            assert_eq!(
                guide.guidance(),
                "Cloud chat is not approved yet. Choose Open Harness in the menu and approve the cloud model there, or pick a local model."
            );
        }
        // Leaving the cloud phase, or the backend, forgets the provider.
        guide.observe(epoch, Some((endpoint, &cloud(false, false, false))));
        assert_eq!(guide.guidance(), Phase::Ready(endpoint).guidance());
        guide.observe(epoch, Some((endpoint, &grok)));
        guide.select(true);
        assert_eq!(guide.guidance(), Phase::Waiting.guidance());
    }
}
