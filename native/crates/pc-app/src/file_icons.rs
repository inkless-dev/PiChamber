//! File-type icons for native views (`components/icons/FileTypeIcon.tsx`).
//!
//! The icons are multi-colour SVGs, so they are rasterised with resvg at the logical size times
//! the window scale factor and drawn with `img()`. Each (icon id, pixel size) is rasterised once,
//! on first use, and the decoded image is shared afterwards; a frame never rasterises twice.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use gpui_kit::{
    AnyElement, Image, ImageFormat, IntoElement, ObjectFit, Styled, StyledImage, div, img, px,
};
use pc_ui::{file_type_icon_id, file_type_icon_svg};

type Key = (&'static str, u32);

fn cache() -> &'static Mutex<HashMap<Key, Option<Arc<Image>>>> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Option<Arc<Image>>>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

/// The icon for `path`, `size` logical pixels square (`FileTypeIcon`'s `h-4 w-4` is 16).
/// `light`: the theme is light. `scale`: the window scale factor. An icon that cannot be drawn
/// leaves an empty box of the same size.
pub fn file_type_icon(path: &str, size: f32, light: bool, scale: f32) -> AnyElement {
    match file_type_icon_image(path, size, light, scale) {
        Some(image) => img(image)
            .size(px(size))
            .flex_none()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        None => div().size(px(size)).flex_none().into_any_element(),
    }
}

/// The rasterised icon for `path` (the cached image `file_type_icon` draws).
pub fn file_type_icon_image(path: &str, size: f32, light: bool, scale: f32) -> Option<Arc<Image>> {
    let id = file_type_icon_id(path, None, light);
    let pixels = (size * scale).ceil().max(1.0) as u32;
    let mut cache = cache().lock().unwrap_or_else(PoisonError::into_inner);
    cache
        .entry((id, pixels))
        .or_insert_with(|| {
            rasterize(id, pixels).map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)))
        })
        .clone()
}

/// The icon's SVG at `pixels` square, as PNG bytes (straight alpha).
fn rasterize(id: &str, pixels: u32) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(file_type_icon_svg(id)?, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(pixels, pixels)?;
    let size = tree.size();
    let fit = pixels as f32 / size.width().max(size.height());
    let transform = tiny_skia::Transform::from_translate(
        (pixels as f32 - size.width() * fit) / 2.0,
        (pixels as f32 - size.height() * fit) / 2.0,
    )
    .pre_scale(fit, fit);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let rgba: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    let image = image::RgbaImage::from_raw(pixels, pixels, rgba)?;
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterises_once_per_id_and_size() {
        let a = file_type_icon_image("src/billing.ts", 16.0, false, 2.0).unwrap();
        let b = file_type_icon_image("other/dir/x.ts", 16.0, false, 2.0).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        let c = file_type_icon_image("src/billing.ts", 16.0, false, 1.0).unwrap();
        assert!(!Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn png_is_the_requested_size_with_colour() {
        let png = rasterize("typescript", 32).unwrap();
        let rgba = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(rgba.dimensions(), (32, 32));
        assert!(
            rgba.pixels().any(|p| p[3] > 0 && p[2] > p[0]),
            "blue ts mark"
        );
    }

    #[test]
    fn missing_icon_has_no_image() {
        assert!(rasterize("not-an-icon", 16).is_none());
    }
}
