//! Portable preferences; AppKit owns persistence and controls.

use serde::{Deserialize, Serialize};

use crate::validate::{self, ValidateError};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum OutputStyle {
    #[default]
    Default,
    Concise,
    Detailed,
    Custom,
}

impl OutputStyle {
    pub const ALL: [Self; 4] = [Self::Default, Self::Concise, Self::Detailed, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Concise => "Concise",
            Self::Detailed => "Detailed",
            Self::Custom => "Custom",
        }
    }

    pub fn system_prompt(self, custom: &str) -> Result<String, ValidateError> {
        let instruction = match self {
            Self::Default => return Ok(crate::ollama::SYSTEM_PROMPT.into()),
            Self::Concise => "Use one to three short sentences. Put the answer first; omit background unless requested.",
            Self::Detailed => "Give a thorough explanation with concrete examples when useful. Use short paragraphs or plain-text bullets and stay within the display limit.",
            Self::Custom => validate::output_style(custom)?,
        };
        Ok(format!(
            "{}\n\n## Preferred output style\nApply these presentation preferences while keeping the capability, truthfulness, and plain-text rules above:\n{instruction}",
            crate::ollama::SYSTEM_PROMPT
        ))
    }
}

/// The system-wide shortcut that opens the chat from any app. Presets only:
/// each one is Space with at least one modifier, so it never swallows typing.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Hotkey {
    Off,
    #[default]
    ShiftCmdSpace,
    CtrlOptCmdSpace,
    OptSpace,
}

// Carbon's virtual key code and modifier masks (HIToolbox/Events.h).
const KVK_SPACE: u32 = 0x31;
const CMD_KEY: u32 = 1 << 8;
const SHIFT_KEY: u32 = 1 << 9;
const OPTION_KEY: u32 = 1 << 11;
const CONTROL_KEY: u32 = 1 << 12;

impl Hotkey {
    pub const ALL: [Self; 4] = [
        Self::Off,
        Self::ShiftCmdSpace,
        Self::CtrlOptCmdSpace,
        Self::OptSpace,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::ShiftCmdSpace => "⇧⌘Space",
            Self::CtrlOptCmdSpace => "⌃⌥⌘Space",
            Self::OptSpace => "⌥Space",
        }
    }

    /// The (virtual key code, modifier mask) pair `RegisterEventHotKey`
    /// takes, or `None` when the shortcut is off.
    pub fn carbon(self) -> Option<(u32, u32)> {
        let modifiers = match self {
            Self::Off => return None,
            Self::ShiftCmdSpace => SHIFT_KEY | CMD_KEY,
            Self::CtrlOptCmdSpace => CONTROL_KEY | OPTION_KEY | CMD_KEY,
            Self::OptSpace => OPTION_KEY,
        };
        Some((KVK_SPACE, modifiers))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub output_style: OutputStyle,
    pub custom_style: String,
    pub reduce_motion: bool,
    pub all_spaces: bool,
    pub keep_above: bool,
    pub hotkey: Hotkey,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            output_style: OutputStyle::Default,
            custom_style: String::new(),
            reduce_motion: false,
            all_spaces: true,
            keep_above: true,
            hotkey: Hotkey::default(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), ValidateError> {
        if self.output_style == OutputStyle::Custom || !self.custom_style.is_empty() {
            validate::output_style(&self.custom_style)?;
        }
        Ok(())
    }

    pub fn from_json(raw: &str) -> Self {
        serde_json::from_str::<Self>(raw)
            .ok()
            .filter(|settings| settings.validate().is_ok())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_and_reject_invalid_saved_input() {
        let settings = Settings {
            output_style: OutputStyle::Custom,
            custom_style: "Use three plain-text bullets.".into(),
            reduce_motion: true,
            all_spaces: false,
            keep_above: false,
            hotkey: Hotkey::OptSpace,
        };
        assert_eq!(
            Settings::from_json(&serde_json::to_string(&settings).unwrap()),
            settings
        );
        for invalid in [
            "not json",
            r#"{"output_style":"Unknown"}"#,
            r#"{"output_style":"Custom"}"#,
            r#"{"hotkey":"CmdSpace"}"#,
        ] {
            assert_eq!(Settings::from_json(invalid), Settings::default());
        }
        assert!(Settings::from_json(r#"{"reduce_motion":true}"#).reduce_motion);
    }

    #[test]
    fn hotkey_presets_are_space_with_carbon_modifiers() {
        // kVK_Space is 0x31; cmdKey 256, shiftKey 512, optionKey 2048 and
        // controlKey 4096 (HIToolbox/Events.h).
        let table = [
            (Hotkey::Off, "Off", None),
            (Hotkey::ShiftCmdSpace, "⇧⌘Space", Some((49, 512 + 256))),
            (
                Hotkey::CtrlOptCmdSpace,
                "⌃⌥⌘Space",
                Some((49, 4096 + 2048 + 256)),
            ),
            (Hotkey::OptSpace, "⌥Space", Some((49, 2048))),
        ];
        assert_eq!(table.map(|(hotkey, ..)| hotkey), Hotkey::ALL);
        for (hotkey, label, carbon) in table {
            assert_eq!((hotkey.label(), hotkey.carbon()), (label, carbon));
        }
        // Preferences saved before the shortcut existed keep their choices
        // and get ⇧⌘Space.
        let saved = Settings::from_json(r#"{"reduce_motion":true,"keep_above":false}"#);
        assert_eq!(
            (saved.hotkey, saved.reduce_motion, saved.keep_above),
            (Hotkey::ShiftCmdSpace, true, false)
        );
    }

    #[test]
    fn styles_preserve_the_base_prompt_and_default_behavior() {
        assert_eq!(
            OutputStyle::Default.system_prompt("").unwrap(),
            crate::ollama::SYSTEM_PROMPT
        );
        for style in OutputStyle::ALL.into_iter().skip(1) {
            let prompt = style
                .system_prompt("Use three plain-text bullets.")
                .unwrap();
            assert!(prompt.starts_with(crate::ollama::SYSTEM_PROMPT));
            assert!(prompt.contains("Preferred output style"));
        }
        assert!(OutputStyle::Custom.system_prompt("").is_err());
    }
}
