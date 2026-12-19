//! `pixdiff <reference.png> <native.png> <diff.png> [name=x,y,w,h ...]`
//!
//! Prints, per region, the share of pixels whose luminance difference exceeds 24 and the
//! mean difference. Writes a diff image: the reference dimmed, differing pixels in red.
//! With no regions, compares the whole image.
//!
//! `pixdiff --pair <reference.png> <native.png> <out.png> x,y,w,h [scale]` writes the same crop
//! of both images stacked (reference on top), scaled up with nearest-neighbour for inspection.

use image::{Rgba, RgbaImage};

const THRESHOLD: u8 = 24;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--pair") {
        return pair(&args[1..]);
    }
    if args.len() < 3 {
        eprintln!("usage: pixdiff <reference.png> <native.png> <diff.png> [name=x,y,w,h ...]");
        std::process::exit(2);
    }
    let a = image::open(&args[0]).expect("reference").to_rgba8();
    let b = image::open(&args[1]).expect("native").to_rgba8();
    let (w, h) = (a.width().min(b.width()), a.height().min(b.height()));
    let mut regions: Vec<(String, u32, u32, u32, u32)> = args[3..]
        .iter()
        .filter_map(|r| {
            let (name, rect) = r.split_once('=')?;
            let v: Vec<u32> = rect.split(',').filter_map(|n| n.parse().ok()).collect();
            (v.len() == 4).then(|| (name.to_string(), v[0], v[1], v[2], v[3]))
        })
        .collect();
    if regions.is_empty() {
        regions.push(("all".into(), 0, 0, w, h));
    }
    let mut diff = RgbaImage::new(w, h);
    for (x, y, p) in a.enumerate_pixels() {
        if x < w && y < h {
            let d = delta(p, b.get_pixel(x, y));
            diff.put_pixel(
                x,
                y,
                if d > THRESHOLD {
                    Rgba([255, 40, 40, 255])
                } else {
                    Rgba([p[0] / 3, p[1] / 3, p[2] / 3, 255])
                },
            );
        }
    }
    diff.save(&args[2]).expect("write diff");
    for (name, x0, y0, rw, rh) in regions {
        let (mut over, mut sum, mut n) = (0u64, 0u64, 0u64);
        for y in y0..(y0 + rh).min(h) {
            for x in x0..(x0 + rw).min(w) {
                let d = delta(a.get_pixel(x, y), b.get_pixel(x, y));
                over += u64::from(d > THRESHOLD);
                sum += u64::from(d);
                n += 1;
            }
        }
        let n = n.max(1) as f64;
        println!(
            "{name:<12} differing {:>6.2}%  mean delta {:>5.2}",
            over as f64 * 100.0 / n,
            sum as f64 / n
        );
    }
}

/// Luminance difference. Sub-pixel (coloured-fringe) and grayscale anti-aliasing of the same
/// glyph have near-equal luminance, so this measures geometry and colour, not AA mode.
fn delta(a: &Rgba<u8>, b: &Rgba<u8>) -> u8 {
    let luma = |p: &Rgba<u8>| {
        0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
    };
    (luma(a) - luma(b)).abs().round() as u8
}

fn pair(args: &[String]) {
    let a = image::open(&args[0]).expect("reference").to_rgba8();
    let b = image::open(&args[1]).expect("native").to_rgba8();
    let v: Vec<u32> = args[3].split(',').filter_map(|n| n.parse().ok()).collect();
    let (x0, y0, w, h) = (v[0], v[1], v[2], v[3]);
    let scale: u32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(4);
    let mut out = RgbaImage::new(w * scale, (2 * h + 2) * scale);
    for (i, img) in [&a, &b].into_iter().enumerate() {
        let top = i as u32 * (h + 2);
        for y in 0..h {
            for x in 0..w {
                let p = *img.get_pixel(
                    (x0 + x).min(img.width() - 1),
                    (y0 + y).min(img.height() - 1),
                );
                for dy in 0..scale {
                    for dx in 0..scale {
                        out.put_pixel(x * scale + dx, (top + y) * scale + dy, p);
                    }
                }
            }
        }
    }
    out.save(&args[2]).expect("write pair");
}
