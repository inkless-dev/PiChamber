//! The session-loading logo (`PiChamberLogo isAnimated` in ChatContainer's loading state).
//!
//! React sweeps a diagonal gradient band across the logo, masked to its shape, every 1.8 s
//! (`cubic-bezier(0.4, 0, 0.2, 1)`). GPUI cannot mask a gradient to a path, so each frame of the
//! loop is the React SVG with the band at that frame's offset, rasterised with resvg on first
//! use. The frames are kept only while a session is loading: [`release`] drops them.

use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use gpui_kit::{Image, ImageFormat};
use pc_ui::motion::CubicBezier;

/// The loop: `pc-shimmer-anim 1.8s cubic-bezier(0.4,0,0.2,1) infinite`.
pub const PERIOD: Duration = Duration::from_millis(1800);
/// Frames per loop: 30 a second.
const FRAMES: usize = 54;
/// `animationDelay: 400ms` before the `fade-in-0 duration-200` starts.
pub const DELAY: Duration = Duration::from_millis(400);
pub const FADE: Duration = Duration::from_millis(200);
/// `width={120} height={120}`.
pub const SIZE: f32 = 120.;

const EASE: CubicBezier = CubicBezier::new(0.4, 0., 0.2, 1.);

/// (colour, pixel size) and the frames rasterised so far.
type Frames = ((String, u32), Vec<Option<Arc<Image>>>);

fn cache() -> &'static Mutex<Option<Frames>> {
    static CACHE: OnceLock<Mutex<Option<Frames>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

/// Drop the rasterised frames (loading ended).
pub fn release() {
    *cache().lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// The frame shown `elapsed` into the loop.
pub fn frame_index(elapsed: Duration) -> usize {
    let t = (elapsed.as_secs_f32() % PERIOD.as_secs_f32()) / PERIOD.as_secs_f32();
    ((t * FRAMES as f32) as usize).min(FRAMES - 1)
}

/// The logo's opacity `since` the load started: hidden for [`DELAY`], then a [`FADE`] in.
pub fn opacity(since: Duration) -> f32 {
    let t = since.saturating_sub(DELAY).as_secs_f32() / FADE.as_secs_f32();
    t.clamp(0., 1.)
}

/// Frame `index` of the logo in `color` (`#rrggbb`), `pixels` square.
pub fn frame(index: usize, color: &str, pixels: u32) -> Option<Arc<Image>> {
    let mut guard = cache().lock().unwrap_or_else(PoisonError::into_inner);
    let key = (color.to_string(), pixels);
    if guard.as_ref().is_none_or(|(k, _)| *k != key) {
        *guard = Some((key, vec![None; FRAMES]));
    }
    let (_, frames) = guard.as_mut()?;
    let slot = frames.get_mut(index)?;
    if slot.is_none() {
        let png = rasterize(&svg(color, sweep_offset(index)), pixels)?;
        *slot = Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
    }
    slot.clone()
}

/// `translate(-110px, -110px)` to `translate(110px, 110px)`, eased, at frame `index`.
fn sweep_offset(index: usize) -> f32 {
    let t = index as f32 / FRAMES as f32;
    -110. + 220. * EASE.ease(t)
}

/// `PiChamberLogo` with `isAnimated`, the band translated by `offset` user units.
fn svg(color: &str, offset: f32) -> String {
    format!(
        r##"<svg width="100" height="100" viewBox="0 0 100 100" fill="none" xmlns="http://www.w3.org/2000/svg">
<defs>
<linearGradient id="g" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="100" y2="100">
<stop offset="0%" stop-color="{c}" stop-opacity="0"/>
<stop offset="35%" stop-color="{c}" stop-opacity="0"/>
<stop offset="50%" stop-color="{c}" stop-opacity="1"/>
<stop offset="65%" stop-color="{c}" stop-opacity="0"/>
<stop offset="100%" stop-color="{c}" stop-opacity="0"/>
</linearGradient>
<mask id="m" maskUnits="userSpaceOnUse" maskContentUnits="userSpaceOnUse" x="0" y="0" width="100" height="100">
<g fill="none">
<path d="M50 3 91 27 50 51 9 27Z" fill="white" opacity="0.3"/>
<path d="M9 27 50 51V97L9 73Z" fill="white" opacity="0.55"/>
<path d="M50 51 91 27V73L50 97Z" fill="white" opacity="0.85"/>
<path d="M50 3 91 27V73L50 97 9 73V27Z" stroke="white" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>
<path d="M28 31H72 M38 31V68 M62 31V55C62 64 67 68 75 68" stroke="white" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/>
</g>
</mask>
</defs>
<path d="M50 3 91 27 50 51 9 27Z" fill="{c}" opacity="0.04"/>
<path d="M9 27 50 51V97L9 73Z" fill="{c}" opacity="0.08"/>
<path d="M50 51 91 27V73L50 97Z" fill="{c}" opacity="0.13"/>
<path d="M50 3 91 27V73L50 97 9 73V27Z" stroke="{c}" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" opacity="0.6"/>
<path d="M28 31H72 M38 31V68 M62 31V55C62 64 67 68 75 68" stroke="{c}" stroke-width="6" stroke-linecap="round" stroke-linejoin="round" opacity="0.75"/>
<g mask="url(#m)">
<rect x="-50" y="-50" width="200" height="200" fill="url(#g)" transform="translate({o} {o})"/>
</g>
</svg>"##,
        c = color,
        o = offset,
    )
}

/// `svg` at `pixels` square, as PNG bytes (straight alpha).
fn rasterize(svg: &str, pixels: u32) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(pixels, pixels)?;
    let fit = pixels as f32 / 100.;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(fit, fit),
        &mut pixmap.as_mut(),
    );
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
    fn the_band_sweeps_corner_to_corner_once_a_loop() {
        assert_eq!(frame_index(Duration::ZERO), 0);
        assert_eq!(frame_index(PERIOD), 0);
        assert_eq!(frame_index(PERIOD / 2), FRAMES / 2);
        assert_eq!(sweep_offset(0), -110.);
        assert!(sweep_offset(FRAMES - 1) > 100.);
    }

    #[test]
    fn the_logo_waits_then_fades_in() {
        assert_eq!(opacity(Duration::from_millis(399)), 0.);
        assert_eq!(opacity(Duration::from_millis(500)), 0.5);
        assert_eq!(opacity(Duration::from_secs(2)), 1.);
    }

    #[test]
    fn every_frame_rasterises_and_the_cache_follows_the_colour() {
        let a = frame(0, "#dcdce0", 120).expect("frame 0");
        assert!(Arc::ptr_eq(&a, &frame(0, "#dcdce0", 120).unwrap()));
        assert!(frame(FRAMES - 1, "#dcdce0", 120).is_some());
        let b = frame(0, "#101010", 120).unwrap();
        assert!(!Arc::ptr_eq(&a, &b));
        release();
    }
}
