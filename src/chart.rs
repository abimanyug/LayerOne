//! Lightweight anti-aliased thermal sparkline renderer producing a Slint RGBA Image.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

pub fn compute_y_max(
    ext: &[f32],
    ext_target: f32,
    bed: &[f32],
    bed_target: f32,
    chamber: &[f32],
    chamber_target: f32,
) -> f32 {
    let max_val = ext
        .iter()
        .chain(bed.iter())
        .chain(chamber.iter())
        .copied()
        .fold(
            ext_target.max(bed_target).max(chamber_target).max(80.0),
            f32::max,
        );
    (((max_val + 25.0) / 50.0).ceil() * 50.0).max(120.0)
}

pub fn render_thermal_chart(
    ext: &[f32],
    ext_target: f32,
    bed: &[f32],
    bed_target: f32,
    chamber: &[f32],
    chamber_target: f32,
    dark_mode: bool,
) -> (Image, f32) {
    let w: u32 = 480;
    let h: u32 = 120;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let pixels = buf.make_mut_slice();

    // Background transparent (sits inside Slint Well)
    for px in pixels.iter_mut() {
        *px = Rgba8Pixel::new(0, 0, 0, 0);
    }

    let y_max = compute_y_max(ext, ext_target, bed, bed_target, chamber, chamber_target);

    let pad_top = 8.0_f32;
    let pad_bot = 8.0_f32;
    let chart_h = (h as f32) - pad_top - pad_bot;

    let to_y = |v: f32| -> f32 {
        let ratio = (v / y_max).clamp(0.0, 1.0);
        pad_top + chart_h * (1.0 - ratio)
    };

    // Subtle horizontal gridlines
    let grid_col = if dark_mode {
        [255u8, 255, 255, 18]
    } else {
        [15u8, 23, 42, 20]
    };
    for step in 1..4 {
        let y = (pad_top + chart_h * (step as f32 / 4.0)) as i32;
        for x in 0..w as i32 {
            blend_px(pixels, w, h, x, y, grid_col);
        }
    }

    // Dashed target lines
    for (target, rgb) in [
        (chamber_target, [52u8, 211, 153]),
        (bed_target, [56u8, 182, 245]),
        (ext_target, [248u8, 113, 86]),
    ] {
        if target > 0.5 {
            let y = to_y(target).round() as i32;
            for x in 0..w as i32 {
                if (x / 6) % 2 == 0 {
                    blend_px(pixels, w, h, x, y, [rgb[0], rgb[1], rgb[2], 120]);
                }
            }
        }
    }

    // Draw series (Chamber first, Bed second, Extruder on top)
    if chamber.len() >= 2 {
        draw_series(pixels, w, h, chamber, [52, 211, 153], &to_y, pad_top + chart_h);
    }
    draw_series(pixels, w, h, bed, [56, 182, 245], &to_y, pad_top + chart_h);
    draw_series(pixels, w, h, ext, [248, 113, 86], &to_y, pad_top + chart_h);

    (Image::from_rgba8(buf), y_max)
}

fn draw_series(
    pixels: &mut [Rgba8Pixel],
    w: u32,
    h: u32,
    data: &[f32],
    rgb: [u8; 3],
    to_y: &dyn Fn(f32) -> f32,
    bottom_y: f32,
) {
    if data.len() < 2 {
        return;
    }
    let n = data.len();
    let mut prev_x = 0.0_f32;
    let mut prev_y = to_y(data[0]);

    for i in 1..n {
        let x = (i as f32 / (n - 1) as f32) * ((w - 1) as f32);
        let y = to_y(data[i]);

        // Vertical gradient area fill under segment
        let x0 = prev_x.floor() as i32;
        let x1 = x.ceil() as i32;
        let span = (x - prev_x).max(0.001);
        for xi in x0..=x1 {
            let t = ((xi as f32 - prev_x) / span).clamp(0.0, 1.0);
            let yi = prev_y + (y - prev_y) * t;
            let y_start = yi.ceil() as i32;
            let y_end = bottom_y.floor() as i32;
            for yj in y_start..=y_end {
                let frac = 1.0 - ((yj as f32 - yi) / (bottom_y - yi).max(1.0)).clamp(0.0, 1.0);
                let alpha = (frac * 44.0) as u8;
                if alpha > 0 {
                    blend_px(pixels, w, h, xi, yj, [rgb[0], rgb[1], rgb[2], alpha]);
                }
            }
        }

        // Smooth thick anti-aliased line segment
        draw_line(pixels, w, h, prev_x, prev_y, x, y, rgb);
        prev_x = x;
        prev_y = y;
    }

    // Glowing endpoint dot
    let cx = (w - 4) as i32;
    let cy = prev_y.round() as i32;
    for dy in -4..=4 {
        for dx in -4..=4 {
            let d2 = dx * dx + dy * dy;
            if d2 <= 16 {
                let a = if d2 <= 5 { 255 } else { 70 };
                blend_px(pixels, w, h, cx + dx, cy + dy, [rgb[0], rgb[1], rgb[2], a]);
            }
        }
    }
}

fn draw_line(
    pixels: &mut [Rgba8Pixel],
    w: u32,
    h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    rgb: [u8; 3],
) {
    let steps = ((x1 - x0).abs().max((y1 - y0).abs()) * 2.0).max(1.0) as i32;
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = x0 + (x1 - x0) * t;
        let y = y0 + (y1 - y0) * t;
        let ix = x.round() as i32;
        let iy = y.round() as i32;
        blend_px(pixels, w, h, ix, iy, [rgb[0], rgb[1], rgb[2], 245]);
        blend_px(pixels, w, h, ix, iy - 1, [rgb[0], rgb[1], rgb[2], 120]);
        blend_px(pixels, w, h, ix, iy + 1, [rgb[0], rgb[1], rgb[2], 120]);
    }
}

#[inline]
fn blend_px(pixels: &mut [Rgba8Pixel], w: u32, h: u32, x: i32, y: i32, rgba: [u8; 4]) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
        return;
    }
    let idx = (y as u32 * w + x as u32) as usize;
    let dst = pixels[idx];
    let sa = rgba[3] as f32 / 255.0;
    let da = dst.a as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0001 {
        pixels[idx] = Rgba8Pixel::new(0, 0, 0, 0);
        return;
    }
    let r = ((rgba[0] as f32 * sa + dst.r as f32 * da * (1.0 - sa)) / out_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    let g = ((rgba[1] as f32 * sa + dst.g as f32 * da * (1.0 - sa)) / out_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    let b = ((rgba[2] as f32 * sa + dst.b as f32 * da * (1.0 - sa)) / out_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    let a = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    pixels[idx] = Rgba8Pixel::new(r, g, b, a);
}
