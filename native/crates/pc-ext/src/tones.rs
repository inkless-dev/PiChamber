//! `tones.ts`: tone to theme token names, plus the tone parser of
//! `extension-ui.ts`.
//!
//! The React classes are Tailwind (`bg-status-info/15 text-status-info`);
//! here a tone names theme tokens and the fill alpha, and the view looks the
//! colors up in the active theme.

use serde_json::Value;

/// `ExtensionUiTone`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Tone {
    Info,
    Success,
    Warning,
    Error,
    #[default]
    Neutral,
}

/// Fill alpha of a status-tone badge (`/15`).
pub const BADGE_FILL_ALPHA: f32 = 0.15;

/// Theme tokens for a tone's badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadgeTokens {
    /// Fill token. For a status tone it is drawn at [`BADGE_FILL_ALPHA`].
    pub fill: &'static str,
    /// Whether `fill` is drawn at [`BADGE_FILL_ALPHA`] (status tones) or solid.
    pub fill_translucent: bool,
    pub text: &'static str,
}

impl Tone {
    /// Wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Neutral => "neutral",
        }
    }

    /// `parseTone` on a string: unknown names are neutral.
    pub fn from_name(name: &str) -> Self {
        match name {
            "info" => Self::Info,
            "success" => Self::Success,
            "warning" => Self::Warning,
            "error" => Self::Error,
            _ => Self::Neutral,
        }
    }

    /// `parseTone`: a missing, non-string or unknown value is neutral.
    pub fn parse(value: Option<&Value>) -> Self {
        value
            .and_then(Value::as_str)
            .map_or(Self::Neutral, Self::from_name)
    }

    /// `toneClasses`: badge fill and text.
    pub fn badge(self) -> BadgeTokens {
        match self {
            Self::Info => status("status-info"),
            Self::Success => status("status-success"),
            Self::Warning => status("status-warning"),
            Self::Error => status("status-error"),
            Self::Neutral => BadgeTokens {
                fill: "interactive-hover",
                fill_translucent: false,
                text: "muted-foreground",
            },
        }
    }

    /// `toneTextClasses`: text only (kv values, item status).
    pub fn text_token(self) -> &'static str {
        match self {
            Self::Info => "status-info",
            Self::Success => "status-success",
            Self::Warning => "status-warning",
            Self::Error => "status-error",
            Self::Neutral => "muted-foreground",
        }
    }
}

fn status(token: &'static str) -> BadgeTokens {
    BadgeTokens {
        fill: token,
        fill_translucent: true,
        text: token,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_known_tones_and_defaults_to_neutral() {
        assert_eq!(Tone::parse(Some(&json!("warning"))), Tone::Warning);
        assert_eq!(Tone::parse(Some(&json!("loud"))), Tone::Neutral);
        assert_eq!(Tone::parse(Some(&json!(3))), Tone::Neutral);
        assert_eq!(Tone::parse(None), Tone::Neutral);
        for tone in [
            Tone::Info,
            Tone::Success,
            Tone::Warning,
            Tone::Error,
            Tone::Neutral,
        ] {
            assert_eq!(Tone::from_name(tone.as_str()), tone);
        }
    }

    #[test]
    fn maps_tones_to_theme_tokens() {
        let info = Tone::Info.badge();
        assert_eq!(
            (info.fill, info.text, info.fill_translucent),
            ("status-info", "status-info", true)
        );
        let neutral = Tone::Neutral.badge();
        assert_eq!(
            (neutral.fill, neutral.text, neutral.fill_translucent),
            ("interactive-hover", "muted-foreground", false)
        );
        assert_eq!(Tone::Error.text_token(), "status-error");
        assert_eq!(Tone::Neutral.text_token(), "muted-foreground");
    }
}
