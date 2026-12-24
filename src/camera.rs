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

pub fn spawn_camera_stream<F, S>(
    stream_url: String,
    snapshot_url: String,
    transform: CameraTransform,
    on_frame: F,
    on_status: S,
) -> tokio::task::JoinHandle<()>
where
    F: Fn(SharedPixelBuffer<Rgb8Pixel>, u32, &'static str) + Send + Sync + 'static,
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
        let alive_dec = Arc::clone(&alive);
        let on_frame_dec = Arc::clone(&on_frame);
        let on_status_dec = Arc::clone(&on_status);

        let decoder_task = tokio::spawn(async move {
            let mut streaming_sent = false;
            let mut frames_in_sec: u32 = 0;
            let mut last_fps_tick = Instant::now();
            let current_fps = Arc::new(AtomicU32::new(0));
            let mut last_push = Instant::now() - Duration::from_millis(40);

            while alive_dec.load(Ordering::Relaxed) && jpg_rx.changed().await.is_ok() {
                let maybe_item = jpg_rx.borrow_and_update().clone();
                if let Some((bytes, mode)) = maybe_item {
                    if last_push.elapsed() < Duration::from_millis(33) {
                        continue;
                    }
                    if let Ok(Some(buf)) =
                        tokio::task::spawn_blocking(move || decode_rgb8_buffer(&bytes, transform))
                            .await
                    {
                        last_push = Instant::now();
                        frames_in_sec += 1;
                        let dt = last_fps_tick.elapsed();
                        if dt >= Duration::from_secs(1) {
                            let fps = ((frames_in_sec as f32) / dt.as_secs_f32()).round() as u32;
                            current_fps.store(fps.max(1), Ordering::Relaxed);
                            frames_in_sec = 0;
                            last_fps_tick = Instant::now();
                        }
                        if !streaming_sent {
                            on_status_dec(CameraStatus::Streaming);
                            streaming_sent = true;
                        }
                        on_frame_dec(buf, current_fps.load(Ordering::Relaxed), mode);
                    }
                }
            }
        });

        // Build candidate MJPEG URLs (if Moonraker configured a WebRTC endpoint, also try standard ?action=stream)
        let mut mjpeg_candidates = Vec::new();
        if !stream_url.is_empty() && !stream_url.to_lowercase().contains("snapshot") {
            if stream_url.to_lowercase().contains("webrtc") {
                if let Some((prefix, _)) = stream_url.rsplit_once('/') {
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

        for candidate in mjpeg_candidates {
            if try_mjpeg(&client, &candidate, &jpg_tx).await.is_ok() {
                alive.store(false, Ordering::Relaxed);
                drop(jpg_tx);
                let _ = decoder_task.await;
                return;
            }
        }

        // Snapshot polling fallback (avoid hammering an MJPEG stream endpoint as a snapshot)
        let snap = if !snapshot_url.is_empty() && snapshot_url != stream_url {
            snapshot_url
        } else if !snapshot_url.is_empty() && !snapshot_url.to_lowercase().contains("stream") {
            snapshot_url
        } else {
            String::new()
        };
        if snap.is_empty() {
            on_status(CameraStatus::Error("Camera stream unavailable".into()));
            alive.store(false, Ordering::Relaxed);
            drop(jpg_tx);
            let _ = decoder_task.await;
            return;
        }

        let mut interval = tokio::time::interval(Duration::from_millis(42));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            match client.get(&snap).send().await {
                Ok(resp) => match resp.bytes().await {
                    Ok(bytes) => {
                        let _ = jpg_tx.send(Some((bytes.to_vec(), "SNAP")));
                    }
                    Err(e) => on_status(CameraStatus::Error(e.to_string())),
                },
                Err(e) => on_status(CameraStatus::Error(e.to_string())),
            }
        }
    })
}

async fn try_mjpeg(
    client: &reqwest::Client,
    url: &str,
    jpg_tx: &watch::Sender<Option<(Vec<u8>, &'static str)>>,
) -> Result<(), String> {
    let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::with_capacity(262_144);

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| e.to_string())?;
        buf.extend_from_slice(&chunk);

        let mut scan_pos = 0usize;
        let mut latest_range: Option<(usize, usize)> = None;
        let mut consume_to = 0usize;

        while let Some(start) = find_marker(&buf, 0xFF, 0xD8, scan_pos) {
            if let Some(end) = find_marker(&buf, 0xFF, 0xD9, start + 2) {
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
        } else if buf.len() > 262_144 {
            buf.clear();
        }
    }

    Err("MJPEG stream ended".into())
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
pub fn decode_rgb8_buffer(
    bytes: &[u8],
    transform: CameraTransform,
) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    let mut img = image::load_from_memory(bytes).ok()?;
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
    Some(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
        &raw, width, height,
    ))
}
