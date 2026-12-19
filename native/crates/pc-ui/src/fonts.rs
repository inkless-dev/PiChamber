//! Resolve PiChamber's CSS font stacks the way Chromium does on each platform.
//!
//! The React UI uses system stacks (`design-system.css`):
//! - sans: `"SF Pro Text", -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif`
//! - mono: `ui-monospace, "SFMono-Regular", "Menlo", "Cascadia Mono", "Segoe UI Mono", monospace`
//!
//! GPUI's `.SystemUIFont` is not the same font as Chromium's `system-ui` (on Linux GPUI picks
//! IBM Plex Sans), so we walk the stack ourselves: the first installed named family wins, and
//! generic keywords resolve through fontconfig on Linux and to Chromium's defaults on Windows.

pub const SANS_STACK: &[&str] = &[
    "SF Pro Text",
    "-apple-system",
    "BlinkMacSystemFont",
    "Segoe UI",
    "system-ui",
    "sans-serif",
];

pub const MONO_STACK: &[&str] = &[
    "ui-monospace",
    "SFMono-Regular",
    "Menlo",
    "Cascadia Mono",
    "Segoe UI Mono",
    "monospace",
];

/// Generic or vendor keywords Chromium does not treat as installed family names.
fn is_keyword(name: &str) -> bool {
    matches!(
        name,
        "-apple-system"
            | "BlinkMacSystemFont"
            | "system-ui"
            | "sans-serif"
            | "serif"
            | "monospace"
            | "ui-monospace"
            | "ui-sans-serif"
    )
}

/// Resolve a CSS stack to one concrete family name.
///
/// `installed` lists the families the text system knows; `generic` maps a generic keyword
/// (`system-ui`, `sans-serif`, `monospace`) to a family, as the platform would.
pub fn resolve(
    stack: &[&str],
    installed: &[String],
    generic: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    for &name in stack {
        if is_keyword(name) {
            // Chromium only honours these generics; vendor keywords are no-ops off Apple platforms.
            if matches!(name, "system-ui" | "sans-serif" | "monospace") {
                if let Some(family) = generic(name) {
                    return Some(family);
                }
            }
            continue;
        }
        if installed.iter().any(|f| f.eq_ignore_ascii_case(name)) {
            return Some(name.to_string());
        }
    }
    None
}

/// The platform's mapping for a generic keyword.
pub fn platform_generic(keyword: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        return match keyword {
            "system-ui" | "sans-serif" => Some("Segoe UI".into()),
            "monospace" => Some("Consolas".into()),
            _ => None,
        };
    }
    #[cfg(target_os = "macos")]
    {
        return match keyword {
            "system-ui" | "sans-serif" => Some(".SystemUIFont".into()),
            "monospace" => Some("Menlo".into()),
            _ => None,
        };
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        fontconfig_match(keyword)
    }
}

/// `fc-match -f '%{family[0]}' <pattern>`; fontconfig is what Chromium consults on Linux.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn fontconfig_match(pattern: &str) -> Option<String> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{family[0]}", pattern])
        .output()
        .ok()?;
    let family = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!family.is_empty()).then_some(family)
}

/// Resolved UI fonts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fonts {
    pub sans: String,
    pub mono: String,
}

impl Fonts {
    /// Resolve both stacks against the installed families. Call once at startup, off the hot path.
    pub fn resolve(installed: &[String]) -> Self {
        Self {
            sans: resolve(SANS_STACK, installed, platform_generic)
                .unwrap_or_else(|| ".SystemUIFont".into()),
            mono: resolve(MONO_STACK, installed, platform_generic)
                .unwrap_or_else(|| "monospace".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn windows_like_resolution() {
        let generic = |k: &str| (k == "system-ui").then(|| "Segoe UI".to_string());
        let fonts = installed(&["Segoe UI", "Cascadia Mono", "Consolas"]);
        assert_eq!(
            resolve(SANS_STACK, &fonts, generic).as_deref(),
            Some("Segoe UI")
        );
        assert_eq!(
            resolve(MONO_STACK, &fonts, generic).as_deref(),
            Some("Cascadia Mono")
        );
    }

    #[test]
    fn linux_falls_back_to_fontconfig() {
        let generic = |k: &str| match k {
            "system-ui" => Some("DejaVu Sans".to_string()),
            "monospace" => Some("DejaVu Sans Mono".to_string()),
            _ => None,
        };
        let fonts = installed(&["DejaVu Sans", "DejaVu Sans Mono"]);
        assert_eq!(
            resolve(SANS_STACK, &fonts, generic).as_deref(),
            Some("DejaVu Sans")
        );
        assert_eq!(
            resolve(MONO_STACK, &fonts, generic).as_deref(),
            Some("DejaVu Sans Mono")
        );
    }

    #[test]
    fn vendor_keywords_never_match() {
        let fonts = installed(&["BlinkMacSystemFont"]);
        assert_eq!(resolve(&["BlinkMacSystemFont"], &fonts, |_| None), None);
    }
}
