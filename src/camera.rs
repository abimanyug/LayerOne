//! High-FPS (24-30+ FPS) zero-copy MJPEG / snapshot webcam fetcher for Slint.
//! - Automatically handles WebRTC URLs by trying Moonraker's MJPEG stream first.
//! - Reports active transport mode ("MJPEG" vs "SNAP") and live FPS to the HUD.
//! - Decodes directly to RGB8 (`SharedPixelBuffer<Rgb8Pixel>`) off the UI thread.

use futures_util::StreamExt;
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraStatus {
    Idle,
    Connecting,
    Streaming,
    Error(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CameraTransform {
    pub flip_h: bool,
    pub flip_v: bool,
    pub rotation: u16, // 0, 90, 180, 270
}

/// Full-resolution RGB8 frame retained before downscaling for crisp 2.5× Optical Loupe cropping.
#[derive(Clone)]
pub struct FullResFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Crops a 2.5× optical loupe directly from the native-resolution RGB8 frame (pre-downscale).
pub fn crop_optical_loupe(
    frame: &FullResFrame,
    norm_x: f32,
    norm_y: f32,
    out_size: u32,
) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    if frame.width < 16 || frame.height < 16 || frame.rgb.len() < (frame.width * frame.height * 3) as usize {
        return None;
    }
    let out = out_size.clamp(64, 240);
    // 2.5x magnification relative to display: crop ~40% of min(w,h) * 0.45 => crisp zoomed window
    let crop_dim = ((frame.width.min(frame.height) as f32) / 3.2).clamp(32.0, frame.width.min(frame.height) as f32);
    let half = crop_dim * 0.5;
    let cx = (norm_x.clamp(0.0, 1.0) * frame.width as f32).clamp(half, (frame.width as f32 - half).max(half));
    let cy = (norm_y.clamp(0.0, 1.0) * frame.height as f32).clamp(half, (frame.height as f32 - half).max(half));
    let x0 = (cx - half).max(0.0);
    let y0 = (cy - half).max(0.0);

    let mut raw = vec![0u8; (out * out * 3) as usize];
    let fw = frame.width as usize;
    let fh = frame.height as usize;
    let scale = crop_dim / out as f32;

    for oy in 0..out as usize {
        let sy = ((y0 + oy as f32 * scale) as usize).min(fh - 1);
        for ox in 0..out as usize {
            let sx = ((x0 + ox as f32 * scale) as usize).min(fw - 1);
            let s_idx = (sy * fw + sx) * 3;
            let d_idx = (oy * out as usize + ox) * 3;
            raw[d_idx..d_idx + 3].copy_from_slice(&frame.rgb[s_idx..s_idx + 3]);
        }
    }
    Some(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&raw, out, out))
}

pub fn spawn_camera_stream<F, S>(
    stream_url: String,
    snapshot_url: String,
    transform: CameraTransform,
    capture_fullres: Arc<AtomicBool>,
    on_frame: F,
    on_status: S,
) -> tokio::task::JoinHandle<()>
where
    F: Fn(SharedPixelBuffer<Rgb8Pixel>, Option<Arc<FullResFrame>>, u32, &'static str)
        + Send
        + Sync
        + 'static,
    S: Fn(CameraStatus) + Send + Sync + 'static,
{
    let on_frame = Arc::new(on_frame);
    let on_status = Arc::new(on_status);

    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .tcp_nodelay(true)
            .build()
            .unwrap_or_default();

        on_status(CameraStatus::Connecting);

        let (jpg_tx, mut jpg_rx) = watch::channel::<Option<(Vec<u8>, &'static str)>>(None);
        let alive = Arc::new(AtomicBool::new(true));
        let is_streaming = Arc::new(AtomicBool::new(false));
        let alive_dec = Arc::clone(&alive);
        let is_streaming_dec = Arc::clone(&is_streaming);
        let on_frame_dec = Arc::clone(&on_frame);
        let on_status_dec = Arc::clone(&on_status);
        let capture_fullres_dec = Arc::clone(&capture_fullres);

        let decoder_task = tokio::spawn(async move {
            let mut frames_in_sec: u32 = 0;
            let mut last_fps_tick = Instant::now();
            let current_fps = Arc::new(AtomicU32::new(0));
            let mut last_push = Instant::now() - Duration::from_millis(40);
            let mut decode_errs: u32 = 0;

            while alive_dec.load(Ordering::Relaxed) && jpg_rx.changed().await.is_ok() {
                let maybe_item = jpg_rx.borrow_and_update().clone();
                if let Some((bytes, mode)) = maybe_item {
                    if last_push.elapsed() < Duration::from_millis(33) {
                        continue;
                    }
                    let want_full = capture_fullres_dec.load(Ordering::Relaxed);
                    match tokio::task::spawn_blocking(move || {
                        decode_rgb8_buffer(&bytes, transform, want_full)
                    })
                    .await
                    {
                        Ok(Some((buf, full))) => {
                            decode_errs = 0;
                            last_push = Instant::now();
                            frames_in_sec += 1;
                            let dt = last_fps_tick.elapsed();
                            if dt >= Duration::from_secs(1) {
                                let fps =
                                    ((frames_in_sec as f32) / dt.as_secs_f32()).round() as u32;
                                current_fps.store(fps.max(1), Ordering::Relaxed);
                                frames_in_sec = 0;
                                last_fps_tick = Instant::now();
                            }
                            if !is_streaming_dec.swap(true, Ordering::AcqRel) {
                                on_status_dec(CameraStatus::Streaming);
                            }
                            on_frame_dec(buf, full, current_fps.load(Ordering::Relaxed), mode);
                        }
                        _ => {
                            decode_errs = decode_errs.saturating_add(1);
                            if decode_errs == 5 || decode_errs % 20 == 0 {
                                is_streaming_dec.store(false, Ordering::Release);
                                on_status_dec(CameraStatus::Error(
                                    "Invalid camera frame".into(),
                                ));
                            }
                        }
                    }
                }
            }
        });
        struct AbortOnDrop(tokio::task::JoinHandle<()>, Arc<AtomicBool>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.1.store(false, Ordering::Relaxed);
                self.0.abort();
            }
        }
        let _decoder_guard = AbortOnDrop(decoder_task, Arc::clone(&alive));

        // Build candidate MJPEG URLs (if Moonraker configured a WebRTC endpoint, also try standard ?action=stream)
        let mut mjpeg_candidates = Vec::new();
        if !stream_url.is_empty() && !stream_url.to_lowercase().contains("snapshot") {
            if stream_url.to_lowercase().contains("webrtc") {
                if let Some((prefix, _)) = stream_url.trim_end_matches('/').rsplit_once('/') {
                    mjpeg_candidates.push(format!("{prefix}/?action=stream"));
                }
            } else {
                mjpeg_candidates.push(stream_url.clone());
            }
        }
        if !snapshot_url.is_empty() && snapshot_url.contains("action=snapshot") {
            let derived = snapshot_url.replace("action=snapshot", "action=stream");
            if !mjpeg_candidates.contains(&derived) {
                mjpeg_candidates.push(derived);
            }
        }

        let snap = if !snapshot_url.is_empty() && snapshot_url != stream_url {
            snapshot_url
        } else if !snapshot_url.is_empty() && !snapshot_url.to_lowercase().contains("stream") {
            snapshot_url
        } else if !stream_url.is_empty() && stream_url.to_lowercase().contains("snapshot") {
            stream_url
        } else {
            String::new()
        };

        // Main transport loop: try MJPEG candidates, fall back to snapshot polling with backoff,
        // and periodically retry MJPEG so transient drops recover automatically.
        loop {
            for candidate in &mjpeg_candidates {
                let _ = try_mjpeg(&client, candidate, &jpg_tx).await;
            }

            if snap.is_empty() {
                is_streaming.store(false, Ordering::Release);
                on_status(CameraStatus::Error("Camera stream unavailable — retrying…".into()));
                tokio::time::sleep(Duration::from_secs(3)).await;
                continue;
            }

            let fallback_start = Instant::now();
            let mut consecutive_errs: u32 = 0;
            let mut interval = tokio::time::interval(Duration::from_millis(42));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                interval.tick().await;
                // Periodically retry MJPEG every 30s if candidates exist
                if !mjpeg_candidates.is_empty()
                    && fallback_start.elapsed() >= Duration::from_secs(30)
                {
                    break;
                }
                let req_res =
                    tokio::time::timeout(Duration::from_secs(5), client.get(&snap).send()).await;
                match req_res {
                    Ok(Ok(resp)) if resp.status().is_success() => {
                        match tokio::time::timeout(Duration::from_secs(5), resp.bytes()).await {
                            Ok(Ok(bytes)) => {
                                consecutive_errs = 0;
                                let _ = jpg_tx.send(Some((bytes.to_vec(), "SNAP")));
                            }
                            Ok(Err(e)) => {
                                consecutive_errs = consecutive_errs.saturating_add(1);
                                let was_streaming = is_streaming.swap(false, Ordering::AcqRel);
                                if was_streaming || consecutive_errs == 1 || consecutive_errs % 10 == 0 {
                                    on_status(CameraStatus::Error(e.to_string()));
                                }
                                let backoff = (250u64 * (1u64 << consecutive_errs.min(4))).min(4000);
                                tokio::time::sleep(Duration::from_millis(backoff)).await;
                            }
                            Err(_) => {
                                consecutive_errs = consecutive_errs.saturating_add(1);
                                let was_streaming = is_streaming.swap(false, Ordering::AcqRel);
                                if was_streaming || consecutive_errs == 1 || consecutive_errs % 10 == 0 {
                                    on_status(CameraStatus::Error("Snapshot timed out".into()));
                                }
                                let backoff = (250u64 * (1u64 << consecutive_errs.min(4))).min(4000);
                                tokio::time::sleep(Duration::from_millis(backoff)).await;
                            }
                        }
                    }
                    Ok(Ok(resp)) => {
                        consecutive_errs = consecutive_errs.saturating_add(1);
                        let was_streaming = is_streaming.swap(false, Ordering::AcqRel);
                        if was_streaming || consecutive_errs == 1 || consecutive_errs % 10 == 0 {
                            on_status(CameraStatus::Error(format!("HTTP {}", resp.status())));
                        }
                        let backoff = (250u64 * (1u64 << consecutive_errs.min(4))).min(4000);
                        tokio::time::sleep(Duration::from_millis(backoff)).await;
                    }
                    Ok(Err(e)) => {
                        consecutive_errs = consecutive_errs.saturating_add(1);
                        let was_streaming = is_streaming.swap(false, Ordering::AcqRel);
                        if was_streaming || consecutive_errs == 1 || consecutive_errs % 10 == 0 {
                            on_status(CameraStatus::Error(e.to_string()));
                        }
                        let backoff = (250u64 * (1u64 << consecutive_errs.min(4))).min(4000);
                        tokio::time::sleep(Duration::from_millis(backoff)).await;
                    }
                    Err(_) => {
                        consecutive_errs = consecutive_errs.saturating_add(1);
                        let was_streaming = is_streaming.swap(false, Ordering::AcqRel);
                        if was_streaming || consecutive_errs == 1 || consecutive_errs % 10 == 0 {
                            on_status(CameraStatus::Error("Snapshot timed out".into()));
                        }
                        let backoff = (250u64 * (1u64 << consecutive_errs.min(4))).min(4000);
                        tokio::time::sleep(Duration::from_millis(backoff)).await;
                    }
                }
            }
        }
    })
}

async fn try_mjpeg(
    client: &reqwest::Client,
    url: &str,
    jpg_tx: &watch::Sender<Option<(Vec<u8>, &'static str)>>,
) -> Result<(), String> {
    let resp = tokio::time::timeout(Duration::from_secs(8), client.get(url).send())
        .await
        .map_err(|_| "MJPEG connect timed out".to_string())?
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::with_capacity(262_144);
    const MAX_MJPEG_BUF: usize = 8 * 1024 * 1024; // 8 MB to support 1080p/4K frames

    loop {
        let next_chunk = tokio::time::timeout(Duration::from_secs(10), stream.next())
            .await
            .map_err(|_| "MJPEG stream stalled".to_string())?;
        let Some(chunk_res) = next_chunk else {
            break;
        };
        let chunk = chunk_res.map_err(|e| e.to_string())?;
        buf.extend_from_slice(&chunk);

        let mut scan_pos = 0usize;
        let mut latest_range: Option<(usize, usize)> = None;
        let mut consume_to = 0usize;

        while let Some(start) = find_marker(&buf, 0xFF, 0xD8, scan_pos) {
            if let Some(end) = find_jpeg_eoi(&buf, start) {
                latest_range = Some((start, end + 2));
                consume_to = end + 2;
                scan_pos = end + 2;
            } else {
                consume_to = start;
                break;
            }
        }

        if let Some((s, e)) = latest_range {
            let jpg = buf[s..e].to_vec();
            let _ = jpg_tx.send(Some((jpg, "MJPEG")));
        }

        if consume_to > 0 {
            buf.drain(..consume_to);
        } else if buf.len() > MAX_MJPEG_BUF {
            buf.clear();
        }
    }

    Err("MJPEG stream ended".into())
}

/// Walks JPEG segment headers from SOI (`FF D8`) until Start-of-Scan (`FF DA`)
/// before scanning for EOI (`FF D9`), avoiding false matches inside EXIF thumbnails.
fn find_jpeg_eoi(buf: &[u8], soi: usize) -> Option<usize> {
    let mut pos = soi + 2;
    while pos + 1 < buf.len() {
        if buf[pos] != 0xFF {
            // Unexpected byte before SOS; fall back to plain EOI scan
            return find_marker(buf, 0xFF, 0xD9, soi + 2);
        }
        // Skip fill 0xFF bytes
        while pos < buf.len() && buf[pos] == 0xFF {
            pos += 1;
        }
        if pos >= buf.len() {
            return None;
        }
        let marker = buf[pos];
        pos += 1;
        match marker {
            0xD9 => return Some(pos - 2), // EOI
            0xDA => {
                // Start of Scan: skip SOS header length (Ls) before scanning entropy-coded data
                if pos + 1 >= buf.len() {
                    return None;
                }
                let seg_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
                if seg_len < 2 {
                    return find_marker(buf, 0xFF, 0xD9, soi + 2);
                }
                if pos + seg_len > buf.len() {
                    return None;
                }
                return find_marker(buf, 0xFF, 0xD9, pos + seg_len);
            }
            0x00 | 0x01 | 0xD0..=0xD8 => continue, // Standalone markers
            _ => {
                if pos + 1 >= buf.len() {
                    return None;
                }
                let seg_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
                if seg_len < 2 {
                    return find_marker(buf, 0xFF, 0xD9, soi + 2);
                }
                if pos + seg_len > buf.len() {
                    return None;
                }
                pos += seg_len;
            }
        }
    }
    None
}

fn find_marker(buf: &[u8], b0: u8, b1: u8, from: usize) -> Option<usize> {
    if buf.len() < from + 2 {
        return None;
    }
    buf[from..]
        .windows(2)
        .position(|w| w[0] == b0 && w[1] == b1)
        .map(|pos| pos + from)
}

/// Fast JPEG -> RGB8 decode directly into Slint's SharedPixelBuffer (zero UI-thread copy).
/// Applies Moonraker webcam flip/rotation and downscales oversized frames (>720px wide).
/// When `want_fullres` is true (Optical Loupe active), also retains the transformed full-res RGB buffer.
pub fn decode_rgb8_buffer(
    bytes: &[u8],
    transform: CameraTransform,
    want_fullres: bool,
) -> Option<(SharedPixelBuffer<Rgb8Pixel>, Option<Arc<FullResFrame>>)> {
    let mut img = image::load_from_memory(bytes).ok()?;
    let full_res = if want_fullres {
        let mut full = img.clone();
        if transform.flip_h {
            full = full.fliph();
        }
        if transform.flip_v {
            full = full.flipv();
        }
        full = match transform.rotation % 360 {
            90 => full.rotate90(),
            180 => full.rotate180(),
            270 => full.rotate270(),
            _ => full,
        };
        let frgb = full.to_rgb8();
        let (fw, fh) = frgb.dimensions();
        Some(Arc::new(FullResFrame {
            width: fw,
            height: fh,
            rgb: frgb.into_raw(),
        }))
    } else {
        None
    };

    if img.width() > 720 {
        let new_h = ((img.height() as u64 * 720) / img.width().max(1) as u64).max(1) as u32;
        img = img.resize_exact(720, new_h, image::imageops::FilterType::Triangle);
    }
    if transform.flip_h {
        img = img.fliph();
    }
    if transform.flip_v {
        img = img.flipv();
    }
    img = match transform.rotation % 360 {
        90 => img.rotate90(),
        180 => img.rotate180(),
        270 => img.rotate270(),
        _ => img,
    };
    let rgb = img.to_rgb8();
    let (width, height) = rgb.dimensions();
    let raw = rgb.into_raw();
    Some((
        SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&raw, width, height),
        full_res,
    ))
}

/// Fetches a full native-resolution snapshot from `snapshot_url`, applies flip/rotation,
/// and writes a PNG to `dest_path`. Falls back to `fallback_rgb` if `snapshot_url` fails.
pub async fn save_native_snapshot(
    snapshot_url: String,
    transform: CameraTransform,
    fallback_rgb: Option<SharedPixelBuffer<Rgb8Pixel>>,
    dest_path: std::path::PathBuf,
) -> Result<(), String> {
    if !snapshot_url.is_empty() {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        if let Ok(Ok(resp)) =
            tokio::time::timeout(Duration::from_secs(8), client.get(&snapshot_url).send()).await
        {
            if resp.status().is_success() {
                if let Ok(Ok(bytes)) =
                    tokio::time::timeout(Duration::from_secs(8), resp.bytes()).await
                {
                    let raw = bytes.to_vec();
                    let dest = dest_path.clone();
                    let res = tokio::task::spawn_blocking(move || -> Result<(), String> {
                        let mut img = image::load_from_memory(&raw)
                            .map_err(|e| format!("Decode failed: {e}"))?;
                        if transform.flip_h {
                            img = img.fliph();
                        }
                        if transform.flip_v {
                            img = img.flipv();
                        }
                        img = match transform.rotation % 360 {
                            90 => img.rotate90(),
                            180 => img.rotate180(),
                            270 => img.rotate270(),
                            _ => img,
                        };
                        img.save_with_format(&dest, image::ImageFormat::Png)
                            .map_err(|e| format!("Write PNG failed: {e}"))
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                    if res.is_ok() {
                        return Ok(());
                    }
                }
            }
        }
    }

    if let Some(fb) = fallback_rgb {
        let w = fb.width();
        let h = fb.height();
        let raw = fb.as_bytes().to_vec();
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let img = image::RgbImage::from_raw(w, h, raw)
                .ok_or_else(|| "Invalid preview frame buffer".to_string())?;
            img.save_with_format(&dest_path, image::ImageFormat::Png)
                .map_err(|e| format!("Write PNG failed: {e}"))
        })
        .await
        .map_err(|e| e.to_string())?
    } else {
        Err("No camera frame available to save".to_string())
    }
}
