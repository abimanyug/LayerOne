//! Byte-windowed live layer toolpath parser, Nozzle Phosphor Scope renderer,
//! and Footprint-on-Mesh Z-Variance X-Ray for LayerOne.
//! Pure Rust CPU rasterizer (zero WebGL, zero full-file RAM bloat).

use crate::state::{BedMeshState, ExcludeObjectEntry};
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub struct ToolpathSegment {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub flow_mm3s: f32,
    pub extruding: bool,
    pub completed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LocalGcodeXray {
    pub filename: String,
    pub estimated_time: Option<f64>,
    pub filament_total_mm: Option<f64>,
    pub filament_weight_g: Option<f64>,
    pub filament_type: String,
    pub nozzle_diameter: Option<f32>,
    pub first_layer_extr_temp: Option<f32>,
    pub first_layer_bed_temp: Option<f32>,
    pub layer0_footprint: Vec<[f32; 2]>,
    pub min_x: f32,
    pub max_x: f32,
    pub min_y: f32,
    pub max_y: f32,
}

#[derive(Debug, Clone)]
pub struct FootprintMeshXray {
    #[cfg_attr(not(test), allow(dead_code))]
    pub full_bed_range: f32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub part_range: f32,
    pub summary: String,
    pub image: Image,
}

/// Parses a byte window of G-code (typically ~128 KB around `virtual_sdcard.file_position`)
/// into active-layer XY toolpath segments with per-segment volumetric flow (`mm³/s`).
/// `split_offset` is the byte index inside `bytes` corresponding to the live file cursor.
pub fn parse_gcode_window(
    bytes: &[u8],
    split_offset: usize,
    filament_diameter: f32,
) -> Vec<ToolpathSegment> {
    let text = String::from_utf8_lossy(bytes);
    let area_mm2 = std::f32::consts::PI * (filament_diameter.max(1.0) * 0.5).powi(2);

    let mut abs_xy = true;
    let mut abs_e = false; // default relative E if unknown; M82 switches to absolute
    let mut cur_x: Option<f32> = None;
    let mut cur_y: Option<f32> = None;
    let mut cur_e: f32 = 0.0;
    let mut feed_mm_min: f32 = 3600.0;
    let mut segments = Vec::with_capacity(512);
    let mut byte_pos: usize = 0;

    // Skip first partial line if we started mid-file
    let mut lines = text.split('\n');
    if let Some(first) = lines.next() {
        byte_pos += first.len() + 1;
    }

    for raw_line in lines {
        let line_len = raw_line.len() + 1;
        let completed = byte_pos <= split_offset;
        byte_pos += line_len;

        let line = raw_line.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut toks = line.split_whitespace();
        let Some(cmd) = toks.next() else { continue };
        match cmd {
            "G90" => {
                abs_xy = true;
                continue;
            }
            "G91" => {
                abs_xy = false;
                continue;
            }
            "M82" => {
                abs_e = true;
                continue;
            }
            "M83" => {
                abs_e = false;
                continue;
            }
            "G92" => {
                for t in toks {
                    if let Some(v) = t.strip_prefix('E').and_then(|s| s.parse::<f32>().ok()) {
                        cur_e = v;
                    }
                }
                continue;
            }
            "G0" | "G1" => {}
            _ => continue,
        }

        let mut nx = cur_x;
        let mut ny = cur_y;
        let mut de: f32 = 0.0;
        let mut saw_e = false;
        let mut saw_z = false;

        for t in toks {
            let b = t.as_bytes();
            if b.len() < 2 || !b[0].is_ascii_alphabetic() {
                continue;
            }
            let val = match t[1..].parse::<f32>() {
                Ok(v) if v.is_finite() => v,
                _ => continue,
            };
            match b[0] {
                b'X' | b'x' => {
                    nx = Some(if abs_xy { val } else { cur_x.unwrap_or(0.0) + val });
                }
                b'Y' | b'y' => {
                    ny = Some(if abs_xy { val } else { cur_y.unwrap_or(0.0) + val });
                }
                b'Z' | b'z' => {
                    saw_z = true;
                }
                b'F' | b'f' => {
                    if val > 1.0 {
                        feed_mm_min = val;
                    }
                }
                b'E' | b'e' => {
                    saw_e = true;
                    if abs_e {
                        de = val - cur_e;
                        cur_e = val;
                    } else {
                        de = val;
                        cur_e += val;
                    }
                }
                _ => {}
            }
        }

        // Layer change inside the window: if we already passed a Z hop/change before split,
        // keep only the current layer's segments so the scope stays crisp.
        if saw_z && completed && segments.len() > 24 {
            segments.clear();
        }

        if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (cur_x, cur_y, nx, ny) {
            let dist = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
            if dist > 0.02 {
                let speed_mm_s = (feed_mm_min / 60.0).max(1.0);
                let dt_s = (dist / speed_mm_s).max(0.0005);
                let extruding = saw_e && de > 0.0001;
                let flow_mm3s = if extruding {
                    ((de * area_mm2) / dt_s).clamp(0.0, 60.0)
                } else {
                    0.0
                };
                segments.push(ToolpathSegment {
                    x0,
                    y0,
                    x1,
                    y1,
                    flow_mm3s,
                    extruding,
                    completed,
                });
            }
        }
        cur_x = nx;
        cur_y = ny;
    }
    segments
}

/// Renders the Cockpit "Nozzle Phosphor Scope" (active-layer volumetric flow X-Ray +
/// CRT phosphor persistence trail + Exclude-Object footprints) into a Slint `Image`.
#[allow(clippy::too_many_arguments)]
pub fn render_nozzle_scope(
    segments: &[ToolpathSegment],
    trail: &VecDeque<(f32, f32, f32)>,
    nozzle_xy: (f32, f32),
    bed_min: [f32; 2],
    bed_max: [f32; 2],
    exclude_polys: &[ExcludeObjectEntry],
    excluded: &[String],
    active_color: [u8; 3],
    dark: bool,
    width: u32,
    height: u32,
) -> Image {
    let w = width.max(64) as usize;
    let h = height.max(64) as usize;
    let bg: [u8; 3] = if dark { [13, 18, 28] } else { [242, 246, 252] };
    let grid_col: [u8; 3] = if dark { [26, 35, 50] } else { [214, 223, 236] };
    let border_col: [u8; 3] = if dark { [45, 58, 78] } else { [180, 194, 214] };
    let mut buf = vec![0u8; w * h * 3];
    for px in buf.chunks_exact_mut(3) {
        px.copy_from_slice(&bg);
    }

    let pad = 14.0f32;
    let rx = (bed_max[0] - bed_min[0]).max(10.0);
    let ry = (bed_max[1] - bed_min[1]).max(10.0);
    let avail_w = (w as f32 - pad * 2.0).max(1.0);
    let avail_h = (h as f32 - pad * 2.0).max(1.0);
    let scale = (avail_w / rx).min(avail_h / ry);
    let ox = (w as f32 - rx * scale) * 0.5;
    let oy = (h as f32 - ry * scale) * 0.5;

    let to_px = |x: f32, y: f32| -> (f32, f32) {
        let px = ox + (x - bed_min[0]) * scale;
        let py = oy + (bed_max[1] - y) * scale;
        (px, py)
    };

    // Bed outline + 6x6 subtle grid
    let bx0 = ox as i32;
    let by0 = oy as i32;
    let bx1 = (ox + rx * scale) as i32;
    let by1 = (oy + ry * scale) as i32;
    for i in 1..6 {
        let gx = ox + (rx * scale) * (i as f32 / 6.0);
        let gy = oy + (ry * scale) * (i as f32 / 6.0);
        draw_line(&mut buf, w, h, gx, by0 as f32, gx, by1 as f32, grid_col, 1.0);
        draw_line(&mut buf, w, h, bx0 as f32, gy, bx1 as f32, gy, grid_col, 1.0);
    }
    draw_line(&mut buf, w, h, bx0 as f32, by0 as f32, bx1 as f32, by0 as f32, border_col, 1.0);
    draw_line(&mut buf, w, h, bx1 as f32, by0 as f32, bx1 as f32, by1 as f32, border_col, 1.0);
    draw_line(&mut buf, w, h, bx1 as f32, by1 as f32, bx0 as f32, by1 as f32, border_col, 1.0);
    draw_line(&mut buf, w, h, bx0 as f32, by1 as f32, bx0 as f32, by0 as f32, border_col, 1.0);

    // Exclude-object footprints (subtle outlines)
    for obj in exclude_polys {
        let is_ex = excluded.iter().any(|e| e == &obj.name);
        let col = if is_ex {
            [225, 65, 90]
        } else if dark {
            [62, 82, 112]
        } else {
            [140, 160, 188]
        };
        let n = obj.polygon.len();
        if n >= 2 {
            for i in 0..n {
                let (x0, y0) = to_px(obj.polygon[i][0], obj.polygon[i][1]);
                let (x1, y1) = to_px(obj.polygon[(i + 1) % n][0], obj.polygon[(i + 1) % n][1]);
                draw_line(&mut buf, w, h, x0, y0, x1, y1, col, 0.55);
            }
        }
    }

    // Active-layer toolpath segments (volumetric flow heatmap for completed, ghost for upcoming)
    for seg in segments {
        if !seg.extruding {
            continue;
        }
        let (x0, y0) = to_px(seg.x0, seg.y0);
        let (x1, y1) = to_px(seg.x1, seg.y1);
        if seg.completed {
            let col = flow_heat_color(seg.flow_mm3s);
            draw_line(&mut buf, w, h, x0, y0, x1, y1, col, 0.85);
        } else {
            let ghost = if dark { [72, 92, 118] } else { [165, 178, 198] };
            draw_line(&mut buf, w, h, x0, y0, x1, y1, ghost, 0.35);
        }
    }

    // CRT phosphor persistence trail behind live nozzle
    let tlen = trail.len();
    if tlen >= 2 {
        for i in 1..tlen {
            let (tx0, ty0, _) = trail[i - 1];
            let (tx1, ty1, flow) = trail[i];
            let age = i as f32 / (tlen - 1) as f32; // 0 = oldest, 1 = newest
            let (x0, y0) = to_px(tx0, ty0);
            let (x1, y1) = to_px(tx1, ty1);
            let col = if flow > 0.5 {
                flow_heat_color(flow)
            } else {
                active_color
            };
            draw_thick_line(&mut buf, w, h, x0, y0, x1, y1, col, age * 0.92);
        }
    }

    // Glowing live nozzle reticle + crosshairs
    let (nx, ny) = to_px(nozzle_xy.0, nozzle_xy.1);
    let cross_col = if dark { [56, 189, 248] } else { [14, 116, 144] };
    draw_line(&mut buf, w, h, bx0 as f32, ny, bx1 as f32, ny, cross_col, 0.25);
    draw_line(&mut buf, w, h, nx, by0 as f32, nx, by1 as f32, cross_col, 0.25);
    draw_filled_circle(&mut buf, w, h, nx, ny, 8.0, active_color, 0.24);
    draw_filled_circle(&mut buf, w, h, nx, ny, 3.6, [255, 255, 255], 0.95);
    draw_filled_circle(&mut buf, w, h, nx, ny, 2.2, active_color, 1.0);

    Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
        &buf, w as u32, h as u32,
    ))
}

fn parse_slicer_comment_meta(comment: &str, xray: &mut LocalGcodeXray) {
    let c = comment.trim();
    if let Some((k, v)) = c.split_once('=') {
        let key = k.trim();
        let val = v.trim();
        match key {
            "filament_type" if xray.filament_type.is_empty() => {
                xray.filament_type = val.to_string();
            }
            "nozzle_diameter" if xray.nozzle_diameter.is_none() => {
                xray.nozzle_diameter = val
                    .split([',', ';'])
                    .next()
                    .and_then(|s| s.trim().parse::<f32>().ok());
            }
            "first_layer_temperature" | "nozzle_temperature_initial_layer"
                if xray.first_layer_extr_temp.is_none() =>
            {
                xray.first_layer_extr_temp = val
                    .split([',', ';'])
                    .next()
                    .and_then(|s| s.trim().parse::<f32>().ok());
            }
            "first_layer_bed_temperature" | "bed_temperature_initial_layer"
                if xray.first_layer_bed_temp.is_none() =>
            {
                xray.first_layer_bed_temp = val
                    .split([',', ';'])
                    .next()
                    .and_then(|s| s.trim().parse::<f32>().ok());
            }
            "filament used [mm]" if xray.filament_total_mm.is_none() => {
                xray.filament_total_mm = val.parse::<f64>().ok();
            }
            "total filament used [g]" | "filament used [g]"
                if xray.filament_weight_g.is_none() =>
            {
                xray.filament_weight_g = val.parse::<f64>().ok();
            }
            "estimated printing time (normal mode)" if xray.estimated_time.is_none() => {
                xray.estimated_time = parse_slicer_duration(val);
            }
            _ => {}
        }
    }
}

/// Parses a local OrcaSlicer / PrusaSlicer / Cura `.gcode` file in `<5 ms` by reading
/// header + Layer-0 XY moves, then seeking to the trailing 64 KB footer for slicer metadata.
pub fn parse_local_gcode_preflight(path: &Path) -> Result<LocalGcodeXray, String> {
    let mut file = File::open(path).map_err(|e| format!("Open failed: {e}"))?;
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut xray = LocalGcodeXray {
        filename: path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("print.gcode")
            .to_string(),
        min_x: f32::MAX,
        max_x: f32::MIN,
        min_y: f32::MAX,
        max_y: f32::MIN,
        ..Default::default()
    };

    let mut cur_x: Option<f32> = None;
    let mut cur_y: Option<f32> = None;
    let mut cur_z: f32 = 0.0;
    let mut in_layer0 = false;
    let mut layer0_done = false;
    let mut raw_pts: Vec<[f32; 2]> = Vec::with_capacity(256);
    let mut lines_read: usize = 0;

    {
        let reader = BufReader::new(&mut file);
        for line_res in reader.lines() {
            let Ok(raw) = line_res else { break };
            lines_read += 1;
            if lines_read > 25_000 {
                break;
            }
            let trimmed = raw.trim();

            if let Some(comment) = trimmed.strip_prefix(';') {
                let c = comment.trim();
                if c.starts_with("LAYER_CHANGE") || c.starts_with("LAYER:") {
                    if in_layer0 && !raw_pts.is_empty() {
                        layer0_done = true;
                    } else if c.contains("LAYER:0") || c.starts_with("LAYER_CHANGE") {
                        in_layer0 = true;
                    }
                } else if c.starts_with("LAYER:1") && !raw_pts.is_empty() {
                    layer0_done = true;
                }
                parse_slicer_comment_meta(c, &mut xray);
                if layer0_done {
                    break;
                }
                continue;
            }

            if layer0_done {
                break;
            }

            let code = trimmed.split(';').next().unwrap_or("").trim();
            if !code.starts_with("G0 ") && !code.starts_with("G1 ") {
                continue;
            }
            let mut nx = cur_x;
            let mut ny = cur_y;
            let mut extruding = false;
            for tok in code.split_whitespace().skip(1) {
                let b = tok.as_bytes();
                if b.len() < 2 || !b[0].is_ascii_alphabetic() {
                    continue;
                }
                let Ok(v) = tok[1..].parse::<f32>() else {
                    continue;
                };
                match b[0] {
                    b'X' | b'x' => nx = Some(v),
                    b'Y' | b'y' => ny = Some(v),
                    b'Z' | b'z' => {
                        if v > 0.45 && !raw_pts.is_empty() {
                            layer0_done = true;
                        }
                        cur_z = v;
                    }
                    b'E' | b'e' if v > 0.0 => extruding = true,
                    _ => {}
                }
            }
            if extruding && !layer0_done && cur_z <= 0.45 {
                in_layer0 = true;
                if let (Some(x), Some(y)) = (nx, ny) {
                    xray.min_x = xray.min_x.min(x);
                    xray.max_x = xray.max_x.max(x);
                    xray.min_y = xray.min_y.min(y);
                    xray.max_y = xray.max_y.max(y);
                    if raw_pts.len() < 2048 {
                        raw_pts.push([x, y]);
                    }
                }
            }
            cur_x = nx;
            cur_y = ny;
        }
    }

    // OrcaSlicer / PrusaSlicer / Bambu Studio write material, nozzle, temps, and ETA in the footer
    let need_footer = xray.filament_type.is_empty()
        || xray.nozzle_diameter.is_none()
        || xray.first_layer_extr_temp.is_none()
        || xray.first_layer_bed_temp.is_none()
        || xray.estimated_time.is_none();
    if need_footer && file_len > 0 {
        let seek_pos = file_len.saturating_sub(65_536);
        if file.seek(SeekFrom::Start(seek_pos)).is_ok() {
            let mut tail = Vec::with_capacity(65_536);
            if file.read_to_end(&mut tail).is_ok() {
                let tail_str = String::from_utf8_lossy(&tail);
                for raw in tail_str.lines() {
                    if let Some(comment) = raw.trim().strip_prefix(';') {
                        parse_slicer_comment_meta(comment, &mut xray);
                    }
                }
            }
        }
    }

    if raw_pts.len() >= 3 {
        xray.layer0_footprint = convex_hull(&raw_pts);
    }
    Ok(xray)
}

/// Projects a part's Layer-0 footprint polygon onto `mesh.matrix` to compute local Z-variance
/// strictly under the part, returning a crisp mini 2D heatmap with the part outline overlaid.
pub fn compute_footprint_mesh_xray(
    footprint: &[[f32; 2]],
    mesh: &BedMeshState,
    dark: bool,
) -> Option<FootprintMeshXray> {
    let rows = mesh.matrix.len();
    let cols = mesh.matrix.first().map(|r| r.len()).unwrap_or(0);
    if rows < 2 || cols < 2 || footprint.len() < 3 {
        return None;
    }
    let m_min_x = mesh.mesh_min[0];
    let m_min_y = mesh.mesh_min[1];
    let m_max_x = mesh.mesh_max[0];
    let m_max_y = mesh.mesh_max[1];
    if (m_max_x - m_min_x).abs() < 1.0 || (m_max_y - m_min_y).abs() < 1.0 {
        return None;
    }

    let mut full_min = f32::MAX;
    let mut full_max = f32::MIN;
    for r in &mesh.matrix {
        for &z in r {
            full_min = full_min.min(z);
            full_max = full_max.max(z);
        }
    }
    let full_bed_range = (full_max - full_min).max(0.0);

    // Bounding box of footprint clamped to mesh bounds
    let mut f_min_x = f32::MAX;
    let mut f_max_x = f32::MIN;
    let mut f_min_y = f32::MAX;
    let mut f_max_y = f32::MIN;
    for p in footprint {
        f_min_x = f_min_x.min(p[0]);
        f_max_x = f_max_x.max(p[0]);
        f_min_y = f_min_y.min(p[1]);
        f_max_y = f_max_y.max(p[1]);
    }

    let sample_mesh = |x: f32, y: f32| -> f32 {
        let u = ((x - m_min_x) / (m_max_x - m_min_x)).clamp(0.0, 1.0) * (cols - 1) as f32;
        let v = ((y - m_min_y) / (m_max_y - m_min_y)).clamp(0.0, 1.0) * (rows - 1) as f32;
        let c0 = (u.floor() as usize).min(cols - 1);
        let c1 = (c0 + 1).min(cols - 1);
        let r0 = (v.floor() as usize).min(rows - 1);
        let r1 = (r0 + 1).min(rows - 1);
        let du = u - c0 as f32;
        let dv = v - r0 as f32;
        let z00 = mesh.matrix[r0][c0];
        let z10 = mesh.matrix[r0][c1];
        let z01 = mesh.matrix[r1][c0];
        let z11 = mesh.matrix[r1][c1];
        let z0 = z00 * (1.0 - du) + z10 * du;
        let z1 = z01 * (1.0 - du) + z11 * du;
        z0 * (1.0 - dv) + z1 * dv
    };

    // Sample 24x24 grid across footprint + polygon vertices
    let mut part_min = f32::MAX;
    let mut part_max = f32::MIN;
    let mut samples = 0usize;
    for p in footprint {
        let z = sample_mesh(p[0], p[1]);
        part_min = part_min.min(z);
        part_max = part_max.max(z);
        samples += 1;
    }
    let steps = 20usize;
    for iy in 0..=steps {
        let y = f_min_y + (f_max_y - f_min_y) * (iy as f32 / steps as f32);
        for ix in 0..=steps {
            let x = f_min_x + (f_max_x - f_min_x) * (ix as f32 / steps as f32);
            if point_in_poly(x, y, footprint) {
                let z = sample_mesh(x, y);
                part_min = part_min.min(z);
                part_max = part_max.max(z);
                samples += 1;
            }
        }
    }
    if samples == 0 {
        return None;
    }
    let part_range = (part_max - part_min).max(0.0);
    let badge = if part_range <= 0.08 {
        "✓"
    } else if part_range <= 0.16 {
        "~"
    } else {
        "!"
    };
    let summary = format!(
        "Full bed: {full_bed_range:.2} mm → Under part: {part_range:.2} mm {badge}"
    );

    // Render crisp 116x116 mini 2D heatmap with Layer-0 footprint polygon overlaid
    let size = 116usize;
    let mut buf = vec![0u8; size * size * 3];
    let z_span = full_bed_range.max(0.04);
    let z_mid = (full_min + full_max) * 0.5;
    for py in 0..size {
        let y = m_max_y - (py as f32 / (size - 1) as f32) * (m_max_y - m_min_y);
        for px in 0..size {
            let x = m_min_x + (px as f32 / (size - 1) as f32) * (m_max_x - m_min_x);
            let z = sample_mesh(x, y);
            let t = ((z - (z_mid - z_span * 0.5)) / z_span).clamp(0.0, 1.0);
            let mut col = mesh_color(t);
            let inside = point_in_poly(x, y, footprint);
            if !inside {
                // Dim outside-part mesh so the part's local zone pops cleanly
                let dim = if dark { 0.42 } else { 0.65 };
                col = [
                    (col[0] as f32 * dim) as u8,
                    (col[1] as f32 * dim) as u8,
                    (col[2] as f32 * dim) as u8,
                ];
            }
            let idx = (py * size + px) * 3;
            buf[idx] = col[0];
            buf[idx + 1] = col[1];
            buf[idx + 2] = col[2];
        }
    }

    // Draw bright white/cyan footprint polygon outline
    let n = footprint.len();
    for i in 0..n {
        let p0 = footprint[i];
        let p1 = footprint[(i + 1) % n];
        let x0 = ((p0[0] - m_min_x) / (m_max_x - m_min_x)).clamp(0.0, 1.0) * (size - 1) as f32;
        let y0 = ((m_max_y - p0[1]) / (m_max_y - m_min_y)).clamp(0.0, 1.0) * (size - 1) as f32;
        let x1 = ((p1[0] - m_min_x) / (m_max_x - m_min_x)).clamp(0.0, 1.0) * (size - 1) as f32;
        let y1 = ((m_max_y - p1[1]) / (m_max_y - m_min_y)).clamp(0.0, 1.0) * (size - 1) as f32;
        draw_thick_line(&mut buf, size, size, x0, y0, x1, y1, [255, 255, 255], 0.95);
    }

    let image = Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
        &buf,
        size as u32,
        size as u32,
    ));
    Some(FootprintMeshXray {
        full_bed_range,
        part_range,
        summary,
        image,
    })
}

fn parse_slicer_duration(s: &str) -> Option<f64> {
    let mut total = 0.0f64;
    let mut num = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            num.push(ch);
        } else if !num.is_empty() {
            let v: f64 = num.parse().ok()?;
            num.clear();
            match ch {
                'd' => total += v * 86400.0,
                'h' => total += v * 3600.0,
                'm' => total += v * 60.0,
                's' => total += v,
                _ => {}
            }
        }
    }
    if total > 0.0 { Some(total) } else { None }
}

fn flow_heat_color(flow: f32) -> [u8; 3] {
    // 0..10 mm³/s: cyan -> emerald; 10..20: emerald -> amber; 20..30+: amber -> crimson
    let t = (flow / 28.0).clamp(0.0, 1.0);
    if t < 0.45 {
        let u = t / 0.45;
        lerp_rgb([56, 189, 248], [16, 185, 129], u)
    } else if t < 0.78 {
        let u = (t - 0.45) / 0.33;
        lerp_rgb([16, 185, 129], [245, 158, 11], u)
    } else {
        let u = (t - 0.78) / 0.22;
        lerp_rgb([245, 158, 11], [244, 63, 94], u)
    }
}

fn mesh_color(t: f32) -> [u8; 3] {
    if t < 0.5 {
        lerp_rgb([59, 130, 246], [245, 243, 210], t * 2.0)
    } else {
        lerp_rgb([245, 243, 210], [225, 29, 72], (t - 0.5) * 2.0)
    }
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t) as u8,
    ]
}

fn blend_px(buf: &mut [u8], w: usize, h: usize, x: i32, y: i32, col: [u8; 3], alpha: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
        return;
    }
    let idx = (y as usize * w + x as usize) * 3;
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    buf[idx] = (buf[idx] as f32 * inv + col[0] as f32 * a) as u8;
    buf[idx + 1] = (buf[idx + 1] as f32 * inv + col[1] as f32 * a) as u8;
    buf[idx + 2] = (buf[idx + 2] as f32 * inv + col[2] as f32 * a) as u8;
}

fn draw_line(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    col: [u8; 3],
    alpha: f32,
) {
    let steps = ((x1 - x0).abs().max((y1 - y0).abs())).ceil() as i32;
    if steps <= 0 {
        blend_px(buf, w, h, x0.round() as i32, y0.round() as i32, col, alpha);
        return;
    }
    let dx = (x1 - x0) / steps as f32;
    let dy = (y1 - y0) / steps as f32;
    for i in 0..=steps {
        let px = (x0 + dx * i as f32).round() as i32;
        let py = (y0 + dy * i as f32).round() as i32;
        blend_px(buf, w, h, px, py, col, alpha);
    }
}

fn draw_thick_line(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    col: [u8; 3],
    alpha: f32,
) {
    draw_line(buf, w, h, x0, y0, x1, y1, col, alpha);
    draw_line(buf, w, h, x0 + 1.0, y0, x1 + 1.0, y1, col, alpha * 0.55);
    draw_line(buf, w, h, x0, y0 + 1.0, x1, y1 + 1.0, col, alpha * 0.55);
}

fn draw_filled_circle(
    buf: &mut [u8],
    w: usize,
    h: usize,
    cx: f32,
    cy: f32,
    r: f32,
    col: [u8; 3],
    alpha: f32,
) {
    let ri = r.ceil() as i32;
    let cx_i = cx.round() as i32;
    let cy_i = cy.round() as i32;
    let r2 = r * r;
    for dy in -ri..=ri {
        for dx in -ri..=ri {
            if (dx * dx + dy * dy) as f32 <= r2 {
                blend_px(buf, w, h, cx_i + dx, cy_i + dy, col, alpha);
            }
        }
    }
}

fn convex_hull(pts: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut p = pts.to_vec();
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    p.dedup_by(|a, b| (a[0] - b[0]).abs() < 0.05 && (a[1] - b[1]).abs() < 0.05);
    if p.len() <= 3 {
        return p;
    }
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| -> f32 {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut lower = Vec::new();
    for &pt in &p {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], pt) <= 0.0 {
            lower.pop();
        }
        lower.push(pt);
    }
    let mut upper = Vec::new();
    for &pt in p.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], pt) <= 0.0 {
            upper.pop();
        }
        upper.push(pt);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn point_in_poly(x: f32, y: f32, poly: &[[f32; 2]]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (poly[i][0], poly[i][1]);
        let (xj, yj) = (poly[j][0], poly[j][1]);
        let intersect = ((yi > y) != (yj > y))
            && (x < (xj - xi) * (y - yi) / (yj - yi + 1e-9) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_byte_window_flow_and_split_cursor() {
        let gcode = b"; partial\nM83\nG0 X10 Y10 F6000\nG1 X110 Y10 E5.0 F6000\nG1 X110 Y110 E5.0 F3000\n";
        let split = 46; // after first G1
        let segs = parse_gcode_window(gcode, split, 1.75);
        assert_eq!(segs.len(), 2);
        assert!(segs[0].completed && segs[0].extruding);
        assert!(segs[0].flow_mm3s > 10.0);
        assert!(!segs[1].completed && segs[1].extruding);
    }

    #[test]
    fn computes_footprint_on_mesh_local_variance() {
        let mut mesh = BedMeshState::default();
        mesh.mesh_min = [0.0, 0.0];
        mesh.mesh_max = [200.0, 200.0];
        // Steep tilt at edges (0.0 to 0.30 mm), flat center (0.14..0.16 mm)
        mesh.matrix = vec![
            vec![0.00, 0.14, 0.15, 0.30],
            vec![0.02, 0.14, 0.16, 0.28],
            vec![0.02, 0.15, 0.15, 0.28],
            vec![0.00, 0.14, 0.15, 0.30],
        ];
        let part = vec![[70.0, 70.0], [130.0, 70.0], [130.0, 130.0], [70.0, 130.0]];
        let xray = compute_footprint_mesh_xray(&part, &mesh, true).expect("xray");
        assert!((xray.full_bed_range - 0.30).abs() < 0.01);
        assert!(xray.part_range < 0.04, "part_range was {}", xray.part_range);
        assert!(xray.summary.contains("Full bed: 0.30 mm"));
        assert!(xray.summary.contains("✓"));
    }
}
