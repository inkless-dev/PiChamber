#![allow(clippy::chunks_exact_to_as_chunks)]
//! The new-session wallpaper painters, ported from `packages/ui/src/lib/wallpaper.ts` (field,
//! density, fades, thresholds) and `components/chat/lib/wallpaperPainters.ts` (the five patterns
//! and the picture backdrop). Pure and UI-free: a [`WallpaperPainter`] is built once for a size,
//! scale, ink and optional picture, then [`WallpaperPainter::paint`] redraws it at any time (the
//! TS loop does so at [`FRAME_MS`], 6 fps, only for patterns that [`Wallpaper::can_move`]).
//!
//! # Output
//!
//! Pixel patterns draw into a [`Frame`]: RGBA8, **straight (non-premultiplied) alpha**, row-major,
//! the same bytes `putImageData` would hold. The frame's pixel size depends on the pattern (see
//! [`WallpaperPainter::paint`]); the TS stretches it to the canvas' CSS size, `pixelated` for dither
//! and grain ([`Wallpaper::is_pixelated`]). ASCII is not rasterised: it paints an [`AsciiGrid`].
//!
//! # Canvas semantics that were approximated
//!
//! * Arcs (halftone dots) and lines (strands) are rasterised here: dots with 4x4 supersampling,
//!   strands as round-capped capsules with one-pixel coverage antialiasing. Strokes of one
//!   weight and colour are unioned (max coverage), like one canvas path, then composited
//!   source-over, so the drawing order matches the TS; edge pixels differ by a few levels.
//! * `drawImage` with high-quality smoothing is an area average when shrinking and bilinear when
//!   enlarging; browsers use their own mipmap filters, so tones differ slightly.
//! * Halftone repaints every lit cell each frame (the TS only redraws cells whose sprite
//!   changed); the result is identical at integer scales.

use std::collections::HashMap;
use std::sync::OnceLock;

/// `Wallpaper` from `wallpaper.ts`: none, or one of five patterns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wallpaper {
    None,
    Dither,
    Ascii,
    Halftone,
    Strands,
    Grain,
}

impl Wallpaper {
    /// `isWallpaper`: parses the `draftWallpaper` setting's string values.
    pub fn from_setting(value: &str) -> Option<Self> {
        match value {
            "none" => Some(Self::None),
            "dither" => Some(Self::Dither),
            "ascii" => Some(Self::Ascii),
            "halftone" => Some(Self::Halftone),
            "strands" => Some(Self::Strands),
            "grain" => Some(Self::Grain),
            _ => None,
        }
    }

    /// `wallpaperCanMove`: whether the pattern can drift. Grain always holds still.
    pub fn can_move(self) -> bool {
        !matches!(self, Self::None | Self::Grain)
    }

    /// `isPixelatedWallpaper`: the frame holds one pixel per cell and is scaled up crisply.
    pub fn is_pixelated(self) -> bool {
        matches!(self, Self::Dither | Self::Grain)
    }

    /// `followsPictureShape`: with a picture, these follow its light and dark.
    pub fn follows_picture_shape(self) -> bool {
        matches!(self, Self::Dither | Self::Ascii | Self::Halftone)
    }

    /// `CELLS`: one cell of the pattern in CSS pixels (`DITHER_CELL_PX`, `ASCII_CELL`, ...).
    pub fn cell(self) -> (f64, f64) {
        match self {
            Self::Dither => (DITHER_CELL_PX, DITHER_CELL_PX),
            Self::Ascii => (ASCII_CELL_WIDTH, ASCII_CELL_HEIGHT),
            Self::Halftone => (HALFTONE_CELL_PX, HALFTONE_CELL_PX),
            Self::Strands => (STRAND_CELL_PX, STRAND_CELL_PX),
            Self::Grain => (1.0, 1.0),
            Self::None => (2.0, 2.0),
        }
    }
}

/// `WallpaperFade`: how a wallpaper fades out toward the bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fade {
    None,
    /// Phones' compact draft layout (`useCompactDraftLayout`); the desktop client has none.
    #[cfg_attr(not(test), expect(dead_code, reason = "phones only"))]
    Bottom,
    Session,
    Full,
}

impl Fade {
    /// `WALLPAPER_FADE_STOPS`: where the fade starts and ends, as shares of the height.
    fn stops(self) -> Option<(f64, f64)> {
        match self {
            Self::Bottom => Some((0.45, 0.78)),
            Self::Session => Some((0.12, 0.55)),
            Self::None | Self::Full => None,
        }
    }

    /// `wallpaperFade`: how much shows at `y` CSS pixels from the top of a `height` box.
    pub fn at(self, y: f64, height: f64) -> f64 {
        let Some((from, to)) = self.stops() else {
            return 1.0;
        };
        let t = (y / height.max(1.0) - from) / (to - from);
        if t <= 0.0 {
            1.0
        } else if t >= 1.0 {
            0.0
        } else {
            1.0 - t
        }
    }
}

/// `variant`: the theme's light or dark side. Dark themes have light ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Light,
    Dark,
}

/// An ink colour, `{ r, g, b }` in 0..=255.
pub type Rgb = [u8; 3];

/// `DITHER_CELL_PX`: one dither dot, in CSS pixels.
pub const DITHER_CELL_PX: f64 = 3.0;
/// `ASCII_CELL.width`: one ASCII character cell, in CSS pixels.
pub const ASCII_CELL_WIDTH: f64 = 7.0;
/// `ASCII_CELL.height`.
pub const ASCII_CELL_HEIGHT: f64 = 13.0;
/// `ASCII_RAMP`: light to dense; a space is an empty cell.
pub const ASCII_RAMP: &str = " .:-=+*#%@";
/// The font size the TS draws ASCII characters at, in CSS pixels (`11 * scale` device pixels),
/// in the `--font-mono` family, centred horizontally and vertically in the cell.
pub const ASCII_FONT_PX: f64 = 11.0;
/// `FRAME_MS`: moving patterns draw this often; the drift is slow, so more buys nothing.
pub const FRAME_MS: f64 = 1000.0 / 6.0;

const HALFTONE_CELL_PX: f64 = 8.0;
const HALFTONE_LEVELS: usize = 8;
const STRAND_CELL_PX: f64 = 12.0;
const STRAND_COLOUR_LEVELS: u32 = 6;

/// `DRIFT_RADIANS_PER_SECOND`: the bands drift one full cycle a minute.
const DRIFT_RADIANS_PER_SECOND: f64 = std::f64::consts::TAU / 60.0;
/// `PICTURE_DRIFT`: how far the drifting bands push a picture's tone up or down.
const PICTURE_DRIFT: f64 = 0.4;

/// `BAYER_8` ranks, before `(rank + 0.5) / 64`.
const BAYER_8: [u8; 64] = [
    0, 32, 8, 40, 2, 34, 10, 42, 48, 16, 56, 24, 50, 18, 58, 26, 12, 44, 4, 36, 14, 46, 6, 38, 60,
    28, 52, 20, 62, 30, 54, 22, 3, 35, 11, 43, 1, 33, 9, 41, 51, 19, 59, 27, 49, 17, 57, 25, 15,
    47, 7, 39, 13, 45, 5, 37, 63, 31, 55, 23, 61, 29, 53, 21,
];

/// `bayerThreshold`: ordered-dither threshold for a cell, in (0, 1).
pub fn bayer_threshold(col: usize, row: usize) -> f32 {
    (f32::from(BAYER_8[(row & 7) * 8 + (col & 7)]) + 0.5) / 64.0
}

/// `hash`: `Math.imul` arithmetic on 32-bit words, scaled to [0, 1].
fn hash(x: i32, y: i32) -> f64 {
    let mut h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    f64::from(h ^ (h >> 16)) / 4_294_967_295.0
}

/// `grainAt`: a fixed random value in [0, 1] for a pixel.
pub fn grain_at(x: i32, y: i32) -> f64 {
    hash(x, y)
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// `valueNoise`.
fn value_noise(x: f64, y: f64) -> f64 {
    let xf = x.floor();
    let yf = y.floor();
    let (xi, yi) = (xf as i32, yf as i32);
    let u = smooth(x - xf);
    let v = smooth(y - yf);
    let top = hash(xi, yi) + (hash(xi + 1, yi) - hash(xi, yi)) * u;
    let bottom = hash(xi, yi + 1) + (hash(xi + 1, yi + 1) - hash(xi, yi + 1)) * u;
    top + (bottom - top) * v
}

/// `wallpaperReveal`: 0 in the middle, rising to 1 toward an ellipse that fits the screen.
fn reveal_at(x: f64, y: f64, width: f64, height: f64) -> f64 {
    let rx = x / (width * 0.5).max(1.0);
    let ry = y / (height * 0.5).max(1.0);
    let edge = (rx * rx + ry * ry).sqrt().min(1.0);
    smooth(((edge - 0.45) / 0.55).clamp(0.0, 1.0))
}

/// `staticTerms`: `(noise, phase, reveal)`, the parts of a point's density that never change.
fn static_terms(x: f64, y: f64, width: f64, height: f64) -> (f64, f64, f64) {
    let (sx, sy) = (x / 260.0, y / 260.0);
    let mut noise = 0.0;
    let mut amplitude = 0.5;
    let mut frequency = 1.0;
    for octave in 0..4 {
        let o = f64::from(octave);
        noise += amplitude * value_noise(sx * frequency + o * 17.3, sy * frequency - o * 9.1);
        amplitude *= 0.5;
        frequency *= 2.0;
    }
    let reveal = reveal_at(x, y, width, height);
    (noise, (x * 0.6 + y) / 140.0 + noise * 5.0, reveal)
}

/// `wallpaperDensity`: density in [0, 1] at a point in CSS pixels from the screen's centre.
/// Exact sines, not the table `Field` uses.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "ported with its tests; the painter uses `Field`")
)]
pub fn wallpaper_density(x: f64, y: f64, width: f64, height: f64, seconds: f64) -> f64 {
    let (noise, phase, reveal) = static_terms(x, y, width, height);
    let shift = seconds * DRIFT_RADIANS_PER_SECOND;
    let bands = 0.5 + 0.5 * (phase - shift).sin();
    ((noise * 0.55 + bands * 0.45 - 0.35) * 1.5).clamp(0.0, 1.0) * reveal
}

const SINE_STEPS: usize = 4096;
const SINE_SCALE: f64 = SINE_STEPS as f64 / std::f64::consts::TAU;

/// `BAND_TABLE`: 0.5 + 0.5 * sin over one turn.
fn band_table() -> &'static [f32] {
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..SINE_STEPS)
            .map(|i| (0.5 + 0.5 * (i as f64 / SINE_SCALE).sin()) as f32)
            .collect()
    })
}

/// `bandAt`.
fn band_at(table: &[f32], angle: f64) -> f64 {
    let turn = (angle * SINE_SCALE).floor() as i64;
    f64::from(table[turn.rem_euclid(SINE_STEPS as i64) as usize])
}

/// `WallpaperField`: a screen's cells with everything that does not move worked out once.
/// Cells in the cleared middle (or faded out) are left out entirely.
pub struct Field {
    pub cols: usize,
    pub rows: usize,
    /// Row-major indices of cells whose reveal is above zero.
    pub cells: Vec<u32>,
    /// Per listed cell, in the same order.
    pub noise: Vec<f32>,
    pub phase: Vec<f32>,
    pub reveal: Vec<f32>,
}

impl Field {
    /// `createWallpaperField`.
    pub fn new(width: f64, height: f64, cell_width: f64, cell_height: f64, fade: Fade) -> Self {
        let cols = (width / cell_width).ceil().max(0.0) as usize;
        let rows = (height / cell_height).ceil().max(0.0) as usize;
        let (cx, cy) = (width / 2.0, height / 2.0);
        let mut field = Self {
            cols,
            rows,
            cells: Vec::new(),
            noise: Vec::new(),
            phase: Vec::new(),
            reveal: Vec::new(),
        };
        for row in 0..rows {
            let y = row as f64 * cell_height + cell_height / 2.0 - cy;
            for col in 0..cols {
                let (noise, phase, mut reveal) = static_terms(
                    col as f64 * cell_width + cell_width / 2.0 - cx,
                    y,
                    width,
                    height,
                );
                // An open session has no title or composer to keep clear, only its fade.
                match fade {
                    Fade::Full => reveal = 1.0,
                    Fade::Session => reveal = fade.at(y + cy, height),
                    Fade::Bottom => reveal *= fade.at(y + cy, height),
                    Fade::None => {}
                }
                if reveal <= 0.0 {
                    continue;
                }
                field.cells.push((row * cols + col) as u32);
                field.noise.push(noise as f32);
                field.phase.push(phase as f32);
                field.reveal.push(reveal as f32);
            }
        }
        field
    }

    /// `fillWallpaper`: each listed cell's density at `seconds`.
    pub fn fill(&self, seconds: f64, out: &mut [f32]) {
        let shift = seconds * DRIFT_RADIANS_PER_SECOND;
        let table = band_table();
        for (i, slot) in out.iter_mut().enumerate().take(self.cells.len()) {
            let bands = band_at(table, f64::from(self.phase[i]) - shift);
            let value = (f64::from(self.noise[i]) * 0.55 + bands * 0.45 - 0.35) * 1.5;
            let reveal = f64::from(self.reveal[i]);
            *slot = if value <= 0.0 {
                0.0
            } else if value >= 1.0 {
                reveal as f32
            } else {
                (value * reveal) as f32
            };
        }
    }

    /// `fillWallpaperHeight`: the field height at `seconds`, before clamping and without the
    /// cleared middle. Roughly in [0.1, 0.9].
    pub fn fill_height(&self, seconds: f64, out: &mut [f32]) {
        let shift = seconds * DRIFT_RADIANS_PER_SECOND;
        let table = band_table();
        for (i, slot) in out.iter_mut().enumerate().take(self.cells.len()) {
            let bands = band_at(table, f64::from(self.phase[i]) - shift);
            *slot = (f64::from(self.noise[i]) * 0.55 + bands * 0.45) as f32;
        }
    }

    /// `fillWallpaperFlow`: the direction, in radians, a strand at each listed cell points.
    pub fn fill_flow(&self, seconds: f64, out: &mut [f32]) {
        let shift = seconds * DRIFT_RADIANS_PER_SECOND;
        let table = band_table();
        for (i, slot) in out.iter_mut().enumerate().take(self.cells.len()) {
            let bands = band_at(table, f64::from(self.phase[i]) - shift);
            *slot = (f64::from(self.noise[i]) * 4.0 * std::f64::consts::PI + (bands - 0.5) * 1.2)
                as f32;
        }
    }

    /// `fillPictureWallpaper`: density for a pattern that follows a picture; `tones` holds one
    /// value per listed cell (see [`picture_density`]), the field's bands drifting through it.
    pub fn fill_picture(&self, tones: &[f32], seconds: f64, out: &mut [f32]) {
        let shift = seconds * DRIFT_RADIANS_PER_SECOND;
        let table = band_table();
        for (i, slot) in out.iter_mut().enumerate().take(self.cells.len()) {
            let bands = band_at(table, f64::from(self.phase[i]) - shift);
            let value = f64::from(tones[i]) + (bands - 0.5) * PICTURE_DRIFT;
            let reveal = f64::from(self.reveal[i]);
            *slot = if value <= 0.0 {
                0.0
            } else if value >= 1.0 {
                reveal as f32
            } else {
                (value * reveal) as f32
            };
        }
    }
}

/// `WallpaperGrid`: one density per cell, row-major.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "ported with its tests; the painter uses `Field`")
)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub values: Vec<f32>,
}

/// `sampleWallpaper`: the density at each cell centre of a `width` x `height` screen.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "ported with its tests; the painter uses `Field`")
)]
pub fn sample_wallpaper(
    width: f64,
    height: f64,
    cell_width: f64,
    cell_height: f64,
    seconds: f64,
) -> Grid {
    let field = Field::new(width, height, cell_width, cell_height, Fade::None);
    let mut densities = vec![0.0; field.cells.len()];
    field.fill(seconds, &mut densities);
    let mut values = vec![0.0; field.cols * field.rows];
    for (i, &cell) in field.cells.iter().enumerate() {
        values[cell as usize] = densities[i];
    }
    Grid {
        cols: field.cols,
        rows: field.rows,
        values,
    }
}

/// `asciiIndex`: index into [`ASCII_RAMP`] for a density; 0 is an empty cell.
pub fn ascii_index(density: f32) -> usize {
    let len = ASCII_RAMP.len();
    ((f64::from(density) * len as f64).floor() as usize).min(len - 1)
}

/// `asciiFor`: the ASCII character for a density.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "ported with its tests; the painter uses `Field`")
)]
pub fn ascii_for(density: f32) -> char {
    char::from(ASCII_RAMP.as_bytes()[ascii_index(density)])
}

/// `pictureDensity`: how lit a picture's pixel is in the theme's ink. Light ink draws the
/// picture's bright parts, dark ink its dark parts; transparent pixels stay empty.
pub fn picture_density(r: u8, g: u8, b: u8, a: u8, ink_is_light: bool) -> f32 {
    let luminance = (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0;
    let tone = if ink_is_light {
        luminance
    } else {
        1.0 - luminance
    };
    (((tone - 0.08) / 0.84).clamp(0.0, 1.0) * (f64::from(a) / 255.0)) as f32
}

/// `wallpaperCanvasSize`: the size to draw a pattern at for a `width` x `height` area, rounded
/// up to an even number of cells so that, centred, a cell always sits on the middle. Pass the
/// result to [`PainterOptions`] and to [`paint_picture_backdrop`] (`Wallpaper::None` for the
/// backdrop, whose cell is 2 px).
pub fn wallpaper_canvas_size(wallpaper: Wallpaper, width: f64, height: f64) -> (f64, f64) {
    let (cw, ch) = wallpaper.cell();
    let even = |length: f64, step: f64| ((length / (2.0 * step)).ceil() * 2.0 * step).max(0.0);
    (even(width, cw), even(height, ch))
}

/// The scale the TS draws at: `min(2, devicePixelRatio || 1)`.
pub fn device_scale(device_pixel_ratio: f64) -> f64 {
    if device_pixel_ratio > 0.0 {
        device_pixel_ratio.min(2.0)
    } else {
        1.0
    }
}

/// `INK_ALPHA` keys that depend on the theme: `(light, dark)`.
fn ink_alpha(pair: (f64, f64), variant: Variant) -> f64 {
    match variant {
        Variant::Light => pair.0,
        Variant::Dark => pair.1,
    }
}

const ALPHA_DITHER: (f64, f64) = (0.055, 0.1);
const ALPHA_ASCII: (f64, f64) = (0.075, 0.13);
const ALPHA_HALFTONE: (f64, f64) = (0.065, 0.12);
const ALPHA_STRANDS: (f64, f64) = (0.11, 0.19);
const ALPHA_GRAIN: (f64, f64) = (0.05, 0.08);
const ALPHA_PHOTO: (f64, f64) = (0.3, 0.26);
const ALPHA_PICTURE_BASE: (f64, f64) = (0.2, 0.18);
const ALPHA_PICTURE_EFFECT: (f64, f64) = (0.3, 0.38);
const ALPHA_PICTURE_GRAIN: (f64, f64) = (0.18, 0.22);

/// RGBA8 output, row-major, **straight (non-premultiplied) alpha**.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Frame {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width: width as u32,
            height: height as u32,
            pixels: vec![0; width * height * 4],
        }
    }
}

/// A decoded picture: straight-alpha RGBA8, row-major.
#[derive(Clone, Copy)]
pub struct Picture<'a> {
    width: usize,
    height: usize,
    rgba: &'a [u8],
}

impl<'a> Picture<'a> {
    /// `None` when a side is zero or `rgba` is too short.
    pub fn new(width: u32, height: u32, rgba: &'a [u8]) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        (w > 0 && h > 0 && rgba.len() >= w * h * 4).then_some(Self {
            width: w,
            height: h,
            rgba,
        })
    }
}

/// `coverCrop`: the source rectangle of a picture that covers a `width` x `height` screen.
struct Crop {
    sx: f64,
    sy: f64,
    sw: f64,
    sh: f64,
}

fn cover_crop(picture: &Picture, width: f64, height: f64) -> Crop {
    let target = width / height;
    let (pw, ph) = (picture.width as f64, picture.height as f64);
    if pw / ph > target {
        let sw = ph * target;
        Crop {
            sx: (pw - sw) / 2.0,
            sy: 0.0,
            sw,
            sh: ph,
        }
    } else {
        let sh = pw / target;
        Crop {
            sx: 0.0,
            sy: (ph - sh) / 2.0,
            sw: pw,
            sh,
        }
    }
}

/// The crop drawn into `dw` x `dh` pixels, straight-alpha RGBA8 (`drawImage` with smoothing):
/// area average when shrinking, bilinear when enlarging.
fn resample(picture: &Picture, crop: &Crop, dw: usize, dh: usize) -> Vec<u8> {
    let mut out = vec![0u8; dw * dh * 4];
    if dw == 0 || dh == 0 {
        return out;
    }
    let (kx, ky) = (crop.sw / dw as f64, crop.sh / dh as f64);
    let (pw, ph) = (picture.width, picture.height);
    let px = picture.rgba;
    if kx <= 1.0 && ky <= 1.0 {
        for dy in 0..dh {
            let fy = (crop.sy + (dy as f64 + 0.5) * ky - 0.5).clamp(0.0, ph as f64 - 1.0);
            let (y0, ty) = (fy.floor() as usize, fy.fract());
            let y1 = (y0 + 1).min(ph - 1);
            for dx in 0..dw {
                let fx = (crop.sx + (dx as f64 + 0.5) * kx - 0.5).clamp(0.0, pw as f64 - 1.0);
                let (x0, tx) = (fx.floor() as usize, fx.fract());
                let x1 = (x0 + 1).min(pw - 1);
                let mut sum = [0.0f64; 3];
                let mut alpha = 0.0f64;
                for (yy, wy) in [(y0, 1.0 - ty), (y1, ty)] {
                    for (xx, wx) in [(x0, 1.0 - tx), (x1, tx)] {
                        let at = (yy * pw + xx) * 4;
                        let w = wx * wy;
                        let a = f64::from(px[at + 3]);
                        for c in 0..3 {
                            sum[c] += f64::from(px[at + c]) * a * w;
                        }
                        alpha += a * w;
                    }
                }
                store_average(&mut out[(dy * dw + dx) * 4..][..4], sum, alpha, 1.0);
            }
        }
        return out;
    }
    for dy in 0..dh {
        let y0 = crop.sy + dy as f64 * ky;
        let y1 = y0 + ky;
        let iy0 = y0.floor().max(0.0) as usize;
        let iy1 = (y1.ceil().max(0.0) as usize).min(ph);
        for dx in 0..dw {
            let x0 = crop.sx + dx as f64 * kx;
            let x1 = x0 + kx;
            let ix0 = x0.floor().max(0.0) as usize;
            let ix1 = (x1.ceil().max(0.0) as usize).min(pw);
            let mut sum = [0.0f64; 3];
            let (mut alpha, mut weight) = (0.0f64, 0.0f64);
            for iy in iy0..iy1 {
                let wy = (y1.min(iy as f64 + 1.0) - y0.max(iy as f64)).max(0.0);
                for ix in ix0..ix1 {
                    let wx = (x1.min(ix as f64 + 1.0) - x0.max(ix as f64)).max(0.0);
                    let w = wx * wy;
                    let at = (iy * pw + ix) * 4;
                    let a = f64::from(px[at + 3]);
                    for c in 0..3 {
                        sum[c] += f64::from(px[at + c]) * a * w;
                    }
                    alpha += a * w;
                    weight += w;
                }
            }
            if weight > 0.0 {
                store_average(&mut out[(dy * dw + dx) * 4..][..4], sum, alpha, weight);
            }
        }
    }
    out
}

/// Writes a premultiplied-weighted sum back as one straight-alpha pixel.
fn store_average(out: &mut [u8], sum: [f64; 3], alpha: f64, weight: f64) {
    if alpha <= 0.0 {
        return;
    }
    for c in 0..3 {
        out[c] = (sum[c] / alpha).round().clamp(0.0, 255.0) as u8;
    }
    out[3] = (alpha / weight).round().clamp(0.0, 255.0) as u8;
}

/// `CellColours` / `sampleColours`: the picture averaged down to one pixel per cell, cropped to
/// cover the screen. RGBA8 row-major: colour from the picture, alpha the picture's own.
struct CellColours {
    data: Vec<u8>,
}

fn sample_colours(
    picture: &Picture,
    width: f64,
    height: f64,
    cell_width: f64,
    cell_height: f64,
) -> Option<CellColours> {
    let cols = (width / cell_width).ceil() as usize;
    let rows = (height / cell_height).ceil() as usize;
    if cols == 0 || rows == 0 {
        return None;
    }
    let crop = cover_crop(picture, width, height);
    Some(CellColours {
        data: resample(picture, &crop, cols, rows),
    })
}

/// `paintPictureBackdrop`: the picture itself, cropped to cover the box, drawn at a faint alpha
/// (fainter `under_pattern`) and faded toward the bottom for `Bottom`/`Session`. Returns a
/// `ceil(width * scale)` x `ceil(height * scale)` straight-alpha frame; `None` for an empty box.
pub fn paint_picture_backdrop(
    width: f64,
    height: f64,
    scale: f64,
    picture: Picture,
    variant: Variant,
    under_pattern: bool,
    fade: Fade,
) -> Option<Frame> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let scale = device_scale(scale);
    let dw = (width * scale).ceil() as usize;
    let dh = (height * scale).ceil() as usize;
    let crop = cover_crop(&picture, width, height);
    let mut pixels = resample(&picture, &crop, dw, dh);
    let global = ink_alpha(
        if under_pattern {
            ALPHA_PICTURE_BASE
        } else {
            ALPHA_PHOTO
        },
        variant,
    );
    for y in 0..dh {
        // The gradient fades the canvas from its first stop to its second, linearly.
        let factor = global * fade.at(y as f64 + 0.5, dh as f64);
        for px in pixels[y * dw * 4..(y + 1) * dw * 4].chunks_exact_mut(4) {
            px[3] = (f64::from(px[3]) * factor).round() as u8;
        }
    }
    Some(Frame {
        width: dw as u32,
        height: dh as u32,
        pixels,
    })
}

/// Rounds like `Uint8ClampedArray`: to nearest, ties to even.
fn clamped_byte(value: f64) -> u8 {
    let v = value.clamp(0.0, 255.0);
    let floor = v.floor();
    let diff = v - floor;
    let up = diff > 0.5 || (diff == 0.5 && (floor as u32) % 2 == 1);
    (if up { floor + 1.0 } else { floor }) as u8
}

/// `Math.round` for non-negative values.
fn round_half_up(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// A pattern's cells and their density over time (`DensitySource`).
struct Source {
    field: Field,
    mode: Mode,
}

enum Mode {
    /// `fieldSource`.
    Density,
    /// `heightSource`: halftone's dot sizes follow the field's height, not its clamped density.
    Height,
    /// `pictureSource`: one tone per listed cell.
    Picture(Vec<f32>),
}

impl Source {
    fn fill(&self, seconds: f64, out: &mut [f32]) {
        match &self.mode {
            Mode::Density => self.field.fill(seconds, out),
            Mode::Height => {
                self.field.fill_height(seconds, out);
                for (slot, &reveal) in out.iter_mut().zip(&self.field.reveal) {
                    *slot = (((f64::from(*slot) - 0.25) / 0.55).clamp(0.0, 1.0) * f64::from(reveal))
                        as f32;
                }
            }
            Mode::Picture(tones) => self.field.fill_picture(tones, seconds, out),
        }
    }
}

/// `pictureSource`: the pattern's cells following a picture, plus the picture's colours.
fn picture_source(
    width: f64,
    height: f64,
    cell: (f64, f64),
    fade: Fade,
    picture: &Picture,
    ink_is_light: bool,
) -> Option<(Source, CellColours)> {
    let colours = sample_colours(picture, width, height, cell.0, cell.1)?;
    let field = Field::new(width, height, cell.0, cell.1, fade);
    let tones = field
        .cells
        .iter()
        .map(|&cell| {
            let at = cell as usize * 4;
            let d = &colours.data;
            picture_density(d[at], d[at + 1], d[at + 2], d[at + 3], ink_is_light)
        })
        .collect();
    Some((
        Source {
            field,
            mode: Mode::Picture(tones),
        },
        colours,
    ))
}

/// What to build a painter for: `PainterOptions`, minus the canvas.
pub struct PainterOptions<'a> {
    pub wallpaper: Wallpaper,
    /// Size in CSS pixels; use [`wallpaper_canvas_size`] for the window's area.
    pub width: f64,
    pub height: f64,
    /// Device scale (see [`device_scale`]); clamped to 1..=2 like the TS.
    pub scale: f64,
    /// The theme's ink (`surface.foreground`). Ignored for the picture-coloured patterns.
    pub ink: Rgb,
    pub variant: Variant,
    /// The decoded picture: the pattern takes its colours, and its shape for dither, ASCII and
    /// halftone.
    pub picture: Option<Picture<'a>>,
    pub fade: Fade,
}

/// One ASCII character to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AsciiCell {
    pub col: u32,
    pub row: u32,
    /// A non-space character from [`ASCII_RAMP`].
    pub ch: char,
    /// Ink opacity, 0..=1.
    pub alpha: f32,
    /// The ink, or the picture's colour at this cell.
    pub rgb: Rgb,
}

/// The ASCII pattern as text rows for the UI to draw. Cell `(col, row)` sits at CSS position
/// `(col * cell_width, row * cell_height)`. The TS draws each character with `fillText` in the
/// `--font-mono` family at [`ASCII_FONT_PX`] CSS pixels, `textAlign: center`,
/// `textBaseline: middle`, at the cell's centre. Empty (space) cells are not listed.
#[derive(Clone, Debug, Default)]
pub struct AsciiGrid {
    pub cell_width: f64,
    pub cell_height: f64,
    pub font_px: f64,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the view draws the listed cells")
    )]
    pub cols: u32,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the view draws the listed cells")
    )]
    pub rows: u32,
    pub cells: Vec<AsciiCell>,
}

/// What a painter drew.
pub enum Painted<'a> {
    Pixels(&'a Frame),
    Ascii(&'a AsciiGrid),
}

enum Kind {
    Dither {
        source: Source,
        thresholds: Vec<f32>,
        /// Per listed cell, in the picture's colours.
        colours: Option<Vec<Rgb>>,
        pixel: [u8; 4],
    },
    Ascii {
        source: Source,
        colours: Option<Vec<Rgb>>,
        ink: Rgb,
        alpha: f32,
    },
    Halftone {
        source: Source,
        /// Alpha masks per level; index 0 is empty.
        sprites: Vec<Vec<u8>>,
        sprite_size: (usize, usize),
        colours: Option<Vec<Rgb>>,
        ink: Rgb,
    },
    Strands {
        field: Field,
        centres: Vec<[f32; 2]>,
        groups: Vec<Group>,
        alpha: f64,
        coverage: Vec<u8>,
        touched: Vec<u32>,
        angles: Vec<f32>,
    },
    Grain {
        painted: bool,
        colours: Option<CellColours>,
        ink: Rgb,
        alpha: f64,
        fade: Fade,
    },
}

/// Strands that share an ink colour, by position in the field's cell list.
struct Group {
    ink: Rgb,
    members: Vec<u32>,
}

/// `WallpaperPainter`: built once for a pattern at one size and theme, then
/// [`paint`](Self::paint)ed whenever it should change.
pub struct WallpaperPainter {
    kind: Kind,
    scale: f64,
    frame: Frame,
    ascii: AsciiGrid,
    densities: Vec<f32>,
}

impl WallpaperPainter {
    /// `createWallpaperPainter`: `None` for `Wallpaper::None`, an empty size, or a pattern with
    /// no cells.
    pub fn new(options: PainterOptions) -> Option<Self> {
        let PainterOptions {
            wallpaper,
            width,
            height,
            variant,
            fade,
            ..
        } = options;
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let scale = device_scale(options.scale);
        let picture = options.picture;
        // With a picture, patterns are drawn in white at the picture's strength and coloured
        // from it.
        let ink = if picture.is_some() {
            [255, 255, 255]
        } else {
            options.ink
        };
        let alpha_of = |pattern: (f64, f64)| {
            ink_alpha(
                if picture.is_some() {
                    ALPHA_PICTURE_EFFECT
                } else {
                    pattern
                },
                variant,
            )
        };
        let ink_is_light = variant == Variant::Dark;
        let shaped = |cell: (f64, f64)| {
            picture
                .filter(|_| wallpaper.follows_picture_shape())
                .and_then(|p| picture_source(width, height, cell, fade, &p, ink_is_light))
        };
        let field_source = |cell: (f64, f64)| Source {
            field: Field::new(width, height, cell.0, cell.1, fade),
            mode: Mode::Density,
        };
        // Per listed cell, the picture's colour there.
        let listed = |source: &Source, colours: &CellColours| -> Vec<Rgb> {
            source
                .field
                .cells
                .iter()
                .map(|&c| {
                    let at = c as usize * 4;
                    [colours.data[at], colours.data[at + 1], colours.data[at + 2]]
                })
                .collect()
        };
        let mut painter = Self {
            kind: Kind::Grain {
                painted: false,
                colours: None,
                ink,
                alpha: 0.0,
                fade,
            },
            scale,
            frame: Frame::default(),
            ascii: AsciiGrid::default(),
            densities: Vec::new(),
        };
        match wallpaper {
            Wallpaper::None => return None,
            Wallpaper::Dither => {
                let cell = wallpaper.cell();
                let (source, colours) = match shaped(cell) {
                    Some((s, c)) => {
                        let listed = listed(&s, &c);
                        (s, Some(listed))
                    }
                    None => (field_source(cell), None),
                };
                let (cols, rows) = (source.field.cols, source.field.rows);
                if cols == 0 || rows == 0 {
                    return None;
                }
                let alpha = clamped_byte(alpha_of(ALPHA_DITHER) * 255.0);
                let thresholds = source
                    .field
                    .cells
                    .iter()
                    .map(|&c| bayer_threshold(c as usize % cols, c as usize / cols))
                    .collect();
                painter.frame = Frame::new(cols, rows);
                painter.kind = Kind::Dither {
                    source,
                    thresholds,
                    colours,
                    pixel: [ink[0], ink[1], ink[2], alpha],
                };
            }
            Wallpaper::Ascii => {
                let cell = wallpaper.cell();
                let (source, colours) = match shaped(cell) {
                    Some((s, c)) => {
                        let listed = listed(&s, &c);
                        (s, Some(listed))
                    }
                    None => (field_source(cell), None),
                };
                painter.ascii = AsciiGrid {
                    cell_width: cell.0,
                    cell_height: cell.1,
                    font_px: ASCII_FONT_PX,
                    cols: source.field.cols as u32,
                    rows: source.field.rows as u32,
                    cells: Vec::new(),
                };
                painter.kind = Kind::Ascii {
                    source,
                    colours,
                    ink,
                    alpha: alpha_of(ALPHA_ASCII) as f32,
                };
            }
            Wallpaper::Halftone => {
                let cell = wallpaper.cell();
                let (source, colours) = match shaped(cell) {
                    Some((s, c)) => {
                        let listed = listed(&s, &c);
                        (s, Some(listed))
                    }
                    None => (
                        Source {
                            field: Field::new(width, height, cell.0, cell.1, fade),
                            mode: Mode::Height,
                        },
                        None,
                    ),
                };
                let size = (
                    (cell.0 * scale).ceil() as usize,
                    (cell.1 * scale).ceil() as usize,
                );
                let alpha = alpha_of(ALPHA_HALFTONE);
                let sprites = (0..=HALFTONE_LEVELS)
                    .map(|level| dot_sprite(level, size, alpha))
                    .collect();
                painter.frame = Frame::new(
                    (width * scale).ceil() as usize,
                    (height * scale).ceil() as usize,
                );
                painter.kind = Kind::Halftone {
                    source,
                    sprites,
                    sprite_size: size,
                    colours,
                    ink,
                };
            }
            Wallpaper::Strands => {
                let cell = wallpaper.cell();
                let field = Field::new(width, height, cell.0, cell.1, fade);
                let (fw, fh) = (
                    (width * scale).ceil() as usize,
                    (height * scale).ceil() as usize,
                );
                let centres = field
                    .cells
                    .iter()
                    .map(|&c| {
                        let (col, row) = (c as usize % field.cols, c as usize / field.cols);
                        [
                            ((col as f64 + 0.5) * cell.0 * scale) as f32,
                            ((row as f64 + 0.5) * cell.1 * scale) as f32,
                        ]
                    })
                    .collect();
                // The strands' ink is the theme's, even with a picture, which only recolours.
                let groups =
                    match picture.and_then(|p| sample_colours(&p, width, height, cell.0, cell.1)) {
                        Some(colours) => group_by_colour(&field.cells, &colours.data),
                        None => vec![Group {
                            ink: options.ink,
                            members: (0..field.cells.len() as u32).collect(),
                        }],
                    };
                let alpha = if picture.is_some() {
                    1.0
                } else {
                    ink_alpha(ALPHA_STRANDS, variant)
                };
                let count = field.cells.len();
                painter.frame = Frame::new(fw, fh);
                painter.kind = Kind::Strands {
                    field,
                    centres,
                    groups,
                    alpha,
                    coverage: vec![0; fw * fh],
                    touched: Vec::new(),
                    angles: vec![0.0; count],
                };
            }
            Wallpaper::Grain => {
                // One pixel per CSS pixel; drawn once and never moves.
                let (gw, gh) = (
                    round_half_up(width) as usize,
                    round_half_up(height) as usize,
                );
                if gw == 0 || gh == 0 {
                    return None;
                }
                let colours =
                    picture.and_then(|p| sample_colours(&p, gw as f64, gh as f64, 1.0, 1.0));
                painter.frame = Frame::new(gw, gh);
                painter.kind = Kind::Grain {
                    painted: false,
                    colours,
                    ink,
                    alpha: if picture.is_some() {
                        ink_alpha(ALPHA_PICTURE_GRAIN, variant)
                    } else {
                        ink_alpha(ALPHA_GRAIN, variant)
                    },
                    fade,
                };
            }
        }
        if let Kind::Dither { source, .. }
        | Kind::Ascii { source, .. }
        | Kind::Halftone { source, .. } = &painter.kind
        {
            painter.densities = vec![0.0; source.field.cells.len()];
        }
        if let Kind::Strands { field, .. } = &painter.kind {
            painter.densities = vec![0.0; field.cells.len()];
        }
        Some(painter)
    }

    /// `draw`: paints the frame at `seconds` and returns it, reusing the painter's buffers.
    ///
    /// The frame's size in pixels, which the TS stretches over the canvas' CSS size:
    /// * dither: one pixel per 3 px cell (`ceil(width / 3)` x `ceil(height / 3)`), pixelated;
    /// * halftone and strands: `ceil(width * scale)` x `ceil(height * scale)`;
    /// * grain: `round(width)` x `round(height)`, pixelated, painted on the first call only.
    ///
    /// ASCII returns an [`AsciiGrid`] instead.
    pub fn paint(&mut self, seconds: f64) -> Painted<'_> {
        let Self {
            kind,
            scale,
            frame,
            ascii,
            densities,
        } = self;
        match kind {
            Kind::Dither {
                source,
                thresholds,
                colours,
                pixel,
            } => {
                source.fill(seconds, densities);
                frame.pixels.fill(0);
                let cells = &source.field.cells;
                for i in 0..densities.len() {
                    if densities[i] > thresholds[i] {
                        let at = cells[i] as usize * 4;
                        let [r, g, b, a] = *pixel;
                        let rgb = colours.as_ref().map_or([r, g, b], |c| c[i]);
                        frame.pixels[at..at + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
                    }
                }
                Painted::Pixels(frame)
            }
            Kind::Ascii {
                source,
                colours,
                ink,
                alpha,
            } => {
                source.fill(seconds, densities);
                ascii.cells.clear();
                let cols = source.field.cols;
                for (i, &density) in densities.iter().enumerate() {
                    let index = ascii_index(density);
                    if index == 0 {
                        continue;
                    }
                    let at = source.field.cells[i] as usize;
                    ascii.cells.push(AsciiCell {
                        col: (at % cols) as u32,
                        row: (at / cols) as u32,
                        ch: char::from(ASCII_RAMP.as_bytes()[index]),
                        alpha: *alpha,
                        rgb: colours.as_ref().map_or(*ink, |c| c[i]),
                    });
                }
                Painted::Ascii(ascii)
            }
            Kind::Halftone {
                source,
                sprites,
                sprite_size,
                colours,
                ink,
            } => {
                source.fill(seconds, densities);
                frame.pixels.fill(0);
                let (fw, fh) = (frame.width as usize, frame.height as usize);
                let (cw, ch) = *sprite_size;
                let cols = source.field.cols;
                for (i, &density) in densities.iter().enumerate() {
                    let level = (round_half_up(f64::from(density) * HALFTONE_LEVELS as f64)
                        as usize)
                        .min(HALFTONE_LEVELS);
                    if level == 0 {
                        continue;
                    }
                    let at = source.field.cells[i] as usize;
                    let x = round_half_up((at % cols) as f64 * HALFTONE_CELL_PX * *scale) as usize;
                    let y = round_half_up((at / cols) as f64 * HALFTONE_CELL_PX * *scale) as usize;
                    let rgb = colours.as_ref().map_or(*ink, |c| c[i]);
                    let sprite = &sprites[level];
                    for sy in 0..ch.min(fh.saturating_sub(y)) {
                        for sx in 0..cw.min(fw.saturating_sub(x)) {
                            let a = sprite[sy * cw + sx];
                            if a != 0 {
                                let o = ((y + sy) * fw + x + sx) * 4;
                                frame.pixels[o..o + 4]
                                    .copy_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
                            }
                        }
                    }
                }
                Painted::Pixels(frame)
            }
            Kind::Strands {
                field,
                centres,
                groups,
                alpha,
                coverage,
                touched,
                angles,
            } => {
                field.fill(seconds, densities);
                field.fill_flow(seconds, angles);
                frame.pixels.fill(0);
                // Three weights of ink, so a frame is three strokes rather than one per strand.
                const WEIGHTS: [f64; 3] = [0.45, 0.72, 1.0];
                let (fw, fh) = (frame.width as usize, frame.height as usize);
                let half_width = *scale / 2.0;
                for group in groups.iter() {
                    for (w, weight) in WEIGHTS.iter().enumerate() {
                        let low = w as f64 / WEIGHTS.len() as f64;
                        let high = (w + 1) as f64 / WEIGHTS.len() as f64;
                        for &member in &group.members {
                            let i = member as usize;
                            let density = f64::from(densities[i]);
                            if density < 0.04 || density <= low || density > high {
                                continue;
                            }
                            let half = STRAND_CELL_PX * *scale * (0.2 + 0.4 * density);
                            let angle = f64::from(angles[i]);
                            let (dx, dy) = (angle.cos() * half, angle.sin() * half);
                            let (cx, cy) = (f64::from(centres[i][0]), f64::from(centres[i][1]));
                            stroke_capsule(
                                coverage,
                                touched,
                                (fw, fh),
                                [cx - dx, cy - dy, cx + dx, cy + dy],
                                half_width,
                            );
                        }
                        if touched.is_empty() {
                            continue;
                        }
                        let sa = (*alpha * weight) as f32;
                        for &p in touched.iter() {
                            let p = p as usize;
                            let c = f32::from(coverage[p]) / 255.0;
                            blend(&mut frame.pixels[p * 4..p * 4 + 4], group.ink, sa * c);
                            coverage[p] = 0;
                        }
                        touched.clear();
                    }
                }
                Painted::Pixels(frame)
            }
            Kind::Grain {
                painted,
                colours,
                ink,
                alpha,
                fade,
            } => {
                if !*painted {
                    *painted = true;
                    paint_grain(frame, colours.as_ref(), *ink, *alpha, *fade);
                }
                Painted::Pixels(frame)
            }
        }
    }
}

/// One halftone dot at `level` (area, not radius, follows level) as an alpha mask, from 4x4
/// supersampling of the arc `fillText`-style canvas draws.
fn dot_sprite(level: usize, size: (usize, usize), alpha: f64) -> Vec<u8> {
    let (w, h) = size;
    let mut mask = vec![0u8; w * h];
    if level == 0 {
        return mask;
    }
    let radius = (level as f64 / HALFTONE_LEVELS as f64).sqrt() * (w.min(h) as f64 / 2.0) * 0.92;
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    const SAMPLES: usize = 4;
    for y in 0..h {
        for x in 0..w {
            let mut inside = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = x as f64 + (sx as f64 + 0.5) / SAMPLES as f64 - cx;
                    let py = y as f64 + (sy as f64 + 0.5) / SAMPLES as f64 - cy;
                    if px * px + py * py <= radius * radius {
                        inside += 1;
                    }
                }
            }
            let coverage = f64::from(inside) / (SAMPLES * SAMPLES) as f64;
            mask[y * w + x] = (alpha * 255.0 * coverage).round() as u8;
        }
    }
    mask
}

/// Adds a round-capped line to a coverage mask (max-combined, so strokes of one path union),
/// recording the pixels it touched first.
fn stroke_capsule(
    coverage: &mut [u8],
    touched: &mut Vec<u32>,
    (fw, fh): (usize, usize),
    [x0, y0, x1, y1]: [f64; 4],
    half_width: f64,
) {
    let reach = half_width + 1.0;
    let min_x = (x0.min(x1) - reach).floor().max(0.0) as usize;
    let max_x = ((x0.max(x1) + reach).ceil().max(0.0) as usize).min(fw);
    let min_y = (y0.min(y1) - reach).floor().max(0.0) as usize;
    let max_y = ((y0.max(y1) + reach).ceil().max(0.0) as usize).min(fh);
    let (sx, sy) = (x1 - x0, y1 - y0);
    let len2 = sx * sx + sy * sy;
    let outer2 = (half_width + 0.5) * (half_width + 0.5);
    for y in min_y..max_y {
        for x in min_x..max_x {
            let (px, py) = (x as f64 + 0.5 - x0, y as f64 + 0.5 - y0);
            let t = if len2 > 0.0 {
                ((px * sx + py * sy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (dx, dy) = (px - sx * t, py - sy * t);
            let d2 = dx * dx + dy * dy;
            if d2 >= outer2 {
                continue;
            }
            let c = (half_width + 0.5 - d2.sqrt()).clamp(0.0, 1.0);
            let c = (c * 255.0).round() as u8;
            if c == 0 {
                continue;
            }
            let p = y * fw + x;
            if coverage[p] == 0 {
                touched.push(p as u32);
            }
            coverage[p] = coverage[p].max(c);
        }
    }
}

/// Source-over of `rgb` at opacity `sa` onto one straight-alpha pixel.
fn blend(px: &mut [u8], rgb: Rgb, sa: f32) {
    let da = f32::from(px[3]) / 255.0;
    let out = sa + da * (1.0 - sa);
    if out <= 0.0 {
        return;
    }
    for c in 0..3 {
        let v = (f32::from(rgb[c]) * sa + f32::from(px[c]) * da * (1.0 - sa)) / out;
        px[c] = v.round().clamp(0.0, 255.0) as u8;
    }
    px[3] = (out * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// `groupByColour`: the listed cells grouped by colour, rounded to a few levels a channel.
fn group_by_colour(cells: &[u32], data: &[u8]) -> Vec<Group> {
    let step = 255.0 / f64::from(STRAND_COLOUR_LEVELS - 1);
    let level = |value: u8| (f64::from(value) / step).round() as u32;
    let mut by_key: HashMap<u32, usize> = HashMap::new();
    let mut groups: Vec<(u32, Vec<u32>)> = Vec::new();
    for (i, &cell) in cells.iter().enumerate() {
        let at = cell as usize * 4;
        let key = (level(data[at]) * STRAND_COLOUR_LEVELS + level(data[at + 1]))
            * STRAND_COLOUR_LEVELS
            + level(data[at + 2]);
        let slot = *by_key.entry(key).or_insert_with(|| {
            groups.push((key, Vec::new()));
            groups.len() - 1
        });
        groups[slot].1.push(i as u32);
    }
    groups
        .into_iter()
        .map(|(key, members)| {
            let n = STRAND_COLOUR_LEVELS;
            let channel = |v: u32| round_half_up(f64::from(v) * step) as u8;
            Group {
                ink: [
                    channel(key / (n * n)),
                    channel(key / n % n),
                    channel(key % n),
                ],
                members,
            }
        })
        .collect()
}

/// The grain pattern, drawn once: one speck per hashed pixel above 0.55, heavier toward the
/// corners (all of it for `Fade::Full`), faded toward the bottom.
fn paint_grain(frame: &mut Frame, colours: Option<&CellColours>, ink: Rgb, alpha: f64, fade: Fade) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    frame.pixels.fill(0);
    let (half_w, half_h) = (w as f64 / 2.0, h as f64 / 2.0);
    for y in 0..h {
        let fade_at = fade.at(y as f64, h as f64);
        if fade_at <= 0.0 {
            break;
        }
        let ry = (y as f64 - half_h) / half_h;
        for x in 0..w {
            let grain = grain_at(x as i32, y as i32);
            if grain < 0.55 {
                continue;
            }
            let rx = (x as f64 - half_w) / half_w;
            let edge = if fade == Fade::Full {
                1.0
            } else {
                (rx * rx + ry * ry).sqrt().min(1.0)
            };
            let at = (y * w + x) * 4;
            let rgb = colours.map_or(ink, |c| [c.data[at], c.data[at + 1], c.data[at + 2]]);
            let a = 255.0 * alpha * ((grain - 0.55) / 0.45) * (0.3 + 0.7 * edge * edge) * fade_at;
            frame.pixels[at..at + 4].copy_from_slice(&[
                rgb[0],
                rgb[1],
                rgb[2],
                round_half_up(a) as u8,
            ]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALLPAPERS: [&str; 6] = ["none", "dither", "ascii", "halftone", "strands", "grain"];

    fn options(wallpaper: Wallpaper, width: f64, height: f64) -> PainterOptions<'static> {
        PainterOptions {
            wallpaper,
            width,
            height,
            scale: 1.0,
            ink: [20, 20, 24],
            variant: Variant::Light,
            picture: None,
            fade: Fade::None,
        }
    }

    #[test]
    fn accepts_only_the_known_wallpapers() {
        assert!(
            WALLPAPERS
                .iter()
                .all(|w| Wallpaper::from_setting(w).is_some())
        );
        assert_eq!(Wallpaper::from_setting("image"), None);
        assert_eq!(Wallpaper::from_setting("stars"), None);
        assert_eq!(Wallpaper::from_setting("contours"), None);
        assert_eq!(Wallpaper::from_setting(""), None);
    }

    #[test]
    fn only_patterns_move_and_grain_holds_still() {
        for w in ["dither", "ascii", "halftone", "strands"] {
            assert!(Wallpaper::from_setting(w).unwrap().can_move());
        }
        assert!(!Wallpaper::None.can_move());
        assert!(!Wallpaper::Grain.can_move());
        assert!(Wallpaper::Dither.is_pixelated() && Wallpaper::Grain.is_pixelated());
        assert!(!Wallpaper::Halftone.is_pixelated());
    }

    #[test]
    fn bayer_thresholds_cover_zero_to_one_once_each() {
        let mut values = Vec::new();
        for row in 0..8 {
            for col in 0..8 {
                values.push(bayer_threshold(col, row));
            }
        }
        values.sort_by(f32::total_cmp);
        values.dedup();
        assert_eq!(values.len(), 64);
        assert!(values[0] > 0.0 && values[63] < 1.0);
        assert_eq!(bayer_threshold(9, 17), bayer_threshold(1, 1));
    }

    #[test]
    fn empty_in_the_middle() {
        assert_eq!(wallpaper_density(0.0, 0.0, 1200.0, 800.0, 0.0), 0.0);
        assert_eq!(wallpaper_density(100.0, -60.0, 1200.0, 800.0, 0.0), 0.0);
    }

    #[test]
    fn stays_in_range_and_draws_something_toward_the_edges() {
        let grid = sample_wallpaper(1200.0, 800.0, 8.0, 8.0, 0.0);
        assert_eq!((grid.cols, grid.rows), (150, 100));
        let mut lit = 0;
        for &v in &grid.values {
            assert!((0.0..=1.0).contains(&v));
            if v > 0.2 {
                lit += 1;
            }
        }
        assert!(f64::from(lit) > grid.values.len() as f64 * 0.05);
    }

    #[test]
    fn draws_the_same_picture_every_time() {
        let a = sample_wallpaper(300.0, 200.0, 7.0, 13.0, 0.0);
        let b = sample_wallpaper(300.0, 200.0, 7.0, 13.0, 0.0);
        assert_eq!(a.values, b.values);
    }

    #[test]
    fn drifts_over_time_but_keeps_the_middle_empty() {
        let still = sample_wallpaper(1200.0, 800.0, 8.0, 8.0, 0.0);
        let later = sample_wallpaper(1200.0, 800.0, 8.0, 8.0, 5.0);
        assert_ne!(later.values, still.values);
        assert_eq!(later.values[50 * 150 + 75], 0.0);
        let cycled = sample_wallpaper(1200.0, 800.0, 8.0, 8.0, 60.0);
        let drift = still
            .values
            .iter()
            .zip(&cycled.values)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(drift < 0.01);
    }

    #[test]
    fn a_field_lists_only_cells_that_can_show_ink() {
        let field = Field::new(1200.0, 800.0, 8.0, 8.0, Fade::None);
        assert!(!field.cells.is_empty());
        assert!(field.cells.len() < field.cols * field.rows);
        let mut out = vec![0.0; field.cells.len()];
        field.fill(0.0, &mut out);
        for (i, &cell) in field.cells.iter().enumerate() {
            let x = (cell as usize % field.cols) as f64 * 8.0 + 4.0 - 600.0;
            let y = (cell as usize / field.cols) as f64 * 8.0 + 4.0 - 400.0;
            assert!((f64::from(out[i]) - wallpaper_density(x, y, 1200.0, 800.0, 0.0)).abs() < 0.01);
        }
    }

    #[test]
    fn the_field_height_keeps_varying_where_the_density_is_solid() {
        let field = Field::new(1600.0, 1000.0, 8.0, 8.0, Fade::None);
        let mut heights = vec![0.0; field.cells.len()];
        field.fill_height(0.0, &mut heights);
        let max = heights.iter().copied().fold(f32::MIN, f32::max);
        let min = heights.iter().copied().fold(f32::MAX, f32::min);
        assert!(max - min > 0.4);
    }

    #[test]
    fn a_faded_field_empties_the_bottom_and_keeps_the_top() {
        assert_eq!(Fade::Bottom.at(0.0, 1000.0), 1.0);
        assert_eq!(Fade::Bottom.at(450.0, 1000.0), 1.0);
        assert!((Fade::Bottom.at(615.0, 1000.0) - 0.5).abs() < 1e-9);
        assert_eq!(Fade::Bottom.at(780.0, 1000.0), 0.0);
        assert_eq!(Fade::Session.at(100.0, 1000.0), 1.0);
        assert_eq!(Fade::Session.at(550.0, 1000.0), 0.0);
        assert_eq!(Fade::None.at(990.0, 1000.0), 1.0);
        assert_eq!(Fade::Full.at(990.0, 1000.0), 1.0);
        let plain = Field::new(1600.0, 1000.0, 8.0, 8.0, Fade::None);
        let faded = Field::new(1600.0, 1000.0, 8.0, 8.0, Fade::Bottom);
        let last_row = |f: &Field| *f.cells.last().unwrap() as usize / f.cols;
        assert_eq!(last_row(&plain), plain.rows - 1);
        assert!(last_row(&faded) * 8 < 780);
        assert_eq!(faded.reveal[0], plain.reveal[0]);
    }

    #[test]
    fn dither_ascii_and_halftone_follow_a_picture_drifting_through_it() {
        for w in [Wallpaper::Dither, Wallpaper::Ascii, Wallpaper::Halftone] {
            assert!(w.follows_picture_shape());
        }
        assert!(!Wallpaper::Strands.follows_picture_shape());
        assert!(!Wallpaper::Grain.follows_picture_shape());
        let field = Field::new(1200.0, 800.0, 8.0, 8.0, Fade::None);
        let n = field.cells.len();
        let mut out = vec![0.0; n];
        field.fill_picture(&vec![0.0; n], 0.0, &mut out);
        assert!(out.iter().copied().fold(f32::MIN, f32::max) <= 0.2 + 1e-6);
        field.fill_picture(&vec![1.0; n], 0.0, &mut out);
        let corner = out
            .iter()
            .zip(&field.reveal)
            .filter(|(_, r)| **r == 1.0)
            .map(|(v, _)| *v)
            .fold(0.0f32, f32::max);
        assert_eq!(corner, 1.0);
        let mid = vec![0.5; n];
        let mut later = vec![0.0; n];
        field.fill_picture(&mid, 0.0, &mut out);
        field.fill_picture(&mid, 5.0, &mut later);
        assert_ne!(later, out);
    }

    #[test]
    fn draws_a_picture_the_right_way_round_for_the_ink() {
        assert_eq!(picture_density(255, 255, 255, 255, true), 1.0);
        assert_eq!(picture_density(0, 0, 0, 255, true), 0.0);
        assert_eq!(picture_density(0, 0, 0, 255, false), 1.0);
        assert_eq!(picture_density(255, 255, 255, 255, false), 0.0);
        assert_eq!(picture_density(255, 255, 255, 0, true), 0.0);
    }

    #[test]
    fn maps_density_onto_the_character_ramp() {
        assert_eq!(ascii_for(0.0), ' ');
        assert_eq!(ascii_for(1.0), '@');
    }

    #[test]
    fn the_canvas_is_an_even_number_of_cells() {
        assert_eq!(
            wallpaper_canvas_size(Wallpaper::Dither, 1440.0, 900.0),
            (1440.0, 900.0)
        );
        assert_eq!(
            wallpaper_canvas_size(Wallpaper::Ascii, 1000.0, 700.0),
            (1008.0, 702.0)
        );
        assert_eq!(
            wallpaper_canvas_size(Wallpaper::None, 101.0, 99.0),
            (104.0, 100.0)
        );
    }

    #[test]
    fn hash_matches_the_ts_arithmetic() {
        // Math.imul(0, ..) ^ Math.imul(0, ..) is 0, which hashes to 0.
        assert_eq!(hash(0, 0), 0.0);
        let v = hash(3, 7);
        assert!((0.0..=1.0).contains(&v));
        assert_eq!(v, hash(3, 7));
        assert_ne!(hash(3, 7), hash(7, 3));
    }

    fn painted_pixels(painter: &mut WallpaperPainter, seconds: f64) -> Frame {
        match painter.paint(seconds) {
            Painted::Pixels(frame) => frame.clone(),
            Painted::Ascii(_) => panic!("expected pixels"),
        }
    }

    #[test]
    fn every_pattern_paints_something_and_keeps_the_middle_clear() {
        for w in [
            Wallpaper::Dither,
            Wallpaper::Halftone,
            Wallpaper::Strands,
            Wallpaper::Grain,
        ] {
            let (cw, ch) = wallpaper_canvas_size(w, 600.0, 400.0);
            let mut painter = WallpaperPainter::new(options(w, cw, ch)).unwrap();
            let frame = painted_pixels(&mut painter, 0.0);
            assert!(
                frame.pixels.chunks_exact(4).any(|p| p[3] > 0),
                "{w:?} drew nothing"
            );
            if w != Wallpaper::Grain {
                let (mx, my) = (frame.width / 2, frame.height / 2);
                let at = ((my * frame.width + mx) * 4 + 3) as usize;
                assert_eq!(frame.pixels[at], 0, "{w:?} middle is not clear");
            }
        }
        assert!(WallpaperPainter::new(options(Wallpaper::None, 600.0, 400.0)).is_none());
        assert!(WallpaperPainter::new(options(Wallpaper::Dither, 0.0, 400.0)).is_none());
    }

    #[test]
    fn frame_sizes_follow_the_pattern() {
        let mut o = options(Wallpaper::Dither, 600.0, 402.0);
        o.scale = 2.0;
        let mut p = WallpaperPainter::new(o).unwrap();
        let f = painted_pixels(&mut p, 0.0);
        assert_eq!((f.width, f.height), (200, 134));
        let mut o = options(Wallpaper::Halftone, 600.0, 400.0);
        o.scale = 2.0;
        let mut p = WallpaperPainter::new(o).unwrap();
        let f = painted_pixels(&mut p, 0.0);
        assert_eq!((f.width, f.height), (1200, 800));
        let mut p = WallpaperPainter::new(options(Wallpaper::Grain, 600.4, 400.6)).unwrap();
        let f = painted_pixels(&mut p, 0.0);
        assert_eq!((f.width, f.height), (600, 401));
    }

    #[test]
    fn moving_patterns_change_and_grain_does_not() {
        for w in [Wallpaper::Dither, Wallpaper::Halftone, Wallpaper::Strands] {
            let (cw, ch) = wallpaper_canvas_size(w, 600.0, 400.0);
            let mut painter = WallpaperPainter::new(options(w, cw, ch)).unwrap();
            let a = painted_pixels(&mut painter, 0.0);
            let b = painted_pixels(&mut painter, 10.0);
            assert_ne!(a.pixels, b.pixels, "{w:?} did not move");
            let again = painted_pixels(&mut painter, 0.0);
            assert_eq!(a.pixels, again.pixels, "{w:?} is not deterministic");
        }
        let mut grain = WallpaperPainter::new(options(Wallpaper::Grain, 300.0, 200.0)).unwrap();
        let a = painted_pixels(&mut grain, 0.0);
        let b = painted_pixels(&mut grain, 10.0);
        assert_eq!(a.pixels, b.pixels);
    }

    #[test]
    fn ascii_lists_cells_from_the_ramp() {
        let (cw, ch) = wallpaper_canvas_size(Wallpaper::Ascii, 600.0, 400.0);
        let mut painter = WallpaperPainter::new(options(Wallpaper::Ascii, cw, ch)).unwrap();
        let Painted::Ascii(grid) = painter.paint(0.0) else {
            panic!("expected ascii");
        };
        assert_eq!((grid.cell_width, grid.cell_height), (7.0, 13.0));
        assert!(!grid.cells.is_empty());
        for cell in &grid.cells {
            assert!(ASCII_RAMP[1..].contains(cell.ch));
            assert!(cell.col < grid.cols && cell.row < grid.rows);
            assert_eq!(cell.rgb, [20, 20, 24]);
            assert_eq!(cell.alpha, 0.075);
        }
    }

    #[test]
    fn a_session_fade_keeps_ink_to_the_top() {
        let mut o = options(Wallpaper::Dither, 600.0, 402.0);
        o.fade = Fade::Session;
        let mut p = WallpaperPainter::new(o).unwrap();
        let f = painted_pixels(&mut p, 0.0);
        let bottom_half = &f.pixels[(f.height as usize * 6 / 10) * f.width as usize * 4..];
        assert!(bottom_half.chunks_exact(4).all(|px| px[3] == 0));
        assert!(f.pixels.chunks_exact(4).any(|px| px[3] > 0));
    }

    fn gradient_picture(w: usize, h: usize) -> Vec<u8> {
        let mut data = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                data.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, 128, 255]);
            }
        }
        data
    }

    #[test]
    fn a_picture_colours_the_patterns_and_backdrop() {
        let data = gradient_picture(64, 48);
        let picture = Picture::new(64, 48, &data).unwrap();
        assert!(Picture::new(64, 48, &data[..10]).is_none());
        for w in [
            Wallpaper::Dither,
            Wallpaper::Halftone,
            Wallpaper::Strands,
            Wallpaper::Grain,
        ] {
            let (cw, ch) = wallpaper_canvas_size(w, 600.0, 400.0);
            let mut o = options(w, cw, ch);
            o.picture = Some(picture);
            let mut painter = WallpaperPainter::new(o).unwrap();
            let f = painted_pixels(&mut painter, 0.0);
            let lit: Vec<&[u8]> = f.pixels.chunks_exact(4).filter(|p| p[3] > 0).collect();
            assert!(!lit.is_empty(), "{w:?} drew nothing over a picture");
            assert!(
                lit.iter().any(|p| p[..3] != [20, 20, 24]),
                "{w:?} kept the plain ink"
            );
        }
        let mut o = options(Wallpaper::Ascii, 602.0, 402.0);
        o.picture = Some(picture);
        let mut painter = WallpaperPainter::new(o).unwrap();
        let Painted::Ascii(grid) = painter.paint(0.0) else {
            panic!("expected ascii");
        };
        assert!(grid.cells.iter().any(|c| c.rgb != [255, 255, 255]));
        let backdrop = paint_picture_backdrop(
            300.0,
            200.0,
            1.0,
            picture,
            Variant::Light,
            false,
            Fade::Bottom,
        )
        .unwrap();
        assert_eq!((backdrop.width, backdrop.height), (300, 200));
        // Top row at the photo's strength, bottom row faded out.
        assert_eq!(backdrop.pixels[3], (0.3f64 * 255.0).round() as u8);
        assert_eq!(backdrop.pixels[(199 * 300) * 4 + 3], 0);
    }

    #[test]
    fn a_cover_crop_is_centred() {
        let data = gradient_picture(40, 10);
        let picture = Picture::new(40, 10, &data).unwrap();
        let crop = cover_crop(&picture, 10.0, 10.0);
        assert_eq!(
            (crop.sx, crop.sy, crop.sw, crop.sh),
            (15.0, 0.0, 10.0, 10.0)
        );
    }

    #[test]
    fn rounds_alpha_like_a_clamped_array() {
        assert_eq!(clamped_byte(25.5), 26);
        assert_eq!(clamped_byte(26.5), 26);
        assert_eq!(clamped_byte(14.025), 14);
        assert_eq!(clamped_byte(300.0), 255);
    }

    /// Release-mode timing: `cargo test --release -p pc-app wallpaper -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn frames_paint_well_inside_a_frame_budget() {
        for w in [
            Wallpaper::Dither,
            Wallpaper::Ascii,
            Wallpaper::Halftone,
            Wallpaper::Strands,
            Wallpaper::Grain,
        ] {
            let (cw, ch) = wallpaper_canvas_size(w, 1440.0, 900.0);
            let build = std::time::Instant::now();
            let mut painter = WallpaperPainter::new(options(w, cw, ch)).unwrap();
            let build = build.elapsed();
            let _ = painter.paint(0.0);
            let runs = 20;
            let start = std::time::Instant::now();
            for i in 0..runs {
                let _ = painter.paint(f64::from(i) / 6.0);
            }
            println!(
                "{w:?}: build {build:?}, paint {:?}/frame",
                start.elapsed() / runs
            );
        }
    }

    /// Writes `/tmp/opencode/wallpaper-<name>-<w>x<h>.rgba` (straight RGBA, dark ink on light,
    /// scale 1, 1440x900; dither stretched 3x, ASCII drawn as cell blocks sized by the ramp).
    #[test]
    #[ignore]
    fn dumps_frames_for_comparison() {
        std::fs::create_dir_all("/tmp/opencode").unwrap();
        let (width, height) = (1440usize, 900usize);
        for (name, w) in [
            ("dither", Wallpaper::Dither),
            ("ascii", Wallpaper::Ascii),
            ("halftone", Wallpaper::Halftone),
            ("strands", Wallpaper::Strands),
            ("grain", Wallpaper::Grain),
        ] {
            let (cw, ch) = wallpaper_canvas_size(w, width as f64, height as f64);
            let mut painter = WallpaperPainter::new(options(w, cw, ch)).unwrap();
            let (ow, oh) = (cw as usize, ch as usize);
            let mut out = vec![0u8; ow * oh * 4];
            match painter.paint(0.0) {
                Painted::Pixels(f) => {
                    let (fw, fh) = (f.width as usize, f.height as usize);
                    for y in 0..oh {
                        for x in 0..ow {
                            let (sx, sy) = (x * fw / ow, y * fh / oh);
                            let s = (sy * fw + sx) * 4;
                            out[(y * ow + x) * 4..][..4].copy_from_slice(&f.pixels[s..s + 4]);
                        }
                    }
                }
                Painted::Ascii(g) => {
                    for c in &g.cells {
                        let idx = ASCII_RAMP.find(c.ch).unwrap();
                        let (bw, bh) = (idx.div_ceil(2).min(6), idx.min(12));
                        let a = (c.alpha * 255.0).round() as u8;
                        for dy in 0..bh {
                            for dx in 0..bw {
                                let x = c.col as usize * 7 + dx;
                                let y = c.row as usize * 13 + dy;
                                if x < ow && y < oh {
                                    out[(y * ow + x) * 4..][..4]
                                        .copy_from_slice(&[c.rgb[0], c.rgb[1], c.rgb[2], a]);
                                }
                            }
                        }
                    }
                }
            }
            let path = format!("/tmp/opencode/wallpaper-{name}-{ow}x{oh}.rgba");
            std::fs::write(path, out).unwrap();
        }
    }
}
