//! Asset source: PiChamber icons first, then gpui-kit's bundled assets.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

use crate::icons_gen::ICONS;

/// Path prefix for PiChamber icons, e.g. `pc-icons/add.svg`.
pub const ICON_PREFIX: &str = "pc-icons/";

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(rest) = path.strip_prefix(ICON_PREFIX) {
            let name = rest.strip_suffix(".svg").unwrap_or(rest);
            return Ok(icon_svg(name).map(Cow::Borrowed));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.starts_with(ICON_PREFIX.trim_end_matches('/')) {
            return Ok(ICONS
                .iter()
                .map(|(name, _)| format!("{ICON_PREFIX}{name}.svg").into())
                .collect());
        }
        gpui_kit::assets::Assets.list(path)
    }
}

/// Icons React draws from its own components rather than the sprite (`StopIcon`), and sonner's
/// toast icons (MIT, `sonner/dist`), and the app's logo (`PiChamberLogo`, still).
const EXTRA_ICONS: &[(&str, &[u8])] = &[
    (
        "pichamber-logo",
        include_bytes!("../assets/icons-extra/pichamber-logo.svg"),
    ),
    (
        "stop-duotone",
        include_bytes!("../assets/icons-extra/stop-duotone.svg"),
    ),
    (
        "toast-error",
        include_bytes!("../assets/icons-extra/toast-error.svg"),
    ),
    (
        "toast-info",
        include_bytes!("../assets/icons-extra/toast-info.svg"),
    ),
    (
        "toast-success",
        include_bytes!("../assets/icons-extra/toast-success.svg"),
    ),
    (
        "toast-warning",
        include_bytes!("../assets/icons-extra/toast-warning.svg"),
    ),
];

/// SVG bytes for a PiChamber icon name (the `IconName` strings used by the React UI).
pub fn icon_svg(name: &str) -> Option<&'static [u8]> {
    ICONS
        .binary_search_by(|(n, _)| n.cmp(&name))
        .ok()
        .map(|i| ICONS[i].1)
        .or_else(|| {
            EXTRA_ICONS
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, b)| *b)
        })
}

/// Asset path for an icon name.
pub fn icon_path(name: &str) -> SharedString {
    format!("{ICON_PREFIX}{name}.svg").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_sorted_and_loadable() {
        assert!(ICONS.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(icon_svg("add").is_some());
        assert!(icon_svg("send-plane-2").is_some());
        assert!(icon_svg("not-an-icon").is_none());
        assert!(icon_svg("stop-duotone").is_some());
        let svg = Assets.load("pc-icons/terminal.svg").unwrap().unwrap();
        assert!(svg.starts_with(b"<svg"));
    }
}
