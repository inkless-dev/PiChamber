//! The new-session screen's wallpaper (`DraftWallpaper.tsx`): the pattern from
//! [`crate::wallpaper`] drawn for the whole window and centred on the chat column, with the
//! server's picture under it when turned on. `SessionWallpaper` is the same at a quarter
//! strength, still, faded out above the messages.
//!
//! As in React, layers are built off the UI thread (React waits for idle time) and fade in over
//! 400 ms on top of whatever they replace, which goes once covered. A moving pattern repaints at
//! 6 frames a second, also off the UI thread; render only shows finished images. Layers stay
//! when the screen closes, so coming back shows them at once; replaced images are released from
//! the GPU atlas.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, AppContext, Context, IntoElement, ParentElement, RenderImage, SharedString, Styled,
    Task, canvas, div, img, px,
};

use crate::shell::Shell;
use crate::wallpaper::{
    AsciiGrid, FRAME_MS, Fade, Painted, PainterOptions, Picture, Variant, Wallpaper,
    WallpaperPainter, device_scale, paint_picture_backdrop, wallpaper_canvas_size,
};

const FADE_IN: Duration = Duration::from_millis(400);

/// The server's picture, decoded (`loadWallpaperPicture`).
#[derive(Debug)]
pub struct DecodedPicture {
    pub version: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl DecodedPicture {
    /// Decode the picture's bytes (PNG, JPEG or WebP) to straight RGBA.
    pub fn decode(version: String, bytes: &[u8]) -> Option<Self> {
        let image = image::load_from_memory(bytes).ok()?.into_rgba8();
        let (width, height) = image.dimensions();
        Some(Self {
            version,
            width,
            height,
            rgba: image.into_raw(),
        })
    }

    fn picture(&self) -> Option<Picture<'_>> {
        Picture::new(self.width, self.height, &self.rgba)
    }
}

/// What to draw this frame.
pub struct Input {
    pub wallpaper: Wallpaper,
    pub moving: bool,
    pub picture: Option<Arc<DecodedPicture>>,
    pub fade: Fade,
    /// The theme's ink (`surface.foreground`).
    pub ink: [u8; 3],
    pub dark: bool,
    pub mono: SharedString,
    /// 1, or 0.25 for `SessionWallpaper`.
    pub opacity: f32,
}

/// Same key, same drawing.
#[derive(Clone, PartialEq)]
struct Key {
    wallpaper: Wallpaper,
    /// CSS size of the canvas, and the device scale in hundredths.
    size: (u32, u32),
    scale: u32,
    dark: bool,
    ink: [u8; 3],
    picture: Option<String>,
    fade: Fade,
    /// The backdrop is fainter under a pattern.
    under_pattern: bool,
}

enum Drawn {
    Image(Arc<RenderImage>),
    Ascii(Arc<AsciiGrid>),
}

struct Shown {
    key: Key,
    drawn: Drawn,
    /// CSS size, centred on the box.
    size: (f64, f64),
    since: Instant,
}

/// One layer: what shows, what it replaces while fading in, and what is being built.
#[derive(Default)]
struct Slot {
    shown: Option<Shown>,
    old: Option<Shown>,
    wanted: Option<Key>,
    building: Option<(Key, Task<()>)>,
}

type Pick = fn(&mut Shell) -> &mut WallpaperView;

/// The layers for one place (the new-session screen, or sessions).
pub struct WallpaperView {
    pick: Pick,
    backdrop: Slot,
    pattern: Slot,
    /// The shown pattern's painter, shared with the drift ticks.
    painter: Option<Arc<Mutex<WallpaperPainter>>>,
    /// `driftSeconds`: how far the drift has got.
    drift: f64,
    last_tick: Option<Instant>,
    ticker: Option<Task<()>>,
}

impl WallpaperView {
    /// `pick` finds this view in the shell, for background work to report back.
    pub fn new(pick: Pick) -> Self {
        Self {
            pick,
            backdrop: Slot::default(),
            pattern: Slot::default(),
            painter: None,
            drift: 0.0,
            last_tick: None,
            ticker: None,
        }
    }

    /// Stop drifting (the screen closed); the layers stay for next time.
    pub fn pause(&mut self) {
        self.ticker = None;
        self.last_tick = None;
    }

    /// The wallpaper element, absolutely filling its (relative) box, or `None` when there is
    /// nothing to draw yet.
    pub fn element(
        &mut self,
        input: &Input,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Shell>,
    ) -> Option<AnyElement> {
        let viewport = window.viewport_size();
        let (vw, vh) = (
            f64::from(f32::from(viewport.width)),
            f64::from(f32::from(viewport.height)),
        );
        let scale = device_scale(f64::from(window.scale_factor()));
        let variant = if input.dark {
            Variant::Dark
        } else {
            Variant::Light
        };
        let key = |wallpaper: Wallpaper| {
            let (w, h) = wallpaper_canvas_size(wallpaper, vw, vh);
            Key {
                wallpaper,
                size: (w.round() as u32, h.round() as u32),
                scale: (scale * 100.0).round() as u32,
                dark: input.dark,
                ink: input.ink,
                picture: input.picture.as_ref().map(|p| p.version.clone()),
                fade: input.fade,
                under_pattern: input.wallpaper != Wallpaper::None,
            }
        };

        // The picture, faint, under the pattern.
        let backdrop_key = input.picture.as_ref().map(|_| key(Wallpaper::None));
        if let Some(k) = self.want(true, backdrop_key, window)
            && let Some(picture) = input.picture.clone()
        {
            let (w, h) = wallpaper_canvas_size(Wallpaper::None, vw, vh);
            let under = k.under_pattern;
            let fade = input.fade;
            self.build(true, k, cx, move || {
                let frame =
                    paint_picture_backdrop(w, h, scale, picture.picture()?, variant, under, fade)?;
                let image = render_image(&frame.pixels, frame.width, frame.height, 1);
                Some((Drawn::Image(image), (w, h), None))
            });
        }

        let pattern_key = (input.wallpaper != Wallpaper::None).then(|| key(input.wallpaper));
        if let Some(k) = self.want(false, pattern_key, window) {
            let (w, h) = wallpaper_canvas_size(input.wallpaper, vw, vh);
            let (wallpaper, ink, fade, drift) =
                (input.wallpaper, input.ink, input.fade, self.drift);
            let picture = input.picture.clone();
            self.build(false, k, cx, move || {
                let mut painter = WallpaperPainter::new(PainterOptions {
                    wallpaper,
                    width: w,
                    height: h,
                    scale,
                    ink,
                    variant,
                    picture: picture.as_deref().and_then(DecodedPicture::picture),
                    fade,
                })?;
                let drawn = draw(&mut painter, drift, w, scale, wallpaper);
                Some((drawn, (w, h), Some(painter)))
            });
        }

        if input.moving && self.painter.is_some() {
            if self.ticker.is_none() {
                self.last_tick = Some(Instant::now());
                self.ticker = Some(self.start_ticker(scale, cx));
            }
        } else {
            self.pause();
        }

        // Drop what a finished fade has covered.
        for slot in [&mut self.backdrop, &mut self.pattern] {
            let covered = slot
                .shown
                .as_ref()
                .is_none_or(|s| s.since.elapsed() >= FADE_IN);
            if covered && let Some(old) = slot.old.take() {
                release(old.drawn, |image| {
                    let _ = window.drop_image(image);
                });
            }
        }

        let mut fading = false;
        let mut layers: Vec<AnyElement> = Vec::new();
        for slot in [&self.backdrop, &self.pattern] {
            if let Some(old) = &slot.old {
                layers.push(layer(old, 1.0, &input.mono));
            }
            if let Some(shown) = &slot.shown {
                let t = (shown.since.elapsed().as_secs_f32() / FADE_IN.as_secs_f32()).min(1.0);
                fading |= t < 1.0;
                // `opacity 400ms ease-out`.
                let opacity = pc_ui::motion::CubicBezier::new(0., 0., 0.58, 1.).ease(t);
                layers.push(layer(shown, opacity, &input.mono));
            }
        }
        if layers.is_empty() {
            return None;
        }
        if fading {
            window.request_animation_frame();
        }
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .overflow_hidden()
                .opacity(input.opacity)
                .children(layers)
                .into_any_element(),
        )
    }

    fn slot(&mut self, backdrop: bool) -> &mut Slot {
        if backdrop {
            &mut self.backdrop
        } else {
            &mut self.pattern
        }
    }

    /// Record what the slot should show; the key to build when it is neither shown nor being
    /// built. Nothing wanted clears the slot.
    fn want(
        &mut self,
        backdrop: bool,
        key: Option<Key>,
        window: &mut gpui_kit::Window,
    ) -> Option<Key> {
        let slot = self.slot(backdrop);
        slot.wanted.clone_from(&key);
        let Some(key) = key else {
            slot.building = None;
            for shown in [slot.shown.take(), slot.old.take()].into_iter().flatten() {
                release(shown.drawn, |image| {
                    let _ = window.drop_image(image);
                });
            }
            if !backdrop {
                self.painter = None;
            }
            return None;
        };
        let shown = slot.shown.as_ref().is_some_and(|s| s.key == key);
        let building = slot.building.as_ref().is_some_and(|(k, _)| *k == key);
        (!shown && !building).then_some(key)
    }

    /// Build a layer off the UI thread; it shows (fading in) if still wanted when done.
    fn build(
        &mut self,
        backdrop: bool,
        key: Key,
        cx: &mut Context<Shell>,
        job: impl FnOnce() -> Option<(Drawn, (f64, f64), Option<WallpaperPainter>)> + Send + 'static,
    ) {
        let pick = self.pick;
        let built = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { job() }).await;
            let _ = this.update(cx, |shell, cx| {
                let view = pick(shell);
                let slot = view.slot(backdrop);
                if slot.building.as_ref().is_some_and(|(k, _)| *k == built) {
                    slot.building = None;
                }
                let Some((drawn, size, painter)) = result else {
                    return;
                };
                if slot.wanted.as_ref() != Some(&built) {
                    release(drawn, |image| cx.drop_image(image, None));
                    return;
                }
                // The shown layer stays under the new one until the fade covers it.
                if let Some(previous) = slot.old.take() {
                    release(previous.drawn, |image| cx.drop_image(image, None));
                }
                slot.old = slot.shown.take();
                slot.shown = Some(Shown {
                    key: built,
                    drawn,
                    size,
                    since: Instant::now(),
                });
                if !backdrop {
                    view.painter = painter.map(|p| Arc::new(Mutex::new(p)));
                }
                cx.notify();
            });
        });
        self.slot(backdrop).building = Some((key, task));
    }

    /// Every `FRAME_MS`, advance the drift and repaint the pattern off the UI thread.
    fn start_ticker(&mut self, scale: f64, cx: &mut Context<Shell>) -> Task<()> {
        let pick = self.pick;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(FRAME_MS / 1000.0))
                    .await;
                let job = this.update(cx, |shell, _| {
                    let view = pick(shell);
                    let painter = view.painter.clone()?;
                    let shown = view.pattern.shown.as_ref()?;
                    let now = Instant::now();
                    if let Some(last) = view.last_tick {
                        // Capped, so time away (no frames ran) is not skipped over.
                        view.drift += now.duration_since(last).as_secs_f64().min(0.25);
                    }
                    view.last_tick = Some(now);
                    Some((painter, view.drift, shown.size.0, shown.key.wallpaper))
                });
                let Ok(job) = job else { break };
                let Some((painter, drift, width, wallpaper)) = job else {
                    continue;
                };
                let for_painter = painter.clone();
                let drawn = cx
                    .background_spawn(async move {
                        let mut painter =
                            for_painter.lock().unwrap_or_else(PoisonError::into_inner);
                        draw(&mut painter, drift, width, scale, wallpaper)
                    })
                    .await;
                let kept = this.update(cx, |shell, cx| {
                    let view = pick(shell);
                    let current = view
                        .painter
                        .as_ref()
                        .is_some_and(|p| Arc::ptr_eq(p, &painter));
                    match view.pattern.shown.as_mut() {
                        Some(shown) if current => {
                            let old = std::mem::replace(&mut shown.drawn, drawn);
                            release(old, |image| cx.drop_image(image, None));
                            cx.notify();
                        }
                        _ => release(drawn, |image| cx.drop_image(image, None)),
                    }
                });
                if kept.is_err() {
                    break;
                }
            }
        })
    }
}

/// Hand a drawn image back to the GPU atlas.
fn release(drawn: Drawn, drop_image: impl FnOnce(Arc<RenderImage>)) {
    if let Drawn::Image(image) = drawn {
        drop_image(image);
    }
}

/// A layer centred on the box at its CSS size.
fn layer(shown: &Shown, opacity: f32, mono: &SharedString) -> AnyElement {
    let (w, h) = (px(shown.size.0 as f32), px(shown.size.1 as f32));
    let inner: AnyElement = match &shown.drawn {
        Drawn::Image(image) => img(image.clone()).w(w).h(h).flex_none().into_any_element(),
        Drawn::Ascii(grid) => ascii_canvas(grid.clone(), mono.clone(), w, h),
    };
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .opacity(opacity)
        .child(inner)
        .into_any_element()
}

/// Paint the pattern at `seconds` into something GPUI draws. Pixelated patterns are blown up
/// to device pixels here (nearest neighbour), since GPUI samples images smoothly.
fn draw(
    painter: &mut WallpaperPainter,
    seconds: f64,
    css_width: f64,
    scale: f64,
    wallpaper: Wallpaper,
) -> Drawn {
    match painter.paint(seconds) {
        Painted::Pixels(frame) => {
            let factor = if wallpaper.is_pixelated() {
                ((css_width * scale) / f64::from(frame.width.max(1)))
                    .round()
                    .max(1.0) as u32
            } else {
                1
            };
            Drawn::Image(render_image(
                &frame.pixels,
                frame.width,
                frame.height,
                factor,
            ))
        }
        Painted::Ascii(grid) => Drawn::Ascii(Arc::new(grid.clone())),
    }
}

/// Straight RGBA to GPUI's BGRA, each pixel repeated `factor` times across and down.
fn render_image(rgba: &[u8], width: u32, height: u32, factor: u32) -> Arc<RenderImage> {
    let (w, h, f) = (width as usize, height as usize, factor.max(1) as usize);
    let (ow, oh) = (w * f, h * f);
    let mut out = vec![0u8; ow * oh * 4];
    for y in 0..h {
        let src = &rgba[y * w * 4..(y + 1) * w * 4];
        let row = &mut out[y * f * ow * 4..(y * f + 1) * ow * 4];
        for (x, px) in src.as_chunks::<4>().0.iter().enumerate() {
            let bgra = [px[2], px[1], px[0], px[3]];
            for i in 0..f {
                let at = (x * f + i) * 4;
                row[at..at + 4].copy_from_slice(&bgra);
            }
        }
        for i in 1..f {
            let (done, rest) = out.split_at_mut((y * f + i) * ow * 4);
            rest[..ow * 4].copy_from_slice(&done[y * f * ow * 4..(y * f + 1) * ow * 4]);
        }
    }
    let buffer = image::RgbaImage::from_raw(ow as u32, oh as u32, out)
        .unwrap_or_else(|| image::RgbaImage::new(1, 1));
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// A ramp character's font, glyph and advance.
type Glyph = (gpui_kit::FontId, gpui_kit::GlyphId, f32);

/// The ASCII pattern: each character centred in its 7 x 13 cell (`textAlign: center`,
/// `textBaseline: middle`) in the mono font at 11 px.
fn ascii_canvas(
    grid: Arc<AsciiGrid>,
    mono: SharedString,
    width: gpui_kit::Pixels,
    height: gpui_kit::Pixels,
) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let font = gpui_kit::font(mono.clone());
            let size = px(grid.font_px as f32);
            let text = window.text_system().clone();
            let font_id = text.resolve_font(&font);
            let ascent = f32::from(text.ascent(font_id, size));
            let descent = f32::from(text.descent(font_id, size)).abs();
            // The em box's middle: the baseline sits half the box's ascent-minus-descent below.
            let em = ascent + descent;
            let middle = if em > 0.0 {
                (ascent - descent) / em * f32::from(size) / 2.0
            } else {
                0.0
            };
            let mut glyphs: Vec<(char, Option<Glyph>)> = Vec::new();
            for cell in &grid.cells {
                let found = match glyphs.iter().find(|(c, _)| *c == cell.ch) {
                    Some((_, g)) => *g,
                    None => {
                        let run = gpui_kit::TextRun {
                            len: cell.ch.len_utf8(),
                            font: font.clone(),
                            color: gpui_kit::black(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let line = text.shape_line(cell.ch.to_string().into(), size, &[run], None);
                        let g = line.runs.first().and_then(|r| {
                            r.glyphs
                                .first()
                                .map(|g| (r.font_id, g.id, f32::from(line.width)))
                        });
                        glyphs.push((cell.ch, g));
                        g
                    }
                };
                let Some((font_id, glyph, advance)) = found else {
                    continue;
                };
                let cx = (cell.col as f32 + 0.5) * grid.cell_width as f32;
                let cy = (cell.row as f32 + 0.5) * grid.cell_height as f32;
                let origin = gpui_kit::point(
                    bounds.origin.x + px(cx - advance / 2.0),
                    bounds.origin.y + px(cy + middle),
                );
                let [r, g, b] = cell.rgb;
                let color: gpui_kit::Hsla = gpui_kit::Rgba {
                    r: f32::from(r) / 255.0,
                    g: f32::from(g) / 255.0,
                    b: f32::from(b) / 255.0,
                    a: cell.alpha,
                }
                .into();
                let _ = window.paint_glyph(origin, font_id, glyph, size, color);
            }
        },
    )
    .w(width)
    .h(height)
    .flex_none()
    .into_any_element()
}
