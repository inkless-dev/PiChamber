//! The wallpaper choice from the UI settings (`settingsStoreSync.ts`): which pattern, whether
//! it drifts, whether the server's picture shows under it, whether open sessions show it, and
//! the picture's version. Native has no Wallpaper settings page yet, so it only reads.

use pc_protocol::server::UiSettings;

/// `useUIStore`'s `draftWallpaper*` fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperPrefs {
    /// `draftWallpaper`: `none`, `dither`, `ascii`, `halftone`, `strands` or `grain`.
    pub wallpaper: String,
    /// `draftWallpaperMotion`.
    pub motion: bool,
    /// `draftWallpaperPicture`.
    pub picture: bool,
    /// `draftWallpaperInSessions`.
    pub in_sessions: bool,
    /// `draftWallpaperImageVersion`.
    pub image_version: Option<String>,
}

impl Default for WallpaperPrefs {
    fn default() -> Self {
        Self {
            wallpaper: "none".into(),
            motion: true,
            picture: false,
            in_sessions: false,
            image_version: None,
        }
    }
}

const WALLPAPERS: [&str; 6] = ["none", "dither", "ascii", "halftone", "strands", "grain"];

/// `isWallpaperImageVersion`: the server names each picture by a 16-hex-digit hash.
pub fn is_image_version(value: &str) -> bool {
    value.len() == 16
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl WallpaperPrefs {
    /// `applySyncedSettings`: each valid field replaces the previous value.
    pub fn synced(&self, settings: &UiSettings) -> Self {
        let mut next = self.clone();
        if let Some(w) = settings
            .get_str("draftWallpaper")
            .filter(|w| WALLPAPERS.contains(w))
        {
            next.wallpaper = w.to_owned();
        }
        if let Some(v) = settings.get_bool("draftWallpaperMotion") {
            next.motion = v;
        }
        if let Some(v) = settings.get_bool("draftWallpaperPicture") {
            next.picture = v;
        }
        if let Some(v) = settings.get_bool("draftWallpaperInSessions") {
            next.in_sessions = v;
        }
        match settings.0.get("draftWallpaperImageVersion") {
            Some(serde_json::Value::Null) => next.image_version = None,
            Some(serde_json::Value::String(v)) if is_image_version(v) => {
                next.image_version = Some(v.clone());
            }
            _ => {}
        }
        next
    }

    /// The picture version to load, if the picture is turned on.
    pub fn picture_version(&self) -> Option<&str> {
        self.image_version.as_deref().filter(|_| self.picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(v: serde_json::Value) -> UiSettings {
        UiSettings(v.as_object().cloned().unwrap_or_default())
    }

    #[test]
    fn valid_fields_replace_and_invalid_ones_are_ignored() {
        let base = WallpaperPrefs::default();
        let next = base.synced(&settings(json!({
            "draftWallpaper": "halftone",
            "draftWallpaperMotion": false,
            "draftWallpaperPicture": true,
            "draftWallpaperImageVersion": "0123456789abcdef",
        })));
        assert_eq!(next.wallpaper, "halftone");
        assert!(!next.motion);
        assert_eq!(next.picture_version(), Some("0123456789abcdef"));
        let kept = next.synced(&settings(json!({
            "draftWallpaper": "plaid",
            "draftWallpaperImageVersion": "0123456789ABCDEF",
        })));
        assert_eq!(kept.wallpaper, "halftone");
        assert_eq!(kept.image_version.as_deref(), Some("0123456789abcdef"));
        let cleared = kept.synced(&settings(json!({ "draftWallpaperImageVersion": null })));
        assert_eq!(cleared.image_version, None);
    }
}
