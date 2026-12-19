//! Project icons and provider logos for the views.
//!
//! The UI thread only peeks at `pc_client::AssetCache`; when an entry is due, the fetch runs on a
//! worker and wakes the window, and the next frame peeks again. Decoded images are memoised by
//! asset bytes so a frame never re-creates them.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use gpui_kit::{Image, ImageFormat};
use pc_client::assets::{Asset, AssetCache, AssetKind, Peek, default_cache_dir};
use pc_client::{HttpClient, Workers};
use pc_ui::{IconImage, IconTone, classify_icon_tone};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A decoded icon and the bytes it came from (kept alive so the memo key stays unique).
type Decoded = (Arc<[u8]>, IconImage);

pub struct Icons {
    cache: Arc<AssetCache>,
    workers: Workers,
    wake: Wake,
    /// Keys with a fetch in flight (so a frame doesn't queue duplicates).
    in_flight: Arc<Mutex<HashSet<String>>>,
    /// Decoded images by the address of the asset's bytes and the treatment; holding the bytes
    /// keeps the address from being reused by another asset.
    images: HashMap<(usize, Treatment), Decoded>,
}

impl Icons {
    pub fn new(wake: Wake) -> Self {
        let cache = Arc::new(
            default_cache_dir().map_or_else(AssetCache::in_memory, |dir| {
                AssetCache::new(dir.join("assets"))
            }),
        );
        let workers = Workers::new(2);
        {
            let cache = Arc::clone(&cache);
            let wake = Arc::clone(&wake);
            workers.spawn(move || {
                if cache.load_disk() > 0 {
                    wake();
                }
            });
        }
        Self {
            cache,
            workers,
            wake,
            in_flight: Arc::default(),
            images: HashMap::new(),
        }
    }

    /// The icon for a project folder on the server behind `http` (`None`: draw the letter mark).
    pub fn project(&mut self, http: &HttpClient, directory: &str) -> Option<IconImage> {
        let peek = self.cache.peek_project_icon(http.base_url(), directory);
        let key = format!("project:{}|{directory}", http.base_url());
        let (cache, http, dir) = (Arc::clone(&self.cache), http.clone(), directory.to_string());
        self.fetch_if_due(&peek, key, move || {
            let _ = cache.project_icon(&http, &dir);
        });
        peek.asset.and_then(|a| self.image(&a, Treatment::Project))
    }

    /// A provider's logo (bundled or from models.dev), or `None` for the fallback icon.
    /// `dark`: the theme is dark (the footer inverts logos there).
    pub fn logo(&mut self, provider_id: &str, dark: bool) -> Option<Arc<Image>> {
        let peek = self.cache.peek_provider_logo(provider_id);
        let key = format!("logo:{provider_id}");
        let (cache, id) = (Arc::clone(&self.cache), provider_id.to_string());
        self.fetch_if_due(&peek, key, move || {
            let _ = cache.provider_logo(&id);
        });
        peek.asset
            .and_then(|a| self.image(&a, Treatment::FooterLogo { dark }))
            .map(|i| i.image)
    }

    fn fetch_if_due(&self, peek: &Peek, key: String, fetch: impl FnOnce() + Send + 'static) {
        if !peek.due {
            return;
        }
        {
            let mut in_flight = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !in_flight.insert(key.clone()) {
                return;
            }
        }
        let in_flight = Arc::clone(&self.in_flight);
        let wake = Arc::clone(&self.wake);
        self.workers.spawn(move || {
            fetch();
            in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&key);
            wake();
        });
    }

    fn image(&mut self, asset: &Asset, treatment: Treatment) -> Option<IconImage> {
        let format = match asset.kind {
            AssetKind::Svg => ImageFormat::Svg,
            AssetKind::Png => ImageFormat::Png,
            AssetKind::Jpeg => ImageFormat::Jpeg,
            AssetKind::Webp => ImageFormat::Webp,
            AssetKind::Gif => ImageFormat::Gif,
            // ICO arrives converted to PNG; anything else falls back to the letter mark.
            AssetKind::Ico | AssetKind::Other(_) => return None,
        };
        let key = (asset.bytes.as_ptr() as usize, treatment);
        let (_, icon) = self.images.entry(key).or_insert_with(|| {
            let bytes = match (treatment, format) {
                (Treatment::FooterLogo { dark }, ImageFormat::Svg) => {
                    footer_logo_svg(&String::from_utf8_lossy(&asset.bytes), dark).into_bytes()
                }
                _ => asset.bytes.to_vec(),
            };
            let tone = match treatment {
                Treatment::Project => measure_tone(format, &asset.bytes),
                Treatment::FooterLogo { .. } => IconTone::Mixed,
            };
            (
                Arc::clone(&asset.bytes),
                IconImage {
                    image: Arc::new(Image::from_bytes(format, bytes)),
                    tone,
                },
            )
        });
        Some(icon.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Treatment {
    /// Sidebar project icon: measure its tone for the plate.
    Project,
    /// Message footer: `brightness(0.9) contrast(1.1)`, plus `invert(1)` on dark themes.
    FooterLogo { dark: bool },
}

/// React samples the loaded icon on a 16×16 canvas.
const TONE_SAMPLE: u32 = 16;

/// `measureIconTone`: rasterise at 16×16 and classify the (straight-alpha) pixels.
fn measure_tone(format: ImageFormat, bytes: &[u8]) -> IconTone {
    let rgba = match format {
        ImageFormat::Svg => rasterize_svg(bytes),
        _ => image::load_from_memory(bytes).ok().map(|img| {
            image::imageops::resize(
                &img.to_rgba8(),
                TONE_SAMPLE,
                TONE_SAMPLE,
                image::imageops::FilterType::Triangle,
            )
            .into_raw()
        }),
    };
    rgba.map_or(IconTone::Mixed, |px| classify_icon_tone(&px))
}

fn rasterize_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(TONE_SAMPLE, TONE_SAMPLE)?;
    let size = tree.size();
    let scale = (TONE_SAMPLE as f32 / size.width()).min(TONE_SAMPLE as f32 / size.height());
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // Canvas `getImageData` is straight alpha; tiny-skia stores premultiplied.
    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

/// The footer's CSS filter applied to an SVG's colours, so the logo stays a crisp vector:
/// `currentColor` is black inside an `<img>`, then every colour goes through
/// `brightness(0.9) contrast(1.1)` and, on dark themes, `invert(1)`.
fn footer_logo_svg(svg: &str, dark: bool) -> String {
    let filter = |c: f32| {
        let c = ((c * 0.9 - 0.5) * 1.1 + 0.5).clamp(0.0, 1.0);
        if dark { 1.0 - c } else { c }
    };
    let hex = |rgb: [u8; 3]| {
        let [r, g, b] = rgb.map(|v| (filter(f32::from(v) / 255.0) * 255.0).round() as u8);
        format!("#{r:02x}{g:02x}{b:02x}")
    };
    let mut s = svg
        .replace("currentColor", "#000000")
        .replace("currentcolor", "#000000");
    // Named colours become plain hex first; the hex pass below filters every colour once.
    for (name, plain) in [("black", "#000000"), ("white", "#ffffff")] {
        for (pre, post) in [("=\"", "\""), (":", ";"), (":", "\"")] {
            s = s.replace(
                &format!("{pre}{name}{post}"),
                &format!("{pre}{plain}{post}"),
            );
        }
    }
    // `#rgb` and `#rrggbb` colours.
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find('#') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let digits = tail.chars().take_while(char::is_ascii_hexdigit).count();
        let parse = |h: &str| u8::from_str_radix(h, 16).ok();
        let rgb = match digits {
            6 => Some([parse(&tail[0..2]), parse(&tail[2..4]), parse(&tail[4..6])]),
            3 => Some([0, 1, 2].map(|k| parse(&tail[k..=k]).map(|v| v * 17))),
            _ => None,
        };
        match rgb {
            Some([Some(r), Some(g), Some(b)]) => {
                out.push_str(&hex([r, g, b]));
                rest = &tail[digits..];
            }
            _ => {
                out.push('#');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_logos_invert_on_dark_themes() {
        let svg = r##"<svg><path stroke="currentColor"/><rect fill="#fff"/><g style="fill:black;"/></svg>"##;
        let dark = footer_logo_svg(svg, true);
        assert!(dark.contains(r##"stroke="#ffffff""##), "{dark}");
        assert!(dark.contains(r##"fill="#0f0f0f""##), "{dark}");
        assert!(dark.contains("fill:#ffffff;"), "{dark}");
        let light = footer_logo_svg(svg, false);
        assert!(light.contains(r##"stroke="#000000""##), "{light}");
        // url(#id) references are left alone.
        assert_eq!(footer_logo_svg("url(#grad)", true), "url(#grad)");
    }

    #[test]
    fn tone_of_a_dark_svg() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><path d="M20 4a12 12 0 1 0 8 20A10 10 0 0 1 20 4z" fill="#14141a"/></svg>"##;
        assert_eq!(measure_tone(ImageFormat::Svg, svg), IconTone::Dark);
        let mixed = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 1"><rect width="1" height="1" fill="#000"/><rect x="1" width="1" height="1" fill="#fff"/></svg>"##;
        assert_eq!(measure_tone(ImageFormat::Svg, mixed), IconTone::Mixed);
    }
}
