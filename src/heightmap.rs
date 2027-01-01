//! High-DPI RGBA renderers for Interactive 3D/2D Bed Mesh Heightmap and Exclude Object 2D Bed Map.

use crate::state::{BedMeshState, ExcludeObjectState};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

pub const HEIGHTMAP_W: u32 = 1040;
pub const HEIGHTMAP_H: u32 = 480;

#[derive(Debug, Clone)]
pub struct AxisLabel {
    pub text: String,
    pub x_frac: f32,
    pub y_frac: f32,
    pub is_title: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeightmapView {
    Surface3D,
    TopDown2D,
}

#[derive(Debug, Clone)]
pub struct HeightmapOptions {
    pub view: HeightmapView,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub z_scale: f32,
    pub show_wireframe: bool,
    pub show_zero_plane: bool,
    pub show_contours: bool,
    pub show_values: bool,
    pub use_mesh_matrix: bool,
    pub dark_mode: bool,
    pub bed_x: f32,
    pub bed_y: f32,
    pub toolhead_xy: Option<[f32; 2]>,
    pub hover_uv: Option<(f32, f32)>,
}

impl Default for HeightmapOptions {
    fn default() -> Self {
        Self {
            view: HeightmapView::Surface3D,
            yaw_deg: -40.0,
            pitch_deg: 24.0,
            z_scale: 1.0,
            show_wireframe: true,
            show_zero_plane: false,
            show_contours: false,
            show_values: false,
            use_mesh_matrix: false,
            dark_mode: true,
            bed_x: 235.0,
            bed_y: 235.0,
            toolhead_xy: None,
            hover_uv: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HoverReadout {
    pub active: bool,
    pub x_mm: f32,
    pub y_mm: f32,
    pub z_mm: f32,
    pub delta_mean: f32,
    pub row: usize,
    pub col: usize,
}

/// Convenience wrapper for legacy callers & unit tests.
#[allow(dead_code)]
pub fn render_heightmap(mesh: &BedMeshState, dark_mode: bool) -> Image {
    let opts = HeightmapOptions {
        dark_mode,
        ..Default::default()
    };
    render_heightmap_interactive(mesh, &opts).0
}

/// Renders either an interactive 3D shaded perspective surface or a crisp 2D top-down heightmap,
/// returning the rendered Slint Image, any hovered probe-point readout, and projected 3D axis labels.
pub fn render_heightmap_interactive(
    mesh: &BedMeshState,
    opts: &HeightmapOptions,
) -> (Image, HoverReadout, Vec<AxisLabel>) {
    let mat = if opts.use_mesh_matrix && !mesh.mesh_matrix.is_empty() {
        &mesh.mesh_matrix
    } else if !mesh.probed_matrix.is_empty() && !opts.use_mesh_matrix {
        &mesh.probed_matrix
    } else {
        &mesh.matrix
    };

    if mat.is_empty() || mat[0].is_empty() {
        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(HEIGHTMAP_W, HEIGHTMAP_H);
        let bg = bg_pixel(opts.dark_mode);
        for px in buf.make_mut_slice().iter_mut() {
            *px = bg;
        }
        return (Image::from_rgba8(buf), HoverReadout::default(), Vec::new());
    }

    match opts.view {
        HeightmapView::Surface3D => render_3d_surface(mesh, mat, opts),
        HeightmapView::TopDown2D => {
            let (img, hover) = render_2d_topdown(mesh, mat, opts);
            (img, hover, Vec::new())
        }
    }
}

/// Renders a vertical RdYlBu diverging colorbar gradient for the legend strip.
pub fn render_colorbar(dark_mode: bool) -> Image {
    let w: u32 = 16;
    let h: u32 = 240;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let pixels = buf.make_mut_slice();
    let border = if dark_mode {
        Rgba8Pixel::new(62, 66, 74, 255)
    } else {
        Rgba8Pixel::new(180, 192, 210, 255)
    };
    for y in 0..h {
        // top = +1.0 (deep crimson), mid = 0.0 (warm cream), bot = -1.0 (deep cobalt)
        let norm = 1.0 - 2.0 * (y as f32 / (h - 1) as f32);
        let rgb = diverging_colormap(norm);
        for x in 0..w {
            let on_edge = x == 0 || x == w - 1 || y == 0 || y == h - 1;
            let px = if on_edge {
                border
            } else {
                Rgba8Pixel::new(rgb[0], rgb[1], rgb[2], 255)
            };
            pixels[(y * w + x) as usize] = px;
        }
    }
    Image::from_rgba8(buf)
}

fn bg_pixel(dark_mode: bool) -> Rgba8Pixel {
    if dark_mode {
        Rgba8Pixel::new(22, 24, 28, 255)
    } else {
        Rgba8Pixel::new(244, 246, 250, 255)
    }
}

fn matrix_min_max_mean(mat: &[Vec<f32>]) -> (f32, f32, f32, (usize, usize), (usize, usize)) {
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    let mut min_rc = (0usize, 0usize);
    let mut max_rc = (0usize, 0usize);
    let mut sum = 0.0f64;
    let mut cnt = 0usize;
    for (r, row) in mat.iter().enumerate() {
        for (c, &v) in row.iter().enumerate() {
            if !v.is_finite() {
                continue;
            }
            if v < min_z {
                min_z = v;
                min_rc = (r, c);
            }
            if v > max_z {
                max_z = v;
                max_rc = (r, c);
            }
            sum += v as f64;
            cnt += 1;
        }
    }
    let mean = if cnt > 0 { (sum / cnt as f64) as f32 } else { 0.0 };
    if !min_z.is_finite() {
        min_z = 0.0;
        max_z = 0.0;
    }
    (min_z, max_z, mean, min_rc, max_rc)
}

fn sample_bilinear(mat: &[Vec<f32>], u: f32, v: f32) -> f32 {
    let rows = mat.len();
    let cols = mat[0].len();
    let fx = u.clamp(0.0, 1.0) * (cols - 1) as f32;
    let fy = v.clamp(0.0, 1.0) * (rows - 1) as f32;
    let c0 = (fx.floor() as usize).min(cols - 1);
    let c1 = (c0 + 1).min(cols - 1);
    let r0 = (fy.floor() as usize).min(rows - 1);
    let r1 = (r0 + 1).min(rows - 1);
    let tx = fx - c0 as f32;
    let ty = fy - r0 as f32;
    let v00 = mat[r0][c0];
    let v10 = mat[r0][c1];
    let v01 = mat[r1][c0];
    let v11 = mat[r1][c1];
    let bot = v00 + (v10 - v00) * tx;
    let top = v01 + (v11 - v01) * tx;
    bot + (top - bot) * ty
}

// ---------------------------------------------------------------------------
// 3D Perspective Surface Renderer (Z-Buffered, Lit, Contoured, Interactive)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Cam3D {
    sin_yaw: f32,
    cos_yaw: f32,
    sin_pitch: f32,
    cos_pitch: f32,
    cam_dist: f32,
    focal: f32,
    cx: f32,
    cy: f32,
}

impl Cam3D {
    fn new(w: u32, h: u32, yaw_deg: f32, pitch_deg: f32) -> Self {
        let yaw = yaw_deg.to_radians();
        let pitch = pitch_deg.clamp(8.0, 86.0).to_radians();
        Self {
            sin_yaw: yaw.sin(),
            cos_yaw: yaw.cos(),
            sin_pitch: pitch.sin(),
            cos_pitch: pitch.cos(),
            cam_dist: 3.10,
            focal: (h as f32) * 1.24,
            cx: (w as f32) * 0.50,
            cy: (h as f32) * 0.51,
        }
    }

    /// Projects world (x, y, z) to screen (sx, sy, depth).
    /// Larger `depth` = farther from camera.
    fn project(&self, x: f32, y: f32, z: f32) -> (f32, f32, f32) {
        // Rotate around Z axis by yaw
        let xr = x * self.cos_yaw - y * self.sin_yaw;
        let yr = x * self.sin_yaw + y * self.cos_yaw;
        // Tilt by pitch (looking from -Y toward +Y, +Z is up)
        let yc = yr * self.cos_pitch + z * self.sin_pitch;
        let zc = -yr * self.sin_pitch + z * self.cos_pitch;

        let depth = (self.cam_dist + yc).max(0.25);
        let inv = self.focal / depth;
        let sx = self.cx + xr * inv;
        let sy = self.cy - zc * inv;
        (sx, sy, depth)
    }
}

#[derive(Clone, Copy)]
struct Vertex3D {
    sx: f32,
    sy: f32,
    depth: f32,
    z_mm: f32,
    shade: f32,
}

fn render_3d_surface(
    mesh: &BedMeshState,
    mat: &[Vec<f32>],
    opts: &HeightmapOptions,
) -> (Image, HoverReadout, Vec<AxisLabel>) {
    let w = HEIGHTMAP_W;
    let h = HEIGHTMAP_H;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let pixels = buf.make_mut_slice();
    let mut zbuf = vec![f32::INFINITY; (w * h) as usize];
    let mut labels: Vec<AxisLabel> = Vec::with_capacity(20);

    // Clean flat neutral dark canvas (seamless with Well background)
    let bg = bg_pixel(opts.dark_mode);
    for px in pixels.iter_mut() {
        *px = bg;
    }

    let rows = mat.len();
    let cols = mat[0].len();
    let (min_z, max_z, mean_z, _min_rc, _max_rc) = matrix_min_max_mean(mat);
    let (bmin, bmax) = mesh.effective_bounds(opts.bed_x, opts.bed_y);

    // Physical Z coordinate box: 1.0x = ±1.0 mm (like Mainsail), 2.0x = ±0.5 mm, 0.5x = ±2.0 mm
    let z_max_mm = (1.0 / opts.z_scale.clamp(0.4, 4.0)).max(0.1);
    let z_box_half = 0.82f32; // tall, bold 3D box so bed curvature pops clearly
    let z_to_world = |z_mm: f32| -> f32 { (z_mm / z_max_mm).clamp(-1.15, 1.15) * z_box_half };
    let z_floor = -z_box_half;
    let z_ceil = z_box_half;

    let cam = Cam3D::new(w, h, opts.yaw_deg, opts.pitch_deg);

    // Determine which two vertical walls are the FAR (back) walls for current camera yaw
    let back_x = if cam.sin_yaw >= 0.0 { 1.0f32 } else { -1.0f32 };
    let back_y = if cam.cos_yaw >= 0.0 { 1.0f32 } else { -1.0f32 };
    let front_x = -back_x;
    let front_y = -back_y;

    // 1. Draw 3D coordinate bounding box (floor + two back walls) with anti-aliased lines
    let axis_col = if opts.dark_mode {
        Rgba8Pixel::new(100, 106, 118, 215)
    } else {
        Rgba8Pixel::new(120, 130, 145, 220)
    };
    let grid_col = if opts.dark_mode {
        Rgba8Pixel::new(66, 72, 82, 135)
    } else {
        Rgba8Pixel::new(182, 190, 202, 165)
    };

    // Choose clean 50 mm ticks (or 25/100 mm depending on bed span)
    let make_ticks = |lo: f32, hi: f32| -> Vec<(f32, f32)> {
        let span = (hi - lo).max(1.0);
        let step = if span <= 120.0 {
            25.0
        } else if span <= 320.0 {
            50.0
        } else {
            100.0
        };
        let mut out = Vec::new();
        let first = (lo / step).ceil() * step;
        let mut v = first;
        while v <= hi + 0.01 {
            let u = ((v - lo) / span).clamp(0.0, 1.0);
            out.push((-1.0 + 2.0 * u, v));
            v += step;
        }
        out
    };
    let x_ticks = make_ticks(bmin[0], bmax[0]);
    let y_ticks = make_ticks(bmin[1], bmax[1]);

    // Floor outer box + interior tick grid lines
    draw_line_3d(pixels, &mut zbuf, w, h, &cam, (-1.0, -1.0, z_floor), (1.0, -1.0, z_floor), axis_col, 0.0, false);
    draw_line_3d(pixels, &mut zbuf, w, h, &cam, (-1.0, 1.0, z_floor), (1.0, 1.0, z_floor), axis_col, 0.0, false);
    draw_line_3d(pixels, &mut zbuf, w, h, &cam, (-1.0, -1.0, z_floor), (-1.0, 1.0, z_floor), axis_col, 0.0, false);
    draw_line_3d(pixels, &mut zbuf, w, h, &cam, (1.0, -1.0, z_floor), (1.0, 1.0, z_floor), axis_col, 0.0, false);
    for &(wx, _) in &x_ticks {
        draw_line_3d(pixels, &mut zbuf, w, h, &cam, (wx, -1.0, z_floor), (wx, 1.0, z_floor), grid_col, 0.0, false);
        draw_line_3d(pixels, &mut zbuf, w, h, &cam, (wx, back_y, z_floor), (wx, back_y, z_ceil), grid_col, 0.0, false);
    }
    for &(wy, _) in &y_ticks {
        draw_line_3d(pixels, &mut zbuf, w, h, &cam, (-1.0, wy, z_floor), (1.0, wy, z_floor), grid_col, 0.0, false);
        draw_line_3d(pixels, &mut zbuf, w, h, &cam, (back_x, wy, z_floor), (back_x, wy, z_ceil), grid_col, 0.0, false);
    }

    // Back-wall horizontal Z grid lines at -1.0, -0.5, 0.0, +0.5, +1.0 * z_max_mm
    for &frac in &[-1.0f32, -0.5, 0.0, 0.5, 1.0] {
        let wz = frac * z_box_half;
        let col = if frac.abs() > 0.99 { axis_col } else { grid_col };
        draw_line_3d(pixels, &mut zbuf, w, h, &cam, (-1.0, back_y, wz), (1.0, back_y, wz), col, 0.0, false);
        draw_line_3d(pixels, &mut zbuf, w, h, &cam, (back_x, -1.0, wz), (back_x, 1.0, wz), col, 0.0, false);
    }
    // 3 vertical back-wall corner edges
    for &(cx, cy) in &[(back_x, back_y), (back_x, front_y), (front_x, back_y)] {
        draw_line_3d(pixels, &mut zbuf, w, h, &cam, (cx, cy, z_floor), (cx, cy, z_ceil), axis_col, 0.0, false);
    }

    // Project crisp native Slint vector axis labels (ZERO pixelation, ZERO overlap!)
    let mut push_label = |sx: f32, sy: f32, text: String, is_title: bool| {
        let xf = sx / w as f32;
        let yf = sy / h as f32;
        if xf > 0.02 && xf < 0.98 && yf > 0.03 && yf < 0.97 {
            labels.push(AxisLabel {
                text,
                x_frac: xf,
                y_frac: yf,
                is_title,
            });
        }
    };

    // Z-axis ticks on whichever outer vertical back-wall edge is farthest left on screen
    let (e1x, _, _) = cam.project(back_x, front_y, 0.0);
    let (e2x, _, _) = cam.project(front_x, back_y, 0.0);
    let (zx, zy) = if e1x <= e2x {
        (back_x, front_y)
    } else {
        (front_x, back_y)
    };
    for &frac in &[-1.0f32, -0.5, 0.0, 0.5, 1.0] {
        let val = frac * z_max_mm;
        let lbl = if val.abs() < 0.005 {
            "0".to_string()
        } else if (val - val.round()).abs() < 0.02 {
            format!("{:.0}", val)
        } else if (val * 10.0 - (val * 10.0).round()).abs() < 0.05 {
            format!("{:.1}", val)
        } else {
            format!("{:.2}", val)
        };
        let (sx, sy, _) = cam.project(zx, zy, frac * z_box_half);
        push_label(sx - 24.0, sy, lbl, false);
    }
    let (ztx, zty, _) = cam.project(zx, zy, 0.0);
    push_label(ztx - 54.0, zty, "Z".into(), true);

    // X-axis ticks along front_y edge (well outside box) + X title further out
    for &(wx, val) in &x_ticks {
        let (sx, sy, _) = cam.project(wx, front_y * 1.13, z_floor);
        push_label(sx, sy + 6.0, format!("{:.0}", val), false);
    }
    let (xtx, xty, _) = cam.project(0.0, front_y * 1.38, z_floor);
    push_label(xtx, xty + 10.0, "X".into(), true);

    // Y-axis ticks along front_x edge (well outside box) + Y title further out
    for &(wy, val) in &y_ticks {
        let (sx, sy, _) = cam.project(front_x * 1.13, wy, z_floor);
        push_label(sx, sy + 6.0, format!("{:.0}", val), false);
    }
    let (ytx, yty, _) = cam.project(front_x * 1.38, 0.0, z_floor);
    push_label(ytx, yty + 10.0, "Y".into(), true);

    // 2. Build fine subdivided surface grid for silky-smooth terrain
    let sub_c = (cols.saturating_sub(1) * 4).clamp(24, 56);
    let sub_r = (rows.saturating_sub(1) * 4).clamp(24, 56);

    let mut verts = vec![
        Vertex3D { sx: 0.0, sy: 0.0, depth: 0.0, z_mm: 0.0, shade: 1.0 };
        (sub_r + 1) * (sub_c + 1)
    ];

    // Soft directional light vector (normalized)
    let lx = -0.35f32;
    let ly = -0.30f32;
    let lz = 0.89f32;

    let du = 1.0 / sub_c as f32;
    let dv = 1.0 / sub_r as f32;

    for r in 0..=sub_r {
        let v = r as f32 * dv;
        let wy = -1.0 + 2.0 * v;
        for c in 0..=sub_c {
            let u = c as f32 * du;
            let wx = -1.0 + 2.0 * u;
            let z_mm = sample_bilinear(mat, u, v);
            let wz = z_to_world(z_mm);

            // Central-difference surface normal for gentle shading
            let zl = z_to_world(sample_bilinear(mat, (u - du).max(0.0), v));
            let zr = z_to_world(sample_bilinear(mat, (u + du).min(1.0), v));
            let zb = z_to_world(sample_bilinear(mat, u, (v - dv).max(0.0)));
            let zt = z_to_world(sample_bilinear(mat, u, (v + dv).min(1.0)));

            let dzdx = (zr - zl) / (4.0 * du);
            let dzdy = (zt - zb) / (4.0 * dv);
            let nx = -dzdx;
            let ny = -dzdy;
            let nz = 1.0f32;
            let nlen = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-5);
            let ndotl = ((nx * lx + ny * ly + nz * lz) / nlen).clamp(0.0, 1.0);
            let shade = 0.70 + 0.34 * ndotl;

            let (sx, sy, depth) = cam.project(wx, wy, wz);
            verts[r * (sub_c + 1) + c] = Vertex3D { sx, sy, depth, z_mm, shade };
        }
    }

    // Adaptive contour spacing (when user enables optional contours)
    let range = (max_z - min_z).max(0.01);
    let contour_step = if range <= 0.14 {
        0.025
    } else if range <= 0.45 {
        0.05
    } else {
        0.10
    };

    // Rasterize surface triangles with Z-buffer + per-pixel RdYlBu colormap scaled to min_z..max_z
    for r in 0..sub_r {
        for c in 0..sub_c {
            let i00 = r * (sub_c + 1) + c;
            let i10 = i00 + 1;
            let i01 = i00 + (sub_c + 1);
            let i11 = i01 + 1;
            raster_tri(
                pixels, &mut zbuf, w, h,
                verts[i00], verts[i10], verts[i11],
                min_z, max_z, opts.show_contours, contour_step,
            );
            raster_tri(
                pixels, &mut zbuf, w, h,
                verts[i00], verts[i11], verts[i01],
                min_z, max_z, opts.show_contours, contour_step,
            );
        }
    }

    // 3. Crisp dark charcoal probe wireframe grid (like Mainsail ECharts)
    if opts.show_wireframe {
        let wire_col = if opts.dark_mode {
            Rgba8Pixel::new(16, 20, 26, 145)
        } else {
            Rgba8Pixel::new(20, 26, 36, 130)
        };
        let bias = -0.008;
        // Rows
        for r in 0..rows {
            let v = if rows > 1 { r as f32 / (rows - 1) as f32 } else { 0.5 };
            let wy = -1.0 + 2.0 * v;
            for c in 0..cols.saturating_sub(1) {
                let u0 = c as f32 / (cols - 1).max(1) as f32;
                let u1 = (c + 1) as f32 / (cols - 1).max(1) as f32;
                let z0 = z_to_world(mat[r][c]);
                let z1 = z_to_world(mat[r][c + 1]);
                draw_line_3d(
                    pixels, &mut zbuf, w, h, &cam,
                    (-1.0 + 2.0 * u0, wy, z0),
                    (-1.0 + 2.0 * u1, wy, z1),
                    wire_col, bias, true,
                );
            }
        }
        // Columns
        for c in 0..cols {
            let u = if cols > 1 { c as f32 / (cols - 1) as f32 } else { 0.5 };
            let wx = -1.0 + 2.0 * u;
            for r in 0..rows.saturating_sub(1) {
                let v0 = r as f32 / (rows - 1).max(1) as f32;
                let v1 = (r + 1) as f32 / (rows - 1).max(1) as f32;
                let z0 = z_to_world(mat[r][c]);
                let z1 = z_to_world(mat[r + 1][c]);
                draw_line_3d(
                    pixels, &mut zbuf, w, h, &cam,
                    (wx, -1.0 + 2.0 * v0, z0),
                    (wx, -1.0 + 2.0 * v1, z1),
                    wire_col, bias, true,
                );
            }
        }
    }

    // 4. Optional translucent Z = 0.000 mm flat reference plane (depth-tested against mesh!)
    if opts.show_zero_plane {
        let p00 = cam.project(-1.0, -1.0, 0.0);
        let p10 = cam.project(1.0, -1.0, 0.0);
        let p11 = cam.project(1.0, 1.0, 0.0);
        let p01 = cam.project(-1.0, 1.0, 0.0);
        let plane_fill = if opts.dark_mode {
            Rgba8Pixel::new(148, 163, 184, 42)
        } else {
            Rgba8Pixel::new(51, 65, 85, 36)
        };
        raster_translucent_tri(pixels, &zbuf, w, h, p00, p10, p11, plane_fill);
        raster_translucent_tri(pixels, &zbuf, w, h, p00, p11, p01, plane_fill);

        let zero_border = if opts.dark_mode {
            Rgba8Pixel::new(180, 190, 204, 155)
        } else {
            Rgba8Pixel::new(71, 85, 105, 165)
        };
        let zero_grid = if opts.dark_mode {
            Rgba8Pixel::new(148, 163, 184, 70)
        } else {
            Rgba8Pixel::new(71, 85, 105, 70)
        };
        for i in 0..=4 {
            let t = -1.0 + 2.0 * (i as f32 / 4.0);
            let col = if i == 0 || i == 4 { zero_border } else { zero_grid };
            draw_line_3d(pixels, &mut zbuf, w, h, &cam, (-1.0, t, 0.0), (1.0, t, 0.0), col, -0.004, true);
            draw_line_3d(pixels, &mut zbuf, w, h, &cam, (t, -1.0, 0.0), (t, 1.0, 0.0), col, -0.004, true);
        }
    }

    let rc_to_world = |r: usize, c: usize| -> (f32, f32, f32) {
        let u = if cols > 1 { c as f32 / (cols - 1) as f32 } else { 0.5 };
        let v = if rows > 1 { r as f32 / (rows - 1) as f32 } else { 0.5 };
        (-1.0 + 2.0 * u, -1.0 + 2.0 * v, z_to_world(mat[r][c]))
    };

    // 5. Hover nearest-probe-point picking & clean highlight reticle
    let mut hover = HoverReadout::default();
    if let Some((hu, hv)) = opts.hover_uv {
        let hx = hu * w as f32;
        let hy = hv * h as f32;
        let mut best_dist2 = 34.0f32 * 34.0f32;
        let mut best: Option<(usize, usize, f32, f32)> = None;
        for r in 0..rows {
            for c in 0..cols {
                let (wx, wy, wz) = rc_to_world(r, c);
                let (sx, sy, _) = cam.project(wx, wy, wz);
                let dx = sx - hx;
                let dy = sy - hy;
                let d2 = dx * dx + dy * dy;
                if d2 < best_dist2 {
                    best_dist2 = d2;
                    best = Some((r, c, sx, sy));
                }
            }
        }
        if let Some((r, c, sx, sy)) = best {
            let u = if cols > 1 { c as f32 / (cols - 1) as f32 } else { 0.5 };
            let v = if rows > 1 { r as f32 / (rows - 1) as f32 } else { 0.5 };
            let z_mm = mat[r][c];
            hover = HoverReadout {
                active: true,
                x_mm: bmin[0] + u * (bmax[0] - bmin[0]),
                y_mm: bmin[1] + v * (bmax[1] - bmin[1]),
                z_mm,
                delta_mean: z_mm - mean_z,
                row: r,
                col: c,
            };
            draw_ring(pixels, w, h, sx as i32, sy as i32, 8, Rgba8Pixel::new(255, 255, 255, 255));
            draw_ring(pixels, w, h, sx as i32, sy as i32, 6, Rgba8Pixel::new(15, 23, 42, 230));
            draw_disc(pixels, w, h, sx as i32, sy as i32, 3, Rgba8Pixel::new(255, 255, 255, 255));
        }
    }

    (Image::from_rgba8(buf), hover, labels)
}
pub fn map_2d_uv_to_bed_xy(
    mesh: &BedMeshState,
    opts: &HeightmapOptions,
    u: f32,
    v: f32,
) -> Option<(f32, f32)> {
    let w = HEIGHTMAP_W;
    let h = HEIGHTMAP_H;
    let (bmin, bmax) = mesh.effective_bounds(opts.bed_x, opts.bed_y);
    let aspect = ((bmax[0] - bmin[0]).max(10.0)) / ((bmax[1] - bmin[1]).max(10.0));
    let pad_y = 22u32;
    let avail_h = h - pad_y * 2;
    let avail_w = w - 40;
    let (plot_w, plot_h) = if (avail_h as f32 * aspect) <= avail_w as f32 {
        (((avail_h as f32 * aspect).round() as u32).max(2), avail_h.max(2))
    } else {
        (avail_w.max(2), ((avail_w as f32 / aspect).round() as u32).max(2))
    };
    let ox = (w - plot_w) / 2;
    let oy = (h - plot_h) / 2;
    let px = (u * w as f32).round() as i32;
    let py = (v * h as f32).round() as i32;
    if px < ox as i32 || px >= (ox + plot_w) as i32 || py < oy as i32 || py >= (oy + plot_h) as i32
    {
        return None;
    }
    let nu = (px - ox as i32) as f32 / (plot_w - 1).max(1) as f32;
    let nv = 1.0 - ((py - oy as i32) as f32 / (plot_h - 1).max(1) as f32);
    Some((
        bmin[0] + nu * (bmax[0] - bmin[0]),
        bmin[1] + nv * (bmax[1] - bmin[1]),
    ))
}

/// Tiny crisp 3x5 bitmap font renderer for 2D numeric Z-value overlays.
fn draw_mini_text(pixels: &mut [Rgba8Pixel], w: u32, h: u32, cx: i32, cy: i32, text: &str) {
    let total_w = (text.len() as i32) * 4 - 1;
    let start_x = cx - total_w / 2;
    let start_y = cy - 2;
    // Subtle dark backing pill for legibility over bright heatmap colors
    for y in (start_y - 1)..=(start_y + 5) {
        for x in (start_x - 2)..=(start_x + total_w + 1) {
            if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 {
                blend_px(pixels, w, x as u32, y as u32, Rgba8Pixel::new(10, 14, 22, 165));
            }
        }
    }
    let fg = Rgba8Pixel::new(248, 250, 252, 245);
    for (idx, ch) in text.chars().enumerate() {
        let glyph: [u8; 5] = match ch {
            '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
            '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
            '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
            '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
            '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
            '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
            '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
            '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
            '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
            '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
            '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
            '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
            '.' => [0b000, 0b000, 0b000, 0b000, 0b010],
            _ => [0, 0, 0, 0, 0],
        };
        let gx = start_x + (idx as i32) * 4;
        for (ry, row_bits) in glyph.iter().enumerate() {
            for rx in 0..3 {
                if (row_bits >> (2 - rx)) & 1 == 1 {
                    let px = gx + rx;
                    let py = start_y + ry as i32;
                    if px >= 0 && py >= 0 && px < w as i32 && py < h as i32 {
                        pixels[(py as u32 * w + px as u32) as usize] = fg;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2D Top-Down Diagnostic Renderer (True Aspect, Contours, Crosshair, Nozzle)
// ---------------------------------------------------------------------------

fn render_2d_topdown(
    mesh: &BedMeshState,
    mat: &[Vec<f32>],
    opts: &HeightmapOptions,
) -> (Image, HoverReadout) {
    let w = HEIGHTMAP_W;
    let h = HEIGHTMAP_H;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let pixels = buf.make_mut_slice();
    let bg = bg_pixel(opts.dark_mode);
    for px in pixels.iter_mut() {
        *px = bg;
    }

    let rows = mat.len();
    let cols = mat[0].len();
    let (min_z, max_z, mean_z, min_rc, max_rc) = matrix_min_max_mean(mat);
    let abs_max = min_z.abs().max(max_z.abs()).max(0.05);
    let range = (max_z - min_z).max(0.01);
    let contour_step = if range <= 0.14 {
        0.025
    } else if range <= 0.45 {
        0.05
    } else {
        0.10
    };

    let (bmin, bmax) = mesh.effective_bounds(opts.bed_x, opts.bed_y);
    let aspect = ((bmax[0] - bmin[0]).max(10.0)) / ((bmax[1] - bmin[1]).max(10.0));

    let pad_y = 22u32;
    let avail_h = h - pad_y * 2;
    let avail_w = w - 40;
    let (plot_w, plot_h) = if (avail_h as f32 * aspect) <= avail_w as f32 {
        (((avail_h as f32 * aspect).round() as u32).max(2), avail_h.max(2))
    } else {
        (avail_w.max(2), ((avail_w as f32 / aspect).round() as u32).max(2))
    };
    let ox = (w - plot_w) / 2;
    let oy = (h - plot_h) / 2;

    for py in 0..plot_h {
        let v = 1.0 - (py as f32 / (plot_h - 1).max(1) as f32);
        for px in 0..plot_w {
            let u = px as f32 / (plot_w - 1).max(1) as f32;
            let z = sample_bilinear(mat, u, v);
            let norm = (z / abs_max).clamp(-1.0, 1.0);
            let mut rgb = diverging_colormap(norm);

            if opts.show_contours {
                let cval = (z / contour_step).fract().abs();
                if cval < 0.045 || cval > 0.955 {
                    rgb[0] = (rgb[0] as u16 * 80 / 100) as u8;
                    rgb[1] = (rgb[1] as u16 * 80 / 100) as u8;
                    rgb[2] = (rgb[2] as u16 * 80 / 100) as u8;
                }
            }
            if opts.show_zero_plane && z.abs() < contour_step * 0.08 {
                rgb[0] = lerp_u8(rgb[0], 255, 0.55);
                rgb[1] = lerp_u8(rgb[1], 255, 0.55);
                rgb[2] = lerp_u8(rgb[2], 255, 0.55);
            }

            pixels[((oy + py) * w + (ox + px)) as usize] =
                Rgba8Pixel::new(rgb[0], rgb[1], rgb[2], 255);
        }
    }

    // Optional probe grid lines + dots
    if opts.show_wireframe {
        let gcol = Rgba8Pixel::new(255, 255, 255, 58);
        for r in 0..rows {
            let v = if rows > 1 { r as f32 / (rows - 1) as f32 } else { 0.5 };
            let gy = oy + ((1.0 - v) * (plot_h - 1) as f32).round() as u32;
            for x in ox..(ox + plot_w) {
                blend_px(pixels, w, x, gy, gcol);
            }
        }
        for c in 0..cols {
            let u = if cols > 1 { c as f32 / (cols - 1) as f32 } else { 0.5 };
            let gx = ox + (u * (plot_w - 1) as f32).round() as u32;
            for y in oy..(oy + plot_h) {
                blend_px(pixels, w, gx, y, gcol);
            }
        }
        for r in 0..rows {
            let v = if rows > 1 { r as f32 / (rows - 1) as f32 } else { 0.5 };
            let gy = oy + ((1.0 - v) * (plot_h - 1) as f32).round() as u32;
            for c in 0..cols {
                let u = if cols > 1 { c as f32 / (cols - 1) as f32 } else { 0.5 };
                let gx = ox + (u * (plot_w - 1) as f32).round() as u32;
                draw_disc(pixels, w, h, gx as i32, gy as i32, 2, Rgba8Pixel::new(255, 255, 255, 200));
            }
        }
    }

    // Optional 2D numeric Z-value labels on probe points (subsampled cleanly if grid > 9x9)
    if opts.show_values {
        let step_r = (rows / 7).max(1);
        let step_c = (cols / 7).max(1);
        for r in (0..rows).step_by(step_r) {
            for c in (0..cols).step_by(step_c) {
                let u = if cols > 1 { c as f32 / (cols - 1) as f32 } else { 0.5 };
                let v = if rows > 1 { r as f32 / (rows - 1) as f32 } else { 0.5 };
                let gx = (ox as f32 + u * (plot_w - 1) as f32).round() as i32;
                let gy = (oy as f32 + (1.0 - v) * (plot_h - 1) as f32).round() as i32;
                let txt = format!("{:+.2}", mat[r][c]);
                draw_mini_text(pixels, w, h, gx, gy - 9, &txt);
            }
        }
    }

    // Crisp outer frame + bright FRONT edge bar at bottom
    let frame_col = if opts.dark_mode {
        Rgba8Pixel::new(71, 85, 105, 220)
    } else {
        Rgba8Pixel::new(100, 116, 139, 220)
    };
    let front_col = Rgba8Pixel::new(56, 189, 248, 255);
    for x in ox..(ox + plot_w) {
        pixels[(oy * w + x) as usize] = frame_col;
        for dy in 0..3 {
            let yy = (oy + plot_h - 1 + dy).min(h - 1);
            pixels[(yy * w + x) as usize] = front_col;
        }
    }
    for y in oy..(oy + plot_h) {
        pixels[(y * w + ox) as usize] = frame_col;
        pixels[(y * w + (ox + plot_w - 1)) as usize] = frame_col;
    }

    // Peak (MAX) and Valley (MIN) reticles
    let rc_to_px = |r: usize, c: usize| -> (i32, i32) {
        let u = if cols > 1 { c as f32 / (cols - 1) as f32 } else { 0.5 };
        let v = if rows > 1 { r as f32 / (rows - 1) as f32 } else { 0.5 };
        (
            (ox as f32 + u * (plot_w - 1) as f32).round() as i32,
            (oy as f32 + (1.0 - v) * (plot_h - 1) as f32).round() as i32,
        )
    };
    let (mx, my) = rc_to_px(max_rc.0, max_rc.1);
    draw_ring(pixels, w, h, mx, my, 8, Rgba8Pixel::new(255, 255, 255, 245));
    draw_ring(pixels, w, h, mx, my, 6, Rgba8Pixel::new(244, 63, 94, 255));
    let (lx, ly) = rc_to_px(min_rc.0, min_rc.1);
    draw_ring(pixels, w, h, lx, ly, 8, Rgba8Pixel::new(255, 255, 255, 245));
    draw_ring(pixels, w, h, lx, ly, 6, Rgba8Pixel::new(59, 130, 246, 255));

    // Live toolhead crosshair
    if let Some([tx, ty]) = opts.toolhead_xy {
        if bmax[0] > bmin[0] && bmax[1] > bmin[1] {
            let u = ((tx - bmin[0]) / (bmax[0] - bmin[0])).clamp(0.0, 1.0);
            let v = ((ty - bmin[1]) / (bmax[1] - bmin[1])).clamp(0.0, 1.0);
            let gx = (ox as f32 + u * (plot_w - 1) as f32).round() as i32;
            let gy = (oy as f32 + (1.0 - v) * (plot_h - 1) as f32).round() as i32;
            draw_ring(pixels, w, h, gx, gy, 7, Rgba8Pixel::new(250, 204, 21, 250));
            draw_disc(pixels, w, h, gx, gy, 3, Rgba8Pixel::new(255, 255, 255, 255));
        }
    }

    // Hover crosshair & exact bilinear readout
    let mut hover = HoverReadout::default();
    if let Some((hu, hv)) = opts.hover_uv {
        let hx = (hu * w as f32).round() as i32;
        let hy = (hv * h as f32).round() as i32;
        if hx >= ox as i32
            && hx < (ox + plot_w) as i32
            && hy >= oy as i32
            && hy < (oy + plot_h) as i32
        {
            let u = (hx - ox as i32) as f32 / (plot_w - 1).max(1) as f32;
            let v = 1.0 - ((hy - oy as i32) as f32 / (plot_h - 1).max(1) as f32);
            let z_mm = sample_bilinear(mat, u, v);
            let col = ((u * (cols - 1) as f32).round() as usize).min(cols - 1);
            let row = ((v * (rows - 1) as f32).round() as usize).min(rows - 1);
            hover = HoverReadout {
                active: true,
                x_mm: bmin[0] + u * (bmax[0] - bmin[0]),
                y_mm: bmin[1] + v * (bmax[1] - bmin[1]),
                z_mm,
                delta_mean: z_mm - mean_z,
                row,
                col,
            };

            let guide = Rgba8Pixel::new(255, 255, 255, 130);
            for x in ox..(ox + plot_w) {
                blend_px(pixels, w, x, hy as u32, guide);
            }
            for y in oy..(oy + plot_h) {
                blend_px(pixels, w, hx as u32, y, guide);
            }
            draw_ring(pixels, w, h, hx, hy, 7, Rgba8Pixel::new(255, 255, 255, 255));
            draw_disc(pixels, w, h, hx, hy, 3, Rgba8Pixel::new(15, 23, 42, 240));
        }
    }

    (Image::from_rgba8(buf), hover)
}

// ---------------------------------------------------------------------------
// Software 3D Rasterization Primitives
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn raster_tri(
    pixels: &mut [Rgba8Pixel],
    zbuf: &mut [f32],
    w: u32,
    h: u32,
    v0: Vertex3D,
    v1: Vertex3D,
    v2: Vertex3D,
    min_z: f32,
    max_z: f32,
    show_contours: bool,
    contour_step: f32,
) {
    let min_x = v0.sx.min(v1.sx).min(v2.sx).floor().max(0.0) as i32;
    let max_x = v0.sx.max(v1.sx).max(v2.sx).ceil().min((w - 1) as f32) as i32;
    let min_y = v0.sy.min(v1.sy).min(v2.sy).floor().max(0.0) as i32;
    let max_y = v0.sy.max(v1.sy).max(v2.sy).ceil().min((h - 1) as f32) as i32;

    let area = edge_fn(v0.sx, v0.sy, v1.sx, v1.sy, v2.sx, v2.sy);
    if area.abs() < 1e-4 {
        return;
    }
    let inv_area = 1.0 / area;
    let span = (max_z - min_z).max(0.005);

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        let row_off = (py as u32 * w) as usize;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let w0 = edge_fn(v1.sx, v1.sy, v2.sx, v2.sy, fx, fy) * inv_area;
            let w1 = edge_fn(v2.sx, v2.sy, v0.sx, v0.sy, fx, fy) * inv_area;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                continue;
            }
            let depth = w0 * v0.depth + w1 * v1.depth + w2 * v2.depth;
            let idx = row_off + px as usize;
            if depth >= zbuf[idx] {
                continue;
            }
            zbuf[idx] = depth;

            let z_mm = w0 * v0.z_mm + w1 * v1.z_mm + w2 * v2.z_mm;
            let shade = w0 * v0.shade + w1 * v1.shade + w2 * v2.shade;
            // Scale gradient cleanly across min_z..max_z (like Mainsail's Scale gradient)
            let norm = (2.0 * ((z_mm - min_z) / span) - 1.0).clamp(-1.0, 1.0);
            let mut rgb = diverging_colormap(norm);

            if show_contours {
                let cval = (z_mm / contour_step).fract().abs();
                if cval < 0.045 || cval > 0.955 {
                    rgb[0] = (rgb[0] as u16 * 78 / 100) as u8;
                    rgb[1] = (rgb[1] as u16 * 78 / 100) as u8;
                    rgb[2] = (rgb[2] as u16 * 78 / 100) as u8;
                }
            }

            let r = (rgb[0] as f32 * shade).round().clamp(0.0, 255.0) as u8;
            let g = (rgb[1] as f32 * shade).round().clamp(0.0, 255.0) as u8;
            let b = (rgb[2] as f32 * shade).round().clamp(0.0, 255.0) as u8;
            pixels[idx] = Rgba8Pixel::new(r, g, b, 255);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn raster_translucent_tri(
    pixels: &mut [Rgba8Pixel],
    zbuf: &[f32],
    w: u32,
    h: u32,
    p0: (f32, f32, f32),
    p1: (f32, f32, f32),
    p2: (f32, f32, f32),
    color: Rgba8Pixel,
) {
    let min_x = p0.0.min(p1.0).min(p2.0).floor().max(0.0) as i32;
    let max_x = p0.0.max(p1.0).max(p2.0).ceil().min((w - 1) as f32) as i32;
    let min_y = p0.1.min(p1.1).min(p2.1).floor().max(0.0) as i32;
    let max_y = p0.1.max(p1.1).max(p2.1).ceil().min((h - 1) as f32) as i32;

    let area = edge_fn(p0.0, p0.1, p1.0, p1.1, p2.0, p2.1);
    if area.abs() < 1e-4 {
        return;
    }
    let inv_area = 1.0 / area;

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        let row_off = (py as u32 * w) as usize;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let w0 = edge_fn(p1.0, p1.1, p2.0, p2.1, fx, fy) * inv_area;
            let w1 = edge_fn(p2.0, p2.1, p0.0, p0.1, fx, fy) * inv_area;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                continue;
            }
            let depth = w0 * p0.2 + w1 * p1.2 + w2 * p2.2;
            let idx = row_off + px as usize;
            if depth < zbuf[idx] {
                blend_px(pixels, w, px as u32, py as u32, color);
            }
        }
    }
}

#[inline]
fn edge_fn(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    (px - ax) * (by - ay) - (py - ay) * (bx - ax)
}

#[allow(clippy::too_many_arguments)]
fn draw_line_3d(
    pixels: &mut [Rgba8Pixel],
    zbuf: &mut [f32],
    w: u32,
    h: u32,
    cam: &Cam3D,
    a: (f32, f32, f32),
    b: (f32, f32, f32),
    col: Rgba8Pixel,
    depth_bias: f32,
    test_zbuf: bool,
) {
    let (x0, y0, d0) = cam.project(a.0, a.1, a.2);
    let (x1, y1, d1) = cam.project(b.0, b.1, b.2);
    let dx = x1 - x0;
    let dy = y1 - y0;
    let steep = dy.abs() > dx.abs();
    let steps = dx.abs().max(dy.abs()).ceil() as i32;
    if steps <= 0 {
        return;
    }
    let mut plot = |px: i32, py: i32, d: f32, cov: f32| {
        if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
            return;
        }
        let a_cov = (col.a as f32 * cov).round() as u8;
        if a_cov == 0 {
            return;
        }
        let idx = (py as u32 * w + px as u32) as usize;
        if !test_zbuf || d <= zbuf[idx] {
            blend_px(
                pixels,
                w,
                px as u32,
                py as u32,
                Rgba8Pixel::new(col.r, col.g, col.b, a_cov),
            );
        }
    };
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let fx = x0 + dx * t;
        let fy = y0 + dy * t;
        let d = d0 + (d1 - d0) * t + depth_bias;
        if steep {
            let ix = fx.floor() as i32;
            let frac = fx - ix as f32;
            let iy = fy.round() as i32;
            plot(ix, iy, d, 1.0 - frac);
            plot(ix + 1, iy, d, frac);
        } else {
            let iy = fy.floor() as i32;
            let frac = fy - iy as f32;
            let ix = fx.round() as i32;
            plot(ix, iy, d, 1.0 - frac);
            plot(ix, iy + 1, d, frac);
        }
    }
}

fn draw_disc(
    pixels: &mut [Rgba8Pixel],
    w: u32,
    h: u32,
    cx: i32,
    cy: i32,
    r: i32,
    col: Rgba8Pixel,
) {
    let r2 = r * r;
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r2 {
                let x = cx + dx;
                let y = cy + dy;
                if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 {
                    blend_px(pixels, w, x as u32, y as u32, col);
                }
            }
        }
    }
}

fn draw_ring(
    pixels: &mut [Rgba8Pixel],
    w: u32,
    h: u32,
    cx: i32,
    cy: i32,
    r: i32,
    col: Rgba8Pixel,
) {
    let r_out = r * r + r;
    let r_in = (r - 2).max(0) * (r - 2).max(0);
    for dy in -r..=r {
        for dx in -r..=r {
            let d2 = dx * dx + dy * dy;
            if d2 <= r_out && d2 >= r_in {
                let x = cx + dx;
                let y = cy + dy;
                if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 {
                    blend_px(pixels, w, x as u32, y as u32, col);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Exclude Object 2D Bed Map
// ---------------------------------------------------------------------------

/// Renders a 2D Exclude Object bed map showing active, pending, hovered, and excluded part footprints.
pub fn render_exclude_map(
    eo: &ExcludeObjectState,
    min_x: f32,
    min_y: f32,
    bed_x: f32,
    bed_y: f32,
    hovered_name: Option<&str>,
    dark_mode: bool,
) -> Image {
    let w: u32 = 340;
    let h: u32 = 340;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let pixels = buf.make_mut_slice();

    let bg = if dark_mode {
        Rgba8Pixel::new(14, 18, 26, 255)
    } else {
        Rgba8Pixel::new(232, 238, 247, 255)
    };
    for px in pixels.iter_mut() {
        *px = bg;
    }

    // Subtle 6x6 bed grid
    let grid = if dark_mode {
        Rgba8Pixel::new(34, 42, 56, 255)
    } else {
        Rgba8Pixel::new(205, 214, 228, 255)
    };
    for i in 1..6 {
        let gx = (w * i / 6) as usize;
        let gy = (h * i / 6) as usize;
        for y in 0..h as usize {
            pixels[y * w as usize + gx] = grid;
        }
        for x in 0..w as usize {
            pixels[gy * w as usize + x] = grid;
        }
    }

    let bx = bed_x.max(10.0);
    let by = bed_y.max(10.0);

    for obj in &eo.objects {
        let is_excluded = eo.excluded_objects.iter().any(|e| e == &obj.name);
        let is_current = eo.current_object.as_deref() == Some(obj.name.as_str());
        let is_hovered = !is_excluded && hovered_name == Some(obj.name.as_str());

        let (fill, border) = if is_excluded {
            (
                Rgba8Pixel::new(244, 63, 94, 70),
                Rgba8Pixel::new(244, 63, 94, 220),
            )
        } else if is_hovered {
            (
                Rgba8Pixel::new(251, 191, 36, 130),
                Rgba8Pixel::new(251, 191, 36, 255),
            )
        } else if is_current {
            (
                Rgba8Pixel::new(56, 189, 248, 120),
                Rgba8Pixel::new(56, 189, 248, 255),
            )
        } else {
            (
                Rgba8Pixel::new(52, 211, 153, 85),
                Rgba8Pixel::new(52, 211, 153, 215),
            )
        };

        let x0 = (((obj.min_x - min_x) / bx).clamp(0.0, 1.0) * (w - 1) as f32) as u32;
        let x1 = (((obj.max_x - min_x) / bx).clamp(0.0, 1.0) * (w - 1) as f32)
            .max((x0 + 8) as f32)
            .min((w - 1) as f32) as u32;
        let y1 = ((1.0 - ((obj.min_y - min_y) / by).clamp(0.0, 1.0)) * (h - 1) as f32) as u32;
        let y0 = ((1.0 - ((obj.max_y - min_y) / by).clamp(0.0, 1.0)) * (h - 1) as f32)
            .min(y1.saturating_sub(8) as f32) as u32;

        if obj.polygon.len() >= 3 {
            // Fill exact polygon via point-in-polygon over its pixel bounding box
            for y in y0..=y1 {
                let bed_py = min_y + (1.0 - y as f32 / (h - 1) as f32) * by;
                for x in x0..=x1 {
                    let bed_px = min_x + (x as f32 / (w - 1) as f32) * bx;
                    if point_in_polygon(bed_px, bed_py, &obj.polygon) {
                        blend_px(pixels, w, x, y, fill);
                    }
                }
            }
            // Crisp polygon outline
            let n = obj.polygon.len();
            for i in 0..n {
                let p0 = obj.polygon[i];
                let p1 = obj.polygon[(i + 1) % n];
                let px0 = ((p0[0] - min_x) / bx).clamp(0.0, 1.0) * (w - 1) as f32;
                let py0 = (1.0 - ((p0[1] - min_y) / by).clamp(0.0, 1.0)) * (h - 1) as f32;
                let px1 = ((p1[0] - min_x) / bx).clamp(0.0, 1.0) * (w - 1) as f32;
                let py1 = (1.0 - ((p1[1] - min_y) / by).clamp(0.0, 1.0)) * (h - 1) as f32;
                draw_line_2d(pixels, w, h, px0, py0, px1, py1, border);
            }
        } else {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let on_edge = x == x0 || x == x1 || y == y0 || y == y1
                        || (is_hovered && (x == x0 + 1 || x + 1 == x1 || y == y0 + 1 || y + 1 == y1));
                    let c = if on_edge { border } else { fill };
                    blend_px(pixels, w, x, y, c);
                }
            }
        }
    }

    Image::from_rgba8(buf)
}

fn draw_line_2d(
    pixels: &mut [Rgba8Pixel],
    w: u32,
    h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    col: Rgba8Pixel,
) {
    let steps = (x1 - x0).abs().max((y1 - y0).abs()).ceil().max(1.0) as i32;
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = (x0 + (x1 - x0) * t).round() as i32;
        let y = (y0 + (y1 - y0) * t).round() as i32;
        if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
            blend_px(pixels, w, x as u32, y as u32, col);
        }
    }
}

/// Ray-casting point-in-polygon test in bed coordinates.
pub fn point_in_polygon(px: f32, py: f32, poly: &[[f32; 2]]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let xi = poly[i][0];
        let yi = poly[i][1];
        let xj = poly[j][0];
        let yj = poly[j][1];
        let intersect =
            ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / ((yj - yi) + 1e-12) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Hit-tests normalized `(u, v)` in `[0, 1]` on the Exclude Object 2D bed map.
/// Ignores already-excluded objects, checks exact polygon first (smallest bbox area wins),
/// then falls back to smallest-area AABB for center-only objects.
pub fn hit_test_exclude_object(
    eo: &ExcludeObjectState,
    u: f32,
    v: f32,
    min_x: f32,
    min_y: f32,
    bed_x: f32,
    bed_y: f32,
) -> Option<String> {
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    let bx = bed_x.max(10.0);
    let by = bed_y.max(10.0);
    let px = min_x + u * bx;
    let py = min_y + (1.0 - v) * by;

    let mut best_poly: Option<(f32, &str)> = None;
    let mut best_aabb: Option<(f32, &str)> = None;

    for obj in &eo.objects {
        if eo.excluded_objects.iter().any(|e| e == &obj.name) {
            continue;
        }
        let area = ((obj.max_x - obj.min_x).max(1.0)) * ((obj.max_y - obj.min_y).max(1.0));
        if obj.polygon.len() >= 3 {
            if point_in_polygon(px, py, &obj.polygon) {
                if best_poly.map(|(a, _)| area < a).unwrap_or(true) {
                    best_poly = Some((area, obj.name.as_str()));
                }
            }
        } else if px >= obj.min_x && px <= obj.max_x && py >= obj.min_y && py <= obj.max_y {
            if best_aabb.map(|(a, _)| area < a).unwrap_or(true) {
                best_aabb = Some((area, obj.name.as_str()));
            }
        }
    }

    best_poly
        .or(best_aabb)
        .map(|(_, name)| name.to_string())
}

/// Computes `active − baseline` bed mesh delta by bilinearly resampling `baseline` onto `active`'s
/// grid points strictly within their `(X, Y)` intersection (safe for Adaptive/KAMP meshes).
/// Returns an error if fewer than 2×2 grid points overlap.
pub fn compute_mesh_delta(
    active: &BedMeshState,
    baseline_name: &str,
    bed_x: f32,
    bed_y: f32,
) -> Result<BedMeshState, String> {
    let a_mat = if !active.probed_matrix.is_empty() {
        &active.probed_matrix
    } else {
        &active.matrix
    };
    if a_mat.len() < 2 || a_mat[0].len() < 2 {
        return Err("Active bed mesh is empty".into());
    }
    let b_mat = active
        .profile_matrices
        .get(baseline_name)
        .ok_or_else(|| format!("Profile \"{baseline_name}\" has no stored matrix"))?;
    if b_mat.len() < 2 || b_mat[0].len() < 2 {
        return Err(format!("Profile \"{baseline_name}\" matrix is too small"));
    }

    let (a_min, a_max) = active.effective_bounds(bed_x, bed_y);
    let (b_min, b_max) = active
        .profile_bounds
        .get(baseline_name)
        .copied()
        .unwrap_or((a_min, a_max));

    let a_rows = a_mat.len();
    let a_cols = a_mat[0].len();
    let b_rows = b_mat.len();
    let b_cols = b_mat[0].len();

    let b_span_x = (b_max[0] - b_min[0]).max(1e-3);
    let b_span_y = (b_max[1] - b_min[1]).max(1e-3);

    // Filter active grid columns and rows that fall inside baseline's (X, Y) bounds
    let mut kept_cols: Vec<(usize, f32)> = Vec::new();
    for c in 0..a_cols {
        let fx = c as f32 / (a_cols - 1) as f32;
        let x = a_min[0] + fx * (a_max[0] - a_min[0]);
        if x >= b_min[0] - 0.5 && x <= b_max[0] + 0.5 {
            kept_cols.push((c, x));
        }
    }
    let mut kept_rows: Vec<(usize, f32)> = Vec::new();
    for r in 0..a_rows {
        let fy = r as f32 / (a_rows - 1) as f32;
        let y = a_min[1] + fy * (a_max[1] - a_min[1]);
        if y >= b_min[1] - 0.5 && y <= b_max[1] + 0.5 {
            kept_rows.push((r, y));
        }
    }

    if kept_rows.len() < 2 || kept_cols.len() < 2 {
        return Err("No overlapping region between active mesh and baseline profile".into());
    }

    let sample_b = |x: f32, y: f32| -> f32 {
        let u = ((x - b_min[0]) / b_span_x).clamp(0.0, 1.0) * (b_cols - 1) as f32;
        let v = ((y - b_min[1]) / b_span_y).clamp(0.0, 1.0) * (b_rows - 1) as f32;
        let c0 = (u.floor() as usize).min(b_cols - 2);
        let r0 = (v.floor() as usize).min(b_rows - 2);
        let du = u - c0 as f32;
        let dv = v - r0 as f32;
        let z00 = b_mat[r0][c0];
        let z10 = b_mat[r0][c0 + 1];
        let z01 = b_mat[r0 + 1][c0];
        let z11 = b_mat[r0 + 1][c0 + 1];
        let z0 = z00 + (z10 - z00) * du;
        let z1 = z01 + (z11 - z01) * du;
        z0 + (z1 - z0) * dv
    };

    let mut delta_mat = Vec::with_capacity(kept_rows.len());
    for &(r, y) in &kept_rows {
        let mut row = Vec::with_capacity(kept_cols.len());
        for &(c, x) in &kept_cols {
            row.push(a_mat[r][c] - sample_b(x, y));
        }
        delta_mat.push(row);
    }

    let mut out = BedMeshState {
        profile_name: format!("{} − {}", active.profile_name, baseline_name),
        matrix: delta_mat.clone(),
        probed_matrix: delta_mat,
        mesh_min: [kept_cols.first().unwrap().1, kept_rows.first().unwrap().1],
        mesh_max: [kept_cols.last().unwrap().1, kept_rows.last().unwrap().1],
        has_bounds: true,
        ..Default::default()
    };
    out.recompute_stats(bed_x, bed_y);
    Ok(out)
}

/// Classic scientific RdYlBu diverging colormap (matches Mainsail ECharts heightmap):
/// -1.0 (deep cobalt blue) -> 0.0 (warm pale cream) -> +1.0 (deep crimson red)
fn diverging_colormap(t: f32) -> [u8; 3] {
    const STOPS: [[u8; 3]; 9] = [
        [49, 54, 149],   // -1.00 deep cobalt
        [69, 117, 180],  // -0.75 royal blue
        [116, 173, 209], // -0.50 sky blue
        [171, 217, 233], // -0.25 pale ice
        [255, 255, 191], //  0.00 warm cream
        [254, 224, 144], // +0.25 warm yellow
        [253, 174, 97],  // +0.50 apricot orange
        [244, 109, 67],  // +0.75 vermilion
        [165, 0, 38],    // +1.00 deep crimson
    ];
    let u = ((t.clamp(-1.0, 1.0) + 1.0) * 0.5) * (STOPS.len() - 1) as f32;
    let i0 = (u.floor() as usize).min(STOPS.len() - 2);
    let frac = u - i0 as f32;
    let a = STOPS[i0];
    let b = STOPS[i0 + 1];
    [
        lerp_u8(a[0], b[0], frac),
        lerp_u8(a[1], b[1], frac),
        lerp_u8(a[2], b[2], frac),
    ]
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8
}

fn blend_px(pixels: &mut [Rgba8Pixel], w: u32, x: u32, y: u32, src: Rgba8Pixel) {
    let idx = (y * w + x) as usize;
    let dst = pixels[idx];
    let sa = src.a as u32;
    let inv = 255 - sa;
    pixels[idx] = Rgba8Pixel::new(
        ((src.r as u32 * sa + dst.r as u32 * inv) / 255) as u8,
        ((src.g as u32 * sa + dst.g as u32 * inv) / 255) as u8,
        ((src.b as u32 * sa + dst.b as u32 * inv) / 255) as u8,
        255,
    );
}
