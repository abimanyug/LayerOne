//! Async Moonraker WebSocket (JSON-RPC 2.0) + REST worker.

use crate::state::{
    AnnouncementEntry, ConfigFile, ConnectionState, ConsoleKind, GcodeFile, HistoryJob,
    HistoryTotals, HostStats, McuHealthEntry, PowerDevice, PreflightMetadata, ProbeInfo,
    QueuedJob, UpdateComponent, WebcamInfo,
};
use chrono::TimeZone;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as WsMessage};
use url::Url;

#[derive(Debug, Clone)]
pub enum MoonrakerCommand {
    Configure {
        base_url: String,
        api_key: String,
        custom_webcam_url: String,
    },
    Reconnect,
    SendGcode(String),
    PausePrint,
    ResumePrint,
    CancelPrint,
    StartPrint(String),
    EmergencyStop,
    FirmwareRestart,
    RefreshFiles,
    UploadGcode {
        local_path: PathBuf,
        start_print: bool,
    },
    UploadGcodeAndPreflight(PathBuf),
    FetchPreflightMetadata {
        filename: String,
        retries: u8,
    },
    FetchGcodeRange {
        filename: String,
        start_byte: u64,
        end_byte: u64,
    },
    DeleteGcode(String),
    SetPowerDevice {
        device: String,
        on: bool,
    },
    RefreshHistory,
    RefreshUpdates,
    TriggerUpdate(String),
    RefreshHostStats,
    RestartService(String),
    HostReboot,
    HostShutdown,
    EnqueuePrint(String),
    RemoveQueuedJob(String),
    StartJobQueue,
    PauseJobQueue,
    ClearJobQueue,
    RefreshJobQueue,
    RefreshConfigFiles,
    ReadConfigFile(String),
    SaveConfigFile {
        path: String,
        content: String,
        restart_firmware: bool,
    },
    UploadConfigFile {
        local_path: PathBuf,
        target_dir: String,
    },
    DeleteConfigFile(String),
    DismissAnnouncement(String),
    RefreshMcuHealth,
    DownloadKlippyLog(PathBuf),
}

#[derive(Debug, Clone)]
pub enum MoonrakerEvent {
    ConnectionChanged(ConnectionState),
    KlippyReset,
    StatusPatch(Value),
    EventTime(f64),
    ActionPromptLine(String),
    KlippyInfo {
        state: String,
        message: String,
    },
    TempHistory {
        ext: Vec<f32>,
        ext_target: Vec<f32>,
        bed: Vec<f32>,
        bed_target: Vec<f32>,
        chamber_key: String,
        chamber: Vec<f32>,
    },
    GcodeHelpLoaded(Vec<(String, String)>),
    ConsoleLine {
        kind: ConsoleKind,
        text: String,
    },
    GcodeFinished {
        script: String,
        ok: bool,
        error: Option<String>,
    },
    GcodeStoreLoaded(Vec<(f64, String, ConsoleKind, String)>),
    FilesUpdated(Vec<GcodeFile>),
    GcodeUploadedForPreflight(String),
    PreflightMetadataLoaded(PreflightMetadata),
    GcodeRangeLoaded {
        filename: String,
        start_byte: u64,
        bytes: Vec<u8>,
    },
    MacrosUpdated(Vec<String>),
    ProbeInfoDetected(ProbeInfo),
    PowerDevicesUpdated(Vec<PowerDevice>),
    PowerDeviceChanged {
        device: String,
        status: String,
    },
    FileMetadata {
        estimated_time: Option<f64>,
        layer_count: Option<u32>,
        gcode_start_byte: Option<u64>,
        gcode_end_byte: Option<u64>,
        filament_total: Option<f64>,
        object_height: Option<f32>,
        first_layer_height: Option<f32>,
        layer_height: Option<f32>,
        thumbnail: Option<Vec<u8>>,
    },
    WebcamsDiscovered(Vec<WebcamInfo>),
    HistoryUpdated {
        jobs: Vec<HistoryJob>,
        totals: HistoryTotals,
    },
    UpdatesUpdated(Vec<UpdateComponent>),
    HostStatsUpdated(HostStats),
    ServerWarningsUpdated(Vec<String>),
    AnnouncementsUpdated(Vec<AnnouncementEntry>),
    McuHealthUpdated(Vec<McuHealthEntry>),
    AvailableServicesUpdated(Vec<String>),
    JobQueueUpdated {
        jobs: Option<Vec<QueuedJob>>,
        queue_state: String,
    },
    ConfigFilesUpdated(Vec<ConfigFile>),
    ConfigFileLoaded {
        path: String,
        content: String,
    },
    ConfigImageLoaded {
        path: String,
        bytes: Vec<u8>,
    },
    ConfigFileSaved {
        path: String,
        saved_content: String,
        restarted: bool,
        restart_error: Option<String>,
    },
    ConfigFileDeleted(String),
    ConfigOpFailed(String),
    Toast(String),
}

pub fn spawn_worker() -> (
    mpsc::UnboundedSender<MoonrakerCommand>,
    mpsc::UnboundedReceiver<MoonrakerEvent>,
) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (evt_tx, evt_rx) = mpsc::unbounded_channel();

    tokio::spawn(async move {
        run_supervisor(cmd_rx, evt_tx).await;
    });

    (cmd_tx, evt_rx)
}

async fn run_supervisor(
    mut cmd_rx: mpsc::UnboundedReceiver<MoonrakerCommand>,
    evt_tx: mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let mut active_task: Option<tokio::task::JoinHandle<()>> = None;
    let mut active_fwd: Option<tokio::task::JoinHandle<()>> = None;
    let mut active_cmd_tx: Option<mpsc::UnboundedSender<MoonrakerCommand>> = None;
    let mut last_cfg: Option<(String, String, String)> = None;

    let spawn_session = |base_url: String,
                         api_key: String,
                         custom_webcam_url: String,
                         evt_tx: mpsc::UnboundedSender<MoonrakerEvent>| {
        let (inner_tx, inner_rx) = mpsc::unbounded_channel();
        let (sess_tx, mut sess_rx) = mpsc::unbounded_channel();
        // Forwarder closes immediately when aborted on profile switch / reconnect,
        // dropping any late events from detached REST tasks of the previous session.
        let fwd = tokio::spawn(async move {
            while let Some(ev) = sess_rx.recv().await {
                if evt_tx.send(ev).is_err() {
                    break;
                }
            }
        });
        let task = tokio::spawn(run_moonraker_loop(
            base_url,
            api_key,
            custom_webcam_url,
            inner_rx,
            sess_tx,
        ));
        (inner_tx, task, fwd)
    };

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            MoonrakerCommand::Configure {
                base_url,
                api_key,
                custom_webcam_url,
            } => {
                if let Some(h) = active_task.take() {
                    h.abort();
                }
                if let Some(f) = active_fwd.take() {
                    f.abort();
                }
                last_cfg = Some((
                    base_url.clone(),
                    api_key.clone(),
                    custom_webcam_url.clone(),
                ));
                let (inner_tx, task, fwd) =
                    spawn_session(base_url, api_key, custom_webcam_url, evt_tx.clone());
                active_cmd_tx = Some(inner_tx);
                active_task = Some(task);
                active_fwd = Some(fwd);
            }
            MoonrakerCommand::Reconnect => {
                if let Some((base_url, api_key, custom_webcam_url)) = last_cfg.clone() {
                    if let Some(h) = active_task.take() {
                        h.abort();
                    }
                    if let Some(f) = active_fwd.take() {
                        f.abort();
                    }
                    let (inner_tx, task, fwd) =
                        spawn_session(base_url, api_key, custom_webcam_url, evt_tx.clone());
                    active_cmd_tx = Some(inner_tx);
                    active_task = Some(task);
                    active_fwd = Some(fwd);
                }
            }
            other => {
                if let Some(tx) = &active_cmd_tx {
                    let _ = tx.send(other);
                }
            }
        }
    }
    if let Some(t) = active_task.take() {
        t.abort();
    }
    if let Some(f) = active_fwd.take() {
        f.abort();
    }
}

fn build_ws_url(base_url: &str) -> Result<String, String> {
    let parsed = Url::parse(base_url).map_err(|e| format!("Invalid URL: {e}"))?;
    let scheme = if parsed.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    let host = parsed.host_str().ok_or("Missing host")?;
    let port = parsed
        .port()
        .map(|p| format!(":{p}"))
        .unwrap_or_default();
    let path = parsed.path().trim_end_matches('/');
    Ok(format!("{scheme}://{host}{port}{path}/websocket"))
}

async fn run_moonraker_loop(
    base_url: String,
    api_key: String,
    custom_webcam_url: String,
    mut cmd_rx: mpsc::UnboundedReceiver<MoonrakerCommand>,
    evt_tx: mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_default();

    let mut attempt: u32 = 0;

    loop {
        let _ = evt_tx.send(MoonrakerEvent::ConnectionChanged(
            ConnectionState::Connecting,
        ));

        let ws_url = match build_ws_url(&base_url) {
            Ok(u) => u,
            Err(e) => {
                let _ = evt_tx.send(MoonrakerEvent::ConnectionChanged(ConnectionState::Error(
                    e,
                )));
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };

        let mut req = match ws_url.into_client_request() {
            Ok(r) => r,
            Err(e) => {
                let _ = evt_tx.send(MoonrakerEvent::ConnectionChanged(ConnectionState::Error(
                    e.to_string(),
                )));
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        if !api_key.is_empty() {
            if let Ok(hv) = api_key.parse() {
                req.headers_mut().insert("X-Api-Key", hv);
            }
        }

        match tokio::time::timeout(
            Duration::from_secs(8),
            tokio_tungstenite::connect_async(req),
        )
        .await
        {
            Ok(Ok((ws_stream, _))) => {
                attempt = 0;
                let _ = evt_tx.send(MoonrakerEvent::ConnectionChanged(
                    ConnectionState::Connected,
                ));
                let _ = evt_tx.send(MoonrakerEvent::ConsoleLine {
                    kind: ConsoleKind::Info,
                    text: format!("Connected to Moonraker at {base_url}"),
                });

                let (mut ws_write, mut ws_read) = ws_stream.split();
                // Drain any stale commands queued while offline so they never burst-replay on reconnect,
                // notifying the UI for commands that expect completion/error events.
                while let Ok(stale) = cmd_rx.try_recv() {
                    match stale {
                        MoonrakerCommand::SendGcode(script) => {
                            let _ = evt_tx.send(MoonrakerEvent::GcodeFinished {
                                script,
                                ok: false,
                                error: Some("Not connected to Moonraker".into()),
                            });
                        }
                        MoonrakerCommand::ReadConfigFile(_)
                        | MoonrakerCommand::SaveConfigFile { .. }
                        | MoonrakerCommand::UploadConfigFile { .. } => {
                            let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(
                                "Not connected to Moonraker".into(),
                            ));
                        }
                        _ => {}
                    }
                }
                let mut rpc_id: u64 = 1;
                let mut pending: HashMap<u64, String> = HashMap::new();
                let mut last_filename = String::new();
                let mut klippy_ready = false;
                let mut last_ws_activity = tokio::time::Instant::now();
                let mut ping_interval = tokio::time::interval_at(
                    tokio::time::Instant::now() + Duration::from_secs(15),
                    Duration::from_secs(15),
                );
                ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut klippy_poll = tokio::time::interval_at(
                    tokio::time::Instant::now() + Duration::from_secs(2),
                    Duration::from_secs(2),
                );
                klippy_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                let _ = evt_tx.send(MoonrakerEvent::KlippyReset);

                // 1. Identify desktop client to Moonraker (required for some notifications/auth)
                {
                    let id = rpc_id;
                    rpc_id += 1;
                    pending.insert(id, "server.connection.identify".into());
                    let msg = json!({
                        "jsonrpc": "2.0",
                        "method": "server.connection.identify",
                        "params": {
                            "client_name": "LayerOne",
                            "version": env!("CARGO_PKG_VERSION"),
                            "type": "desktop",
                            "url": "https://github.com/abimanyug/LayerOne"
                        },
                        "id": id
                    });
                    let _ = ws_write.send(WsMessage::Text(msg.to_string())).await;
                }

                // 2. Kick off initial RPC queries (server.info -> printer.info; printer.info ready triggers objects.list once)
                for method in ["server.info", "printer.info"] {
                    let id = rpc_id;
                    rpc_id += 1;
                    pending.insert(id, method.to_string());
                    let msg = json!({"jsonrpc": "2.0", "method": method, "id": id});
                    let _ = ws_write.send(WsMessage::Text(msg.to_string())).await;
                }

                // Kick off initial REST fetches in background
                spawn_rest_initial(
                    http.clone(),
                    base_url.clone(),
                    api_key.clone(),
                    custom_webcam_url.clone(),
                    evt_tx.clone(),
                );

                loop {
                    tokio::select! {
                        _ = ping_interval.tick() => {
                            if last_ws_activity.elapsed() > Duration::from_secs(40) {
                                let _ = evt_tx.send(MoonrakerEvent::ConsoleLine {
                                    kind: ConsoleKind::Warning,
                                    text: "WebSocket heartbeat timeout — reconnecting…".into(),
                                });
                                break;
                            }
                            if pending.len() > 256 {
                                let cutoff = rpc_id.saturating_sub(64);
                                let stale_ids: Vec<u64> =
                                    pending.keys().copied().filter(|&k| k < cutoff).collect();
                                for sid in stale_ids {
                                    if let Some(m) = pending.remove(&sid) {
                                        if let Some(script) = m.strip_prefix("printer.gcode.script:")
                                        {
                                            let _ = evt_tx.send(MoonrakerEvent::GcodeFinished {
                                                script: script.to_string(),
                                                ok: false,
                                                error: Some("RPC timed out".into()),
                                            });
                                        }
                                    }
                                }
                            }
                            if ws_write.send(WsMessage::Ping(vec![])).await.is_err() {
                                break;
                            }
                        }
                        _ = klippy_poll.tick(), if !klippy_ready => {
                            let id = rpc_id;
                            rpc_id += 1;
                            pending.insert(id, "printer.info".into());
                            let msg = json!({"jsonrpc": "2.0", "method": "printer.info", "id": id});
                            if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                break;
                            }
                        }
                        Some(msg_res) = ws_read.next() => {
                            last_ws_activity = tokio::time::Instant::now();
                            match msg_res {
                                Ok(WsMessage::Text(text)) => {
                                    if let Ok(val) = serde_json::from_str::<Value>(&text) {
                                        handle_ws_json(
                                            val,
                                            &mut ws_write,
                                            &mut rpc_id,
                                            &mut pending,
                                            &mut last_filename,
                                            &mut klippy_ready,
                                            &http,
                                            &base_url,
                                            &api_key,
                                            &custom_webcam_url,
                                            &evt_tx,
                                        ).await;
                                    }
                                }
                                Ok(WsMessage::Ping(payload)) => {
                                    let _ = ws_write.send(WsMessage::Pong(payload)).await;
                                }
                                Ok(WsMessage::Pong(_)) => {}
                                Ok(WsMessage::Close(_)) | Err(_) => {
                                    break;
                                }
                                _ => {}
                            }
                        }
                        Some(cmd) = cmd_rx.recv() => {
                            match cmd {
                                MoonrakerCommand::SendGcode(script) => {
                                    // Mainsail rule: intercept M112 and send immediate emergency_stop
                                    if script.trim().eq_ignore_ascii_case("m112") {
                                        let id = rpc_id;
                                        rpc_id += 1;
                                        pending.insert(id, "printer.emergency_stop".into());
                                        let msg = json!({"jsonrpc": "2.0", "method": "printer.emergency_stop", "id": id});
                                        if let Err(e) = ws_write.send(WsMessage::Text(msg.to_string())).await {
                                            pending.remove(&id);
                                            let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Emergency Stop send failed: {e}")));
                                            break;
                                        }
                                        let _ = evt_tx.send(MoonrakerEvent::ConsoleLine {
                                            kind: ConsoleKind::Error,
                                            text: "!! M112 intercepted -> printer.emergency_stop".into(),
                                        });
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Emergency Stop sent!".into()));
                                    } else {
                                        let _ = evt_tx.send(MoonrakerEvent::ConsoleLine {
                                            kind: ConsoleKind::Send,
                                            text: script.clone(),
                                        });
                                        let id = rpc_id;
                                        rpc_id += 1;
                                        pending.insert(id, format!("printer.gcode.script:{script}"));
                                        let msg = json!({
                                            "jsonrpc": "2.0",
                                            "method": "printer.gcode.script",
                                            "params": {"script": script.clone()},
                                            "id": id
                                        });
                                        if let Err(e) = ws_write.send(WsMessage::Text(msg.to_string())).await {
                                            pending.remove(&id);
                                            let _ = evt_tx.send(MoonrakerEvent::GcodeFinished {
                                                script,
                                                ok: false,
                                                error: Some(format!("Send failed: {e}")),
                                            });
                                            break;
                                        }
                                    }
                                }
                                MoonrakerCommand::PausePrint => {
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, "printer.print.pause".into());
                                    let msg = json!({"jsonrpc": "2.0", "method": "printer.print.pause", "id": id});
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to send Pause (disconnected)".into()));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::Toast("Pausing print…".into()));
                                }
                                MoonrakerCommand::ResumePrint => {
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, "printer.print.resume".into());
                                    let msg = json!({"jsonrpc": "2.0", "method": "printer.print.resume", "id": id});
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to send Resume (disconnected)".into()));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::Toast("Resuming print…".into()));
                                }
                                MoonrakerCommand::CancelPrint => {
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, "printer.print.cancel".into());
                                    let msg = json!({"jsonrpc": "2.0", "method": "printer.print.cancel", "id": id});
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to send Cancel (disconnected)".into()));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::Toast("Cancelling print…".into()));
                                }
                                MoonrakerCommand::StartPrint(filename) => {
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, "printer.print.start".into());
                                    let msg = json!({
                                        "jsonrpc": "2.0",
                                        "method": "printer.print.start",
                                        "params": {"filename": filename},
                                        "id": id
                                    });
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to start print (disconnected)".into()));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Starting {filename}…")));
                                }
                                MoonrakerCommand::EmergencyStop => {
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, "printer.emergency_stop".into());
                                    let msg = json!({"jsonrpc": "2.0", "method": "printer.emergency_stop", "id": id});
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to send E-STOP (disconnected)".into()));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::ConsoleLine {
                                        kind: ConsoleKind::Error,
                                        text: "!! Sent EMERGENCY STOP".into(),
                                    });
                                    let _ = evt_tx.send(MoonrakerEvent::Toast("Emergency Stop sent!".into()));
                                }
                                MoonrakerCommand::FirmwareRestart => {
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, "printer.firmware_restart".into());
                                    let msg = json!({"jsonrpc": "2.0", "method": "printer.firmware_restart", "id": id});
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to restart firmware (disconnected)".into()));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::Toast("Restarting Klipper firmware…".into()));
                                }
                                MoonrakerCommand::RefreshFiles => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        fetch_files(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::UploadGcode { local_path, start_print } => {
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    let h_files = http.clone();
                                    tokio::spawn(async move {
                                        // Dedicated 10-minute timeout client so large G-code uploads never abort at 10s
                                        let upload_http = reqwest::Client::builder()
                                            .timeout(Duration::from_secs(600))
                                            .build()
                                            .unwrap_or_else(|_| h_files.clone());
                                        upload_gcode(&upload_http, &b, &k, local_path, start_print, false, &tx).await;
                                    });
                                }
                                MoonrakerCommand::UploadGcodeAndPreflight(local_path) => {
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    let h_files = http.clone();
                                    tokio::spawn(async move {
                                        let upload_http = reqwest::Client::builder()
                                            .timeout(Duration::from_secs(600))
                                            .build()
                                            .unwrap_or_else(|_| h_files.clone());
                                        upload_gcode(&upload_http, &b, &k, local_path, false, true, &tx).await;
                                    });
                                }
                                MoonrakerCommand::FetchPreflightMetadata { filename, retries } => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        fetch_preflight_metadata(&h, &b, &k, &filename, retries, &tx).await;
                                    });
                                }
                                MoonrakerCommand::FetchGcodeRange {
                                    filename,
                                    start_byte,
                                    end_byte,
                                } => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        fetch_gcode_range(&h, &b, &k, &filename, start_byte, end_byte, &tx).await;
                                    });
                                }
                                MoonrakerCommand::DeleteGcode(path) => {
                                    // Use JSON-RPC server.files.delete_file (handles spaces/#/%)
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, format!("server.files.delete_file:{path}"));
                                    let msg = json!({
                                        "jsonrpc": "2.0",
                                        "method": "server.files.delete_file",
                                        "params": {"path": format!("gcodes/{path}")},
                                        "id": id
                                    });
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to delete file (disconnected)".into()));
                                        break;
                                    }
                                }
                                MoonrakerCommand::SetPowerDevice { device, on } => {
                                    // Use JSON-RPC machine.device_power.post_device (handles spaces in device names)
                                    let action = if on { "on" } else { "off" };
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, "machine.device_power.post_device".into());
                                    let msg = json!({
                                        "jsonrpc": "2.0",
                                        "method": "machine.device_power.post_device",
                                        "params": {"device": device, "action": action},
                                        "id": id
                                    });
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to toggle power device (disconnected)".into()));
                                        break;
                                    }
                                }
                                MoonrakerCommand::RefreshHistory => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        fetch_history(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::RefreshUpdates => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        fetch_updates(&h, &b, &k, true, &tx).await;
                                    });
                                }
                                MoonrakerCommand::TriggerUpdate(name) => {
                                    // Route through proper Moonraker WS JSON-RPC endpoints (no 10s HTTP timeout!)
                                    let id = rpc_id; rpc_id += 1;
                                    let (method, params) = match name.as_str() {
                                        "all" => ("machine.update.full", json!({})),
                                        "klipper" => ("machine.update.klipper", json!({})),
                                        "moonraker" => ("machine.update.moonraker", json!({})),
                                        "system" => ("machine.update.system", json!({})),
                                        other => ("machine.update.client", json!({"name": other})),
                                    };
                                    pending.insert(id, method.to_string());
                                    let msg = json!({
                                        "jsonrpc": "2.0",
                                        "method": method,
                                        "params": params,
                                        "id": id
                                    });
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Failed to update {name} (disconnected)")));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Updating {name}…")));
                                }
                                MoonrakerCommand::RefreshHostStats => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        fetch_host_stats(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::RestartService(svc) => {
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, format!("machine.services.restart:{svc}"));
                                    let msg = json!({
                                        "jsonrpc": "2.0",
                                        "method": "machine.services.restart",
                                        "params": {"service": svc},
                                        "id": id
                                    });
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Failed to restart {svc} (disconnected)")));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Restarting {svc}…")));
                                }
                                MoonrakerCommand::HostReboot => {
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, "machine.reboot".into());
                                    let msg = json!({"jsonrpc": "2.0", "method": "machine.reboot", "id": id});
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to reboot host (disconnected)".into()));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::Toast("Rebooting host…".into()));
                                }
                                MoonrakerCommand::HostShutdown => {
                                    let id = rpc_id; rpc_id += 1;
                                    pending.insert(id, "machine.shutdown".into());
                                    let msg = json!({"jsonrpc": "2.0", "method": "machine.shutdown", "id": id});
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::Toast("Failed to shut down host (disconnected)".into()));
                                        break;
                                    }
                                    let _ = evt_tx.send(MoonrakerEvent::Toast("Shutting down host…".into()));
                                }
                                MoonrakerCommand::EnqueuePrint(filename) => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        let mut r = h
                                            .post(format!("{b}/server/job_queue/job"))
                                            .json(&json!({ "filenames": [filename] }));
                                        if !k.is_empty() {
                                            r = r.header("X-Api-Key", &k);
                                        }
                                        match r.send().await {
                                            Ok(resp) if resp.status().is_success() => {
                                                let _ = tx.send(MoonrakerEvent::Toast(format!("Queued {filename}")));
                                                fetch_job_queue(&h, &b, &k, &tx).await;
                                            }
                                            Ok(resp) => {
                                                let _ = tx.send(MoonrakerEvent::Toast(format!("Queue error: HTTP {}", resp.status())));
                                            }
                                            Err(e) => {
                                                let _ = tx.send(MoonrakerEvent::Toast(format!("Queue error: {e}")));
                                            }
                                        }
                                    });
                                }
                                MoonrakerCommand::RemoveQueuedJob(job_id) => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        let mut r = h.delete(format!(
                                            "{b}/server/job_queue/job?job_ids={job_id}"
                                        ));
                                        if !k.is_empty() {
                                            r = r.header("X-Api-Key", &k);
                                        }
                                        let _ = r.send().await;
                                        fetch_job_queue(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::StartJobQueue => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        let mut r = h.post(format!("{b}/server/job_queue/start"));
                                        if !k.is_empty() {
                                            r = r.header("X-Api-Key", &k);
                                        }
                                        let _ = r.send().await;
                                        fetch_job_queue(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::PauseJobQueue => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        let mut r = h.post(format!("{b}/server/job_queue/pause"));
                                        if !k.is_empty() {
                                            r = r.header("X-Api-Key", &k);
                                        }
                                        let _ = r.send().await;
                                        fetch_job_queue(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::ClearJobQueue => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        let mut r = h.delete(format!("{b}/server/job_queue/job?all=true"));
                                        if !k.is_empty() {
                                            r = r.header("X-Api-Key", &k);
                                        }
                                        let _ = r.send().await;
                                        fetch_job_queue(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::RefreshJobQueue => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        fetch_job_queue(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::RefreshConfigFiles => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        fetch_config_files(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::ReadConfigFile(path) => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        read_config_file(&h, &b, &k, &path, &tx).await;
                                    });
                                }
                                MoonrakerCommand::SaveConfigFile {
                                    path,
                                    content,
                                    restart_firmware,
                                } => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        save_config_file(
                                            &h,
                                            &b,
                                            &k,
                                            &path,
                                            content,
                                            restart_firmware,
                                            &tx,
                                        )
                                        .await;
                                    });
                                }
                                MoonrakerCommand::UploadConfigFile {
                                    local_path,
                                    target_dir,
                                } => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        upload_config_file(&h, &b, &k, local_path, target_dir, &tx)
                                            .await;
                                    });
                                }
                                MoonrakerCommand::DeleteConfigFile(path) => {
                                    let id = rpc_id;
                                    rpc_id += 1;
                                    pending.insert(id, format!("server.files.delete_config:{path}"));
                                    let msg = json!({
                                        "jsonrpc": "2.0",
                                        "method": "server.files.delete_file",
                                        "params": {"path": format!("config/{path}")},
                                        "id": id
                                    });
                                    if ws_write.send(WsMessage::Text(msg.to_string())).await.is_err() {
                                        pending.remove(&id);
                                        let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(
                                            "Failed to delete config file (disconnected)".into(),
                                        ));
                                        break;
                                    }
                                }
                                MoonrakerCommand::DismissAnnouncement(entry_id) => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        let enc = url::form_urlencoded::byte_serialize(entry_id.as_bytes())
                                            .collect::<String>();
                                        let mut r = h.post(format!(
                                            "{b}/server/announcements/dismiss?entry_id={enc}"
                                        ));
                                        if !k.is_empty() {
                                            r = r.header("X-Api-Key", &k);
                                        }
                                        let _ = r.send().await;
                                        fetch_announcements(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::RefreshMcuHealth => {
                                    let h = http.clone();
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        fetch_mcu_health(&h, &b, &k, &tx).await;
                                    });
                                }
                                MoonrakerCommand::DownloadKlippyLog(dest) => {
                                    let b = base_url.clone();
                                    let k = api_key.clone();
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        stream_download_klippy_log(&b, &k, dest, &tx).await;
                                    });
                                }
                                _ => {}
                            }
                        }
                        else => {
                            // Command channel closed: exit cleanly instead of reconnecting forever
                            return;
                        }
                    }
                }

                // Notify any in-flight G-code scripts that the socket disconnected
                for (_, m) in pending.drain() {
                    if let Some(script) = m.strip_prefix("printer.gcode.script:") {
                        let _ = evt_tx.send(MoonrakerEvent::GcodeFinished {
                            script: script.to_string(),
                            ok: false,
                            error: Some("Disconnected from Moonraker".into()),
                        });
                    }
                }
                let _ = evt_tx.send(MoonrakerEvent::ConnectionChanged(
                    ConnectionState::Disconnected,
                ));
            }
            Ok(Err(e)) => {
                let _ = evt_tx.send(MoonrakerEvent::ConnectionChanged(ConnectionState::Error(
                    e.to_string(),
                )));
            }
            Err(_) => {
                let _ = evt_tx.send(MoonrakerEvent::ConnectionChanged(ConnectionState::Error(
                    "Connection timed out".into(),
                )));
            }
        }

        let delay = (2u64 * (1u64 << attempt.min(4))).min(30);
        attempt = attempt.saturating_add(1);
        let sleep = tokio::time::sleep(Duration::from_secs(delay));
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = &mut sleep => break,
                cmd_opt = cmd_rx.recv() => {
                    match cmd_opt {
                        None => return,
                        Some(MoonrakerCommand::SendGcode(script)) => {
                            let _ = evt_tx.send(MoonrakerEvent::GcodeFinished {
                                script,
                                ok: false,
                                error: Some("Not connected to Moonraker".into()),
                            });
                            let _ = evt_tx.send(MoonrakerEvent::Toast("Not connected to Moonraker".into()));
                        }
                        Some(MoonrakerCommand::ReadConfigFile(_))
                        | Some(MoonrakerCommand::SaveConfigFile { .. })
                        | Some(MoonrakerCommand::UploadConfigFile { .. }) => {
                            let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(
                                "Not connected to Moonraker".into(),
                            ));
                        }
                        Some(_) => {}
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_ws_json<S>(
    val: Value,
    ws_write: &mut S,
    rpc_id: &mut u64,
    pending: &mut HashMap<u64, String>,
    last_filename: &mut String,
    klippy_ready: &mut bool,
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    custom_webcam_url: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) where
    S: futures_util::Sink<WsMessage> + Unpin,
{
    if let Some(method) = val.get("method").and_then(|v| v.as_str()) {
        let params = val.get("params").and_then(|v| v.as_array());
        match method {
            "notify_status_update" => {
                if let Some(et) = params.and_then(|a| a.get(1)).and_then(|v| v.as_f64()) {
                    let _ = evt_tx.send(MoonrakerEvent::EventTime(et));
                }
                if let Some(status) = params.and_then(|a| a.first()) {
                    maybe_fetch_metadata(status, last_filename, http, base_url, api_key, evt_tx);
                    let _ = evt_tx.send(MoonrakerEvent::StatusPatch(status.clone()));
                }
            }
            "notify_gcode_response" => {
                if let Some(payload) = params.and_then(|a| a.first()).and_then(|v| v.as_str()) {
                    let mut normal_lines: Vec<&str> = Vec::new();
                    for sub in payload.lines() {
                        let trimmed = sub.trim();
                        let stripped = trimmed
                            .strip_prefix("//")
                            .map(str::trim)
                            .unwrap_or(trimmed);
                        if stripped.starts_with("action:prompt_") {
                            let _ = evt_tx.send(MoonrakerEvent::ActionPromptLine(sub.to_string()));
                        } else {
                            normal_lines.push(sub);
                        }
                    }
                    if !normal_lines.is_empty() {
                        let joined = normal_lines.join("\n");
                        let lead = joined.trim_start();
                        if !lead.is_empty() {
                            let kind = if lead.starts_with("!!") || lead.starts_with("Error") {
                                ConsoleKind::Error
                            } else {
                                ConsoleKind::Recv
                            };
                            let _ = evt_tx.send(MoonrakerEvent::ConsoleLine {
                                kind,
                                text: joined,
                            });
                        }
                    }
                }
            }
            "notify_klippy_ready" => {
                *klippy_ready = true;
                *last_filename = String::new();
                let _ = evt_tx.send(MoonrakerEvent::KlippyReset);
                let _ = evt_tx.send(MoonrakerEvent::KlippyInfo {
                    state: "ready".into(),
                    message: "Printer is ready".into(),
                });
                for m in ["printer.info", "printer.objects.list", "printer.gcode.help"] {
                    let id = *rpc_id;
                    *rpc_id += 1;
                    pending.insert(id, m.into());
                    let msg = json!({"jsonrpc": "2.0", "method": m, "id": id});
                    let _ = ws_write.send(WsMessage::Text(msg.to_string())).await;
                }
                let h = http.clone();
                let b = base_url.to_string();
                let k = api_key.to_string();
                let tx = evt_tx.clone();
                tokio::spawn(async move {
                    fetch_temp_store(&h, &b, &k, &tx).await;
                });
            }
            "notify_klippy_shutdown" => {
                *klippy_ready = false;
                // Fetch real state_message from printer.info (e.g. thermal runaway / MCU error)
                let id = *rpc_id;
                *rpc_id += 1;
                pending.insert(id, "printer.info".into());
                let msg = json!({"jsonrpc": "2.0", "method": "printer.info", "id": id});
                let _ = ws_write.send(WsMessage::Text(msg.to_string())).await;
                let _ = evt_tx.send(MoonrakerEvent::KlippyInfo {
                    state: "shutdown".into(),
                    message: "Klippy shutdown — querying reason…".into(),
                });
            }
            "notify_klippy_disconnected" => {
                *klippy_ready = false;
                let _ = evt_tx.send(MoonrakerEvent::KlippyInfo {
                    state: "offline".into(),
                    message: "Klippy disconnected".into(),
                });
            }
            "notify_filelist_changed" => {
                let root = params
                    .and_then(|a| a.first())
                    .and_then(|p| {
                        p.get("item")
                            .and_then(|i| i.get("root"))
                            .or_else(|| p.get("root"))
                    })
                    .and_then(|v| v.as_str());
                match root {
                    Some("config") => {
                        let h = http.clone();
                        let b = base_url.to_string();
                        let k = api_key.to_string();
                        let tx = evt_tx.clone();
                        tokio::spawn(async move {
                            fetch_config_files(&h, &b, &k, &tx).await;
                        });
                    }
                    Some("gcodes") => {
                        let h = http.clone();
                        let b = base_url.to_string();
                        let k = api_key.to_string();
                        let tx = evt_tx.clone();
                        tokio::spawn(async move {
                            fetch_files(&h, &b, &k, &tx).await;
                        });
                    }
                    _ => {}
                }
            }
            "notify_power_changed" => {
                if let Some(dev) = params.and_then(|a| a.first()) {
                    if let (Some(name), Some(status)) = (
                        dev.get("device").and_then(|v| v.as_str()),
                        dev.get("status").and_then(|v| v.as_str()),
                    ) {
                        let _ = evt_tx.send(MoonrakerEvent::PowerDeviceChanged {
                            device: name.to_string(),
                            status: status.to_string(),
                        });
                    }
                }
            }
            "notify_proc_stat_update" => {
                if let Some(res) = params.and_then(|a| a.first()) {
                    if let Some(stats) = parse_proc_stats_value(res) {
                        let _ = evt_tx.send(MoonrakerEvent::HostStatsUpdated(stats));
                    }
                }
            }
            "notify_cpu_throttled" => {
                if let Some(flags) = params
                    .and_then(|a| a.first())
                    .and_then(|v| v.get("flags"))
                    .and_then(|v| v.as_array())
                {
                    let active: Vec<&str> = flags.iter().filter_map(|v| v.as_str()).collect();
                    if !active.is_empty() {
                        let _ = evt_tx.send(MoonrakerEvent::ConsoleLine {
                            kind: ConsoleKind::Warning,
                            text: format!("Host CPU throttled: {}", active.join(", ")),
                        });
                    }
                }
            }
            "notify_history_changed" => {
                let h = http.clone();
                let b = base_url.to_string();
                let k = api_key.to_string();
                let tx = evt_tx.clone();
                tokio::spawn(async move {
                    fetch_history(&h, &b, &k, &tx).await;
                });
            }
            "notify_job_queue_changed" => {
                if let Some(payload) = params.and_then(|a| a.first()) {
                    let queue_state = payload
                        .get("queue_state")
                        .and_then(|v| v.as_str())
                        .unwrap_or("ready")
                        .to_string();
                    let jobs = payload
                        .get("updated_queue")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|j| {
                                    Some(QueuedJob {
                                        job_id: j.get("job_id")?.as_str()?.to_string(),
                                        filename: j.get("filename")?.as_str()?.to_string(),
                                    })
                                })
                                .collect()
                        });
                    let _ = evt_tx.send(MoonrakerEvent::JobQueueUpdated { jobs, queue_state });
                }
            }
            "notify_update_response" => {
                if let Some(payload) = params.and_then(|a| a.first()) {
                    if let Some(msg) = payload.get("message").and_then(|v| v.as_str()) {
                        let _ = evt_tx.send(MoonrakerEvent::ConsoleLine {
                            kind: ConsoleKind::Info,
                            text: format!("[Update] {msg}"),
                        });
                    }
                    if payload.get("complete").and_then(|v| v.as_bool()) == Some(true) {
                        let h = http.clone();
                        let b = base_url.to_string();
                        let k = api_key.to_string();
                        let tx = evt_tx.clone();
                        tokio::spawn(async move {
                            fetch_updates(&h, &b, &k, false, &tx).await;
                        });
                    }
                }
            }
            "notify_update_refreshed" => {
                let h = http.clone();
                let b = base_url.to_string();
                let k = api_key.to_string();
                let tx = evt_tx.clone();
                tokio::spawn(async move {
                    fetch_updates(&h, &b, &k, false, &tx).await;
                });
            }
            "notify_webcams_changed" => {
                let h = http.clone();
                let b = base_url.to_string();
                let k = api_key.to_string();
                let cw = custom_webcam_url.to_string();
                let tx = evt_tx.clone();
                tokio::spawn(async move {
                    fetch_webcams(&h, &b, &k, &cw, &tx).await;
                });
            }
            "notify_announcement_update" => {
                let h = http.clone();
                let b = base_url.to_string();
                let k = api_key.to_string();
                let tx = evt_tx.clone();
                tokio::spawn(async move {
                    fetch_announcements(&h, &b, &k, &tx).await;
                });
            }
            _ => {}
        }
        return;
    }

    let Some(id) = val.get("id").and_then(|v| v.as_u64()) else {
        return;
    };
    let method = pending.remove(&id).unwrap_or_default();

    if let Some(err) = val.get("error") {
        let msg = err
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("RPC error");
        let _ = evt_tx.send(MoonrakerEvent::ConsoleLine {
            kind: ConsoleKind::Error,
            text: format!("RPC {method}: {msg}"),
        });
        if method == "printer.objects.list" || method == "printer.objects.subscribe" {
            *klippy_ready = false;
        }
        if let Some(script) = method.strip_prefix("printer.gcode.script:") {
            let _ = evt_tx.send(MoonrakerEvent::GcodeFinished {
                script: script.to_string(),
                ok: false,
                error: Some(msg.to_string()),
            });
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Error: {msg}")));
        } else if method.starts_with("server.files.delete_config:") {
            let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!("Delete failed: {msg}")));
        } else if method.starts_with("server.files.delete_file:")
            || method.starts_with("machine.services.restart:")
            || method == "machine.device_power.post_device"
            || method.starts_with("machine.update.")
        {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Error: {msg}")));
        }
        return;
    }

    let Some(result) = val.get("result") else {
        return;
    };

    if let Some(script) = method.strip_prefix("printer.gcode.script:") {
        let _ = evt_tx.send(MoonrakerEvent::GcodeFinished {
            script: script.to_string(),
            ok: true,
            error: None,
        });
        return;
    }

    if let Some(path) = method.strip_prefix("server.files.delete_config:") {
        let _ = evt_tx.send(MoonrakerEvent::ConfigFileDeleted(path.to_string()));
        let h = http.clone();
        let b = base_url.to_string();
        let k = api_key.to_string();
        let tx = evt_tx.clone();
        tokio::spawn(async move {
            fetch_config_files(&h, &b, &k, &tx).await;
        });
        return;
    }

    if let Some(path) = method.strip_prefix("server.files.delete_file:") {
        let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Deleted {path}")));
        let h = http.clone();
        let b = base_url.to_string();
        let k = api_key.to_string();
        let tx = evt_tx.clone();
        tokio::spawn(async move {
            fetch_files(&h, &b, &k, &tx).await;
        });
        return;
    }

    match method.as_str() {
        "server.info" => {
            if let Some(arr) = result.get("warnings").and_then(|v| v.as_array()) {
                let warnings: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect();
                let _ = evt_tx.send(MoonrakerEvent::ServerWarningsUpdated(warnings));
            }
            let connected = result
                .get("klippy_connected")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let kstate = result
                .get("klippy_state")
                .and_then(|v| v.as_str())
                .unwrap_or("offline");
            if !connected || kstate != "ready" {
                *klippy_ready = false;
            }
        }
        "printer.info" => {
            let state = result
                .get("state")
                .and_then(|v| v.as_str())
                .unwrap_or("offline")
                .to_string();
            let message = result
                .get("state_message")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let became_ready = !*klippy_ready && state == "ready";
            *klippy_ready = state == "ready";
            let _ = evt_tx.send(MoonrakerEvent::KlippyInfo { state, message });
            if became_ready {
                for m in ["printer.objects.list", "printer.gcode.help"] {
                    let id = *rpc_id;
                    *rpc_id += 1;
                    pending.insert(id, m.into());
                    let msg = json!({"jsonrpc": "2.0", "method": m, "id": id});
                    let _ = ws_write.send(WsMessage::Text(msg.to_string())).await;
                }
            }
        }
        "printer.gcode.help" => {
            if let Some(map) = result.as_object() {
                let mut entries: Vec<(String, String)> = map
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                let _ = evt_tx.send(MoonrakerEvent::GcodeHelpLoaded(entries));
            }
        }
        "printer.objects.list" => {
            if let Some(objs) = result.get("objects").and_then(|v| v.as_array()) {
                let mut sub = serde_json::Map::new();
                let mut macros = Vec::new();
                let core = [
                    "print_stats",
                    "virtual_sdcard",
                    "display_status",
                    "extruder",
                    "heater_bed",
                    "fan",
                    "toolhead",
                    "motion_report",
                    "gcode",
                    "gcode_move",
                    "idle_timeout",
                    "webhooks",
                    "configfile",
                    "stepper_enable",
                    "z_tilt",
                    "z_tilt_ng",
                    "quad_gantry_level",
                    "screws_tilt_adjust",
                    "bed_screws",
                    "axis_twist_compensation",
                    "skew_correction",
                    "bed_mesh",
                    "probe",
                    "probe_accuracy",
                    "load_cell_probe",
                    "manual_probe",
                    "exclude_object",
                    "firmware_retraction",
                    "input_shaper",
                    "resonance_tester",
                    "mmu",
                    "mmu_encoder",
                    "mmu_machine",
                ];
                for o in objs.iter().filter_map(|v| v.as_str()) {
                    if core.contains(&o)
                        || o.starts_with("temperature_sensor ")
                        || o.starts_with("temperature_probe ")
                        || o.starts_with("temperature_host ")
                        || o.starts_with("temperature_fan ")
                        || o.starts_with("heater_generic ")
                        || o.starts_with("output_pin ")
                        || o.starts_with("pwm_tool ")
                        || o.starts_with("pwm_cycle_time ")
                        || o.starts_with("fan_generic ")
                        || o.starts_with("heater_fan ")
                        || o.starts_with("controller_fan ")
                        || o.starts_with("filament_switch_sensor ")
                        || o.starts_with("filament_motion_sensor ")
                        || o.starts_with("canbus_stats ")
                        || o.starts_with("mmu_encoder ")
                        || o.starts_with("mmu_buffer ")
                        || o.starts_with("mmu_extruder ")
                        || o.starts_with("mmu_toolhead ")
                        || o.starts_with("mmu_espooler ")
                    {
                        sub.insert(o.to_string(), Value::Null);
                    } else if let Some(m) = o.strip_prefix("gcode_macro ") {
                        if !m.starts_with('_') {
                            macros.push(m.to_string());
                        }
                    }
                }
                macros.sort_by_key(|a| a.to_lowercase());
                let probe_info = detect_probe_info(&objs);
                let _ = evt_tx.send(MoonrakerEvent::ProbeInfoDetected(probe_info));
                let _ = evt_tx.send(MoonrakerEvent::MacrosUpdated(macros));
                let sid = *rpc_id;
                *rpc_id += 1;
                pending.insert(sid, "printer.objects.subscribe".into());
                let msg = json!({
                    "jsonrpc": "2.0",
                    "method": "printer.objects.subscribe",
                    "params": {"objects": Value::Object(sub)},
                    "id": sid
                });
                let _ = ws_write.send(WsMessage::Text(msg.to_string())).await;
            }
        }
        "printer.objects.subscribe" => {
            if let Some(et) = result.get("eventtime").and_then(|v| v.as_f64()) {
                let _ = evt_tx.send(MoonrakerEvent::EventTime(et));
            }
            if let Some(status) = result.get("status") {
                maybe_fetch_metadata(status, last_filename, http, base_url, api_key, evt_tx);
                let _ = evt_tx.send(MoonrakerEvent::StatusPatch(status.clone()));
            }
        }
        _ => {}
    }
}

fn detect_probe_info(objs: &[Value]) -> ProbeInfo {
    let names: Vec<&str> = objs.iter().filter_map(|v| v.as_str()).collect();
    let mut info = ProbeInfo::default();

    let temp_probe = names
        .iter()
        .find_map(|o| o.strip_prefix("temperature_probe "))
        .map(|s| s.to_string());
    if let Some(tp) = temp_probe {
        info.has_temp_probe = true;
        info.temp_probe_name = tp;
    }

    let has_eddy_ng_macro = names.iter().any(|o| {
        o.eq_ignore_ascii_case("gcode_macro PROBE_EDDY_NG_TAP")
            || o.eq_ignore_ascii_case("gcode_macro PROBE_EDDY_NG_CALIBRATE")
    });
    let has_tap_macro = names.iter().any(|o| {
        let u = o.to_uppercase();
        u == "GCODE_MACRO _APPLY_TAP_OFFSET"
            || u == "GCODE_MACRO TAP_CALIBRATE"
            || u == "GCODE_MACRO PROBE_EDDY_NG_TAP"
    });

    if let Some(chip) = names.iter().find_map(|o| o.strip_prefix("probe_eddy_ng ")) {
        info.present = true;
        info.kind = "eddy_ng".into();
        info.chip_name = chip.to_string();
        info.label = format!("Eddy-NG ({chip})");
        info.supports_rapid_scan = true;
        info.supports_tap = true;
        info.tap_cmd = "PROBE_EDDY_NG_TAP".into();
    } else if let Some(chip) = names
        .iter()
        .find_map(|o| o.strip_prefix("probe_eddy_current "))
    {
        info.present = true;
        info.chip_name = chip.to_string();
        if has_eddy_ng_macro {
            info.kind = "eddy_ng".into();
            info.label = format!("Eddy-NG ({chip})");
            info.supports_tap = true;
            info.tap_cmd = "PROBE_EDDY_NG_TAP".into();
        } else {
            info.kind = "eddy".into();
            info.label = format!("Eddy Current ({chip})");
            info.supports_tap = true;
            info.tap_cmd = "PROBE_EDDY_CURRENT_TAP_CALIBRATE".into();
        }
        info.supports_rapid_scan = true;
    } else if names.contains(&"beacon") {
        info.present = true;
        info.kind = "beacon".into();
        info.label = "Beacon 3D".into();
        info.supports_rapid_scan = false;
        info.supports_tap = true;
        info.tap_cmd = "BEACON_AUTO_CALIBRATE".into();
    } else if names.contains(&"scanner") || names.contains(&"cartographer") {
        info.present = true;
        info.kind = "cartographer".into();
        info.label = "Cartographer 3D".into();
        info.supports_rapid_scan = false;
        info.supports_tap = true;
        info.tap_cmd = "CARTOGRAPHER_TOUCH_CALIBRATE".into();
    } else if names.contains(&"bltouch") {
        info.present = true;
        info.kind = "bltouch".into();
        info.label = "BLTouch".into();
    } else if names.contains(&"load_cell_probe") {
        info.present = true;
        info.kind = "load_cell".into();
        info.label = "Load Cell Probe".into();
        info.supports_tap = true;
        info.tap_cmd = "PROBE_CALIBRATE".into();
    } else if names.contains(&"dockable_probe") {
        info.present = true;
        info.kind = "dockable".into();
        info.label = "Dockable Probe".into();
    } else if names.contains(&"smart_effector") {
        info.present = true;
        info.kind = "smart_effector".into();
        info.label = "Smart Effector".into();
        info.supports_tap = true;
        info.tap_cmd = "PROBE_CALIBRATE".into();
    } else if names.contains(&"probe") {
        info.present = true;
        info.kind = "probe".into();
        info.label = "Probe".into();
        if has_tap_macro {
            info.supports_tap = true;
            info.tap_cmd = "PROBE_CALIBRATE".into();
        }
    }
    info
}

fn maybe_fetch_metadata(
    status: &Value,
    last_filename: &mut String,
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    if let Some(fname) = status
        .get("print_stats")
        .and_then(|p| p.get("filename"))
        .and_then(|v| v.as_str())
    {
        if fname.is_empty() {
            // Clear cached filename so re-printing the same file re-fetches metadata & ETA
            *last_filename = String::new();
        } else if fname != last_filename {
            *last_filename = fname.to_string();
            let h = http.clone();
            let b = base_url.to_string();
            let k = api_key.to_string();
            let f = fname.to_string();
            let tx = evt_tx.clone();
            tokio::spawn(async move {
                fetch_file_metadata(&h, &b, &k, &f, &tx).await;
            });
        }
    }
}

fn spawn_rest_initial(
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    custom_webcam_url: String,
    evt_tx: mpsc::UnboundedSender<MoonrakerEvent>,
) {
    tokio::spawn(async move {
        fetch_server_warnings(&http, &base_url, &api_key, &evt_tx).await;
        fetch_announcements(&http, &base_url, &api_key, &evt_tx).await;
        fetch_gcode_store(&http, &base_url, &api_key, &evt_tx).await;
        fetch_temp_store(&http, &base_url, &api_key, &evt_tx).await;
        fetch_files(&http, &base_url, &api_key, &evt_tx).await;
        fetch_power_devices(&http, &base_url, &api_key, &evt_tx).await;
        fetch_webcams(&http, &base_url, &api_key, &custom_webcam_url, &evt_tx).await;
        fetch_history(&http, &base_url, &api_key, &evt_tx).await;
        fetch_updates(&http, &base_url, &api_key, false, &evt_tx).await;
        fetch_host_stats(&http, &base_url, &api_key, &evt_tx).await;
        fetch_system_info(&http, &base_url, &api_key, &evt_tx).await;
        fetch_job_queue(&http, &base_url, &api_key, &evt_tx).await;
    });
}

async fn fetch_gcode_store(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let url = format!("{base_url}/server/gcode_store?count=200");
    let Some(data) = http_get_json(http, &url, api_key).await else {
        return;
    };
    let Some(arr) = data
        .get("result")
        .and_then(|r| r.get("gcode_store"))
        .and_then(|v| v.as_array())
    else {
        return;
    };
    let mut entries = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(msg) = item.get("message").and_then(|v| v.as_str()) else {
            continue;
        };
        let filtered: Vec<&str> = msg
            .lines()
            .filter(|line| {
                let t = line.trim();
                let s = t.strip_prefix("//").map(str::trim).unwrap_or(t);
                !s.starts_with("action:prompt_")
            })
            .collect();
        if filtered.is_empty() {
            continue;
        }
        let clean_msg = filtered.join("\n");
        let ts = item.get("time").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let time_str = chrono::Local
            .timestamp_opt(ts as i64, 0)
            .earliest()
            .map(|dt| dt.format("%H:%M:%S").to_string())
            .unwrap_or_else(|| "00:00:00".into());
        let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("response");
        let lead = clean_msg.trim_start();
        let kind = if ty == "command" {
            ConsoleKind::Send
        } else if lead.starts_with("!!") || lead.starts_with("Error") {
            ConsoleKind::Error
        } else {
            ConsoleKind::Recv
        };
        entries.push((ts, time_str, kind, clean_msg));
    }
    if !entries.is_empty() {
        let _ = evt_tx.send(MoonrakerEvent::GcodeStoreLoaded(entries));
    }
}

async fn fetch_system_info(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let Some(data) = http_get_json(http, &format!("{base_url}/machine/system_info"), api_key).await else {
        return;
    };
    if let Some(arr) = data
        .get("result")
        .and_then(|r| r.get("system_info"))
        .and_then(|s| s.get("available_services"))
        .and_then(|v| v.as_array())
    {
        let mut svcs: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
        if !svcs.is_empty() {
            svcs.sort();
            let _ = evt_tx.send(MoonrakerEvent::AvailableServicesUpdated(svcs));
        }
    }
}

fn parse_proc_stats_value(res: &Value) -> Option<HostStats> {
    let mut stats = HostStats::default();
    stats.host_temp = res
        .get("cpu_temp")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0) as f32;
    if let Some(cu) = res
        .get("system_cpu_usage")
        .and_then(|c| c.get("cpu"))
        .and_then(|v| v.as_f64())
    {
        stats.cpu_usage = cu as f32;
    }
    if let Some(mem) = res.get("system_memory") {
        let total_kb = mem.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
        let used_kb = mem.get("used").and_then(|v| v.as_u64()).unwrap_or(0);
        stats.mem_total_mb = total_kb / 1024;
        stats.mem_used_mb = used_kb / 1024;
    }
    Some(stats)
}

async fn http_get_json(http: &reqwest::Client, url: &str, api_key: &str) -> Option<Value> {
    let mut req = http.get(url);
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", api_key);
    }
    req.send().await.ok()?.json::<Value>().await.ok()
}

async fn fetch_temp_store(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let url = format!("{base_url}/server/temperature_store?include_monitors=true");
    let Some(data) = http_get_json(http, &url, api_key).await else {
        return;
    };
    let Some(res) = data.get("result") else {
        return;
    };
    let extract = |obj: &str, field: &str| -> Vec<f32> {
        res.get(obj)
            .and_then(|o| o.get(field))
            .and_then(|a| a.as_array())
            .map(|arr| {
                arr.iter()
                    .rev()
                    .take(120)
                    .filter_map(|v| v.as_f64().map(|x| x as f32))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect()
            })
            .unwrap_or_default()
    };
    let ext = extract("extruder", "temperatures");
    let ext_target = extract("extruder", "targets");
    let bed = extract("heater_bed", "temperatures");
    let bed_target = extract("heater_bed", "targets");
    let chamber_key = res
        .as_object()
        .and_then(|m| {
            m.keys()
                .find(|k| {
                    let kl = k.to_lowercase();
                    (kl.starts_with("heater_generic ")
                        || kl.starts_with("temperature_fan ")
                        || kl.starts_with("temperature_sensor "))
                        && (kl.contains("chamber") || kl.contains("enclosure"))
                })
                .cloned()
        })
        .unwrap_or_default();
    let chamber = if !chamber_key.is_empty() {
        extract(&chamber_key, "temperatures")
    } else {
        Vec::new()
    };
    if !ext.is_empty() || !bed.is_empty() || !chamber.is_empty() {
        let _ = evt_tx.send(MoonrakerEvent::TempHistory {
            ext,
            ext_target,
            bed,
            bed_target,
            chamber_key,
            chamber,
        });
    }
}

async fn fetch_files(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let url = format!("{base_url}/server/files/list?root=gcodes");
    let Some(data) = http_get_json(http, &url, api_key).await else {
        return;
    };
    let Some(arr) = data.get("result").and_then(|v| v.as_array()) else {
        return;
    };
    let mut files: Vec<GcodeFile> = arr
        .iter()
        .filter_map(|item| {
            let path = item.get("path")?.as_str()?.to_string();
            let name = path.rsplit('/').next().unwrap_or(&path).to_string();
            let size = item.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
            let modified = item.get("modified").and_then(|v| v.as_f64()).unwrap_or(0.0);
            Some(GcodeFile {
                path,
                name,
                size,
                modified,
            })
        })
        .collect();
    files.sort_by(|a, b| {
        b.modified
            .partial_cmp(&a.modified)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let _ = evt_tx.send(MoonrakerEvent::FilesUpdated(files));
}

async fn fetch_config_files(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let url = format!("{base_url}/server/files/list?root=config");
    let Some(data) = http_get_json(http, &url, api_key).await else {
        return;
    };
    let Some(arr) = data.get("result").and_then(|v| v.as_array()) else {
        return;
    };
    let mut files: Vec<ConfigFile> = arr
        .iter()
        .filter_map(|item| {
            let path = item.get("path")?.as_str()?.to_string();
            let size = item.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
            let modified = item.get("modified").and_then(|v| v.as_f64()).unwrap_or(0.0);
            Some(ConfigFile { path, size, modified })
        })
        .collect();
    files.sort_by(|a, b| {
        let rank = |p: &str| match p {
            "printer.cfg" => 0,
            "moonraker.conf" => 1,
            "mainsail.cfg" | "fluidd.cfg" => 2,
            _ if !p.contains('/') => 3,
            _ => 4,
        };
        rank(&a.path)
            .cmp(&rank(&b.path))
            .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
    });
    let _ = evt_tx.send(MoonrakerEvent::ConfigFilesUpdated(files));
}

async fn fetch_announcements(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let url = format!("{base_url}/server/announcements/list");
    let Some(data) = http_get_json(http, &url, api_key).await else {
        return;
    };
    let Some(entries) = data
        .get("result")
        .and_then(|r| r.get("entries"))
        .and_then(|v| v.as_array())
    else {
        return;
    };
    let active: Vec<AnnouncementEntry> = entries
        .iter()
        .filter(|e| !e.get("dismissed").and_then(|v| v.as_bool()).unwrap_or(false))
        .filter_map(|e| {
            let entry_id = e.get("entry_id")?.as_str()?.to_string();
            let title = e
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Announcement")
                .to_string();
            let description = e
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let raw_url = e.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let url = if raw_url.starts_with("http://") || raw_url.starts_with("https://") {
                raw_url.to_string()
            } else {
                String::new()
            };
            let source = e
                .get("source")
                .and_then(|v| v.as_str())
                .unwrap_or("moonraker")
                .to_string();
            Some(AnnouncementEntry {
                entry_id,
                title,
                description,
                url,
                source,
            })
        })
        .collect();
    let _ = evt_tx.send(MoonrakerEvent::AnnouncementsUpdated(active));
}

/// On-demand MCU health query (no global WebSocket chatter):
/// lists `mcu` / `mcu *` objects and queries only `["last_stats", "mcu_version"]`.
async fn fetch_mcu_health(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let Some(list_data) = http_get_json(http, &format!("{base_url}/printer/objects/list"), api_key).await else {
        return;
    };
    let Some(objs) = list_data
        .get("result")
        .and_then(|r| r.get("objects"))
        .and_then(|v| v.as_array())
    else {
        return;
    };
    let mcu_keys: Vec<String> = objs
        .iter()
        .filter_map(|v| v.as_str())
        .filter(|&o| o == "mcu" || o.starts_with("mcu "))
        .map(|s| s.to_string())
        .collect();
    if mcu_keys.is_empty() {
        return;
    }
    let mut query_objs = serde_json::Map::new();
    for k in &mcu_keys {
        query_objs.insert(k.clone(), json!(["last_stats", "mcu_version"]));
    }
    let mut req = http
        .post(format!("{base_url}/printer/objects/query"))
        .json(&json!({ "objects": Value::Object(query_objs) }));
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", api_key);
    }
    let Ok(resp) = req.send().await else { return };
    let Ok(data) = resp.json::<Value>().await else { return };
    let Some(status) = data
        .get("result")
        .and_then(|r| r.get("status"))
        .and_then(|v| v.as_object())
    else {
        return;
    };
    let mut entries = Vec::new();
    for k in mcu_keys {
        if let Some(m) = status.get(&k) {
            let name = k.strip_prefix("mcu ").unwrap_or("mcu").to_string();
            let version = m
                .get("mcu_version")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let stats = m.get("last_stats");
            let awake_sec = stats
                .and_then(|s| s.get("mcu_awake"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let awake_pct = ((awake_sec / 5.0) * 100.0).clamp(0.0, 100.0) as f32;
            let bytes_retransmit = stats
                .and_then(|s| s.get("bytes_retransmit"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let bytes_invalid = stats
                .and_then(|s| s.get("bytes_invalid"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            entries.push(McuHealthEntry {
                name,
                mcu_version: version,
                awake_pct,
                bytes_retransmit,
                prev_retransmit: None,
                bytes_invalid,
            });
        }
    }
    let _ = evt_tx.send(MoonrakerEvent::McuHealthUpdated(entries));
}

/// Streams `/server/files/klippy.log` directly to disk in O(1) RAM (safe for 100MB+ logs).
async fn stream_download_klippy_log(
    base_url: &str,
    api_key: &str,
    dest: PathBuf,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    use tokio::io::AsyncWriteExt;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(120))
        .build()
        .unwrap_or_default();
    let url = format!("{base_url}/server/files/klippy.log");
    let mut req = client.get(&url);
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", api_key);
    }
    let mut resp = match req.send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!(
                "Failed to download klippy.log (HTTP {})",
                r.status()
            )));
            return;
        }
        Err(e) => {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!(
                "klippy.log download error: {e}"
            )));
            return;
        }
    };
    let mut file = match tokio::fs::File::create(&dest).await {
        Ok(f) => f,
        Err(e) => {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!(
                "Could not create log file: {e}"
            )));
            return;
        }
    };
    let mut total: u64 = 0;
    while let Ok(Some(chunk)) = resp.chunk().await {
        total += chunk.len() as u64;
        if let Err(e) = file.write_all(&chunk).await {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Write error: {e}")));
            return;
        }
    }
    let _ = file.flush().await;
    let _ = evt_tx.send(MoonrakerEvent::Toast(format!(
        "Saved klippy.log ({})",
        crate::state::format_bytes(total)
    )));
}

fn encode_uri_path(path: &str) -> String {
    path.split('/')
        .map(|seg| {
            url::form_urlencoded::byte_serialize(seg.as_bytes())
                .collect::<String>()
                .replace('+', "%20")
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn is_config_image_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".gif")
        || lower.ends_with(".bmp")
}

async fn read_config_file(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    path: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024; // 2 MB cap for text editor
    const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024; // 16 MB cap for images
    let encoded = encode_uri_path(path);
    let url = format!("{base_url}/server/files/config/{encoded}");
    let mut req = http.get(&url);
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", api_key);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            let is_img = is_config_image_path(path);
            let limit = if is_img { MAX_IMAGE_BYTES } else { MAX_TEXT_BYTES };
            if let Some(cl) = resp.content_length() {
                if cl as usize > limit {
                    let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!(
                        "{path} is too large to open in editor ({:.1} MB)",
                        cl as f64 / (1024.0 * 1024.0)
                    )));
                    return;
                }
            }
            let mut stream = resp.bytes_stream();
            let mut bytes = Vec::new();
            while let Some(chunk_res) = stream.next().await {
                match chunk_res {
                    Ok(chunk) => {
                        if bytes.len().saturating_add(chunk.len()) > limit {
                            let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!(
                                "{path} exceeds maximum allowed size ({:.1} MB)",
                                limit as f64 / (1024.0 * 1024.0)
                            )));
                            return;
                        }
                        bytes.extend_from_slice(&chunk);
                    }
                    Err(e) => {
                        let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!(
                            "Failed to read {path}: {e}"
                        )));
                        return;
                    }
                }
            }
            if is_img {
                let _ = evt_tx.send(MoonrakerEvent::ConfigImageLoaded {
                    path: path.to_string(),
                    bytes,
                });
            } else {
                match String::from_utf8(bytes) {
                    Ok(content) => {
                        let _ = evt_tx.send(MoonrakerEvent::ConfigFileLoaded {
                            path: path.to_string(),
                            content,
                        });
                    }
                    Err(_) => {
                        let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!(
                            "{path} is a binary file (not UTF-8 text)"
                        )));
                    }
                }
            }
        }
        Ok(resp) => {
            let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!(
                "Could not open {path} (HTTP {})",
                resp.status()
            )));
        }
        Err(e) => {
            let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!(
                "Could not open {path}: {e}"
            )));
        }
    }
}

async fn upload_config_file(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    local_path: PathBuf,
    target_dir: String,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let filename = local_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("upload.cfg")
        .to_string();
    let bytes = match tokio::fs::read(&local_path).await {
        Ok(b) => b,
        Err(e) => {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Failed to read file: {e}")));
            return;
        }
    };
    let part = reqwest::multipart::Part::bytes(bytes).file_name(filename.clone());
    let mut form = reqwest::multipart::Form::new()
        .text("root", "config")
        .part("file", part);
    if !target_dir.is_empty() {
        form = form.text("path", target_dir.clone());
    }
    let mut req = http
        .post(format!("{base_url}/server/files/upload"))
        .multipart(form);
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", api_key);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            let dest = if target_dir.is_empty() {
                filename
            } else {
                format!("{target_dir}/{filename}")
            };
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Uploaded {dest}")));
            fetch_config_files(http, base_url, api_key, evt_tx).await;
        }
        Ok(resp) => {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!(
                "Upload failed (HTTP {})",
                resp.status()
            )));
        }
        Err(e) => {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Upload failed: {e}")));
        }
    }
}

async fn save_config_file(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    path: &str,
    content: String,
    restart_firmware: bool,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let (dir, filename) = match path.rsplit_once('/') {
        Some((d, f)) => (Some(d.to_string()), f.to_string()),
        None => (None, path.to_string()),
    };
    let saved_content = content.clone();
    let part = match reqwest::multipart::Part::bytes(content.into_bytes())
        .file_name(filename)
        .mime_str("text/plain")
    {
        Ok(p) => p,
        Err(e) => {
            let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!("Save error: {e}")));
            return;
        }
    };
    let mut form = reqwest::multipart::Form::new()
        .text("root", "config")
        .part("file", part);
    if let Some(d) = dir {
        if !d.is_empty() {
            form = form.text("path", d);
        }
    }
    let mut req = http
        .post(format!("{base_url}/server/files/upload"))
        .multipart(form);
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", api_key);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            let mut restarted = false;
            let mut restart_error = None;
            if restart_firmware {
                let mut r = http.post(format!("{base_url}/printer/firmware_restart"));
                if !api_key.is_empty() {
                    r = r.header("X-Api-Key", api_key);
                }
                match r.send().await {
                    Ok(rr) if rr.status().is_success() => {
                        restarted = true;
                    }
                    Ok(rr) => {
                        restart_error = Some(format!("HTTP {}", rr.status()));
                    }
                    Err(e) => {
                        restart_error = Some(e.to_string());
                    }
                }
            }
            let _ = evt_tx.send(MoonrakerEvent::ConfigFileSaved {
                path: path.to_string(),
                saved_content,
                restarted,
                restart_error,
            });
            fetch_config_files(http, base_url, api_key, evt_tx).await;
        }
        Ok(resp) => {
            let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!(
                "Failed to save {path} (HTTP {})",
                resp.status()
            )));
        }
        Err(e) => {
            let _ = evt_tx.send(MoonrakerEvent::ConfigOpFailed(format!(
                "Failed to save {path}: {e}"
            )));
        }
    }
}

async fn fetch_file_metadata(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    filename: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let url = format!(
        "{base_url}/server/files/metadata?filename={}",
        url::form_urlencoded::byte_serialize(filename.as_bytes()).collect::<String>()
    );
    let Some(data) = http_get_json(http, &url, api_key).await else {
        return;
    };
    let Some(res) = data.get("result") else {
        return;
    };
    let estimated_time = res.get("estimated_time").and_then(|v| v.as_f64());
    let layer_count = res
        .get("layer_count")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32);
    let gcode_start_byte = res.get("gcode_start_byte").and_then(|v| v.as_u64());
    let gcode_end_byte = res.get("gcode_end_byte").and_then(|v| v.as_u64());
    let filament_total = res.get("filament_total").and_then(|v| v.as_f64());
    let object_height = res
        .get("object_height")
        .and_then(|v| v.as_f64())
        .map(|v| v as f32);
    let first_layer_height = res
        .get("first_layer_height")
        .and_then(|v| v.as_f64())
        .map(|v| v as f32);
    let layer_height = res
        .get("layer_height")
        .and_then(|v| v.as_f64())
        .map(|v| v as f32);

    let mut thumbnail = None;
    if let Some(thumbs) = res.get("thumbnails").and_then(|v| v.as_array()) {
        if let Some(best) = thumbs.iter().max_by_key(|t| {
            let w = t.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
            let h = t.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
            w * h
        }) {
            if let Some(rel) = best.get("relative_path").and_then(|v| v.as_str()) {
                let folder = filename
                    .rsplit_once('/')
                    .map(|(dir, _)| format!("{dir}/"))
                    .unwrap_or_default();
                let encoded_path: String = format!("{folder}{rel}")
                    .split('/')
                    .map(|seg| {
                        url::form_urlencoded::byte_serialize(seg.as_bytes())
                            .collect::<String>()
                            .replace('+', "%20")
                    })
                    .collect::<Vec<_>>()
                    .join("/");
                let thumb_url = format!("{base_url}/server/files/gcodes/{encoded_path}");
                let mut req = http.get(&thumb_url);
                if !api_key.is_empty() {
                    req = req.header("X-Api-Key", api_key);
                }
                if let Ok(resp) = req.send().await {
                    if resp.status().is_success() {
                        if let Ok(bytes) = resp.bytes().await {
                            thumbnail = Some(bytes.to_vec());
                        }
                    }
                }
            }
        }
    }

    let _ = evt_tx.send(MoonrakerEvent::FileMetadata {
        estimated_time,
        layer_count,
        gcode_start_byte,
        gcode_end_byte,
        filament_total,
        object_height,
        first_layer_height,
        layer_height,
        thumbnail,
    });
}

/// On-demand single-file metadata fetch for the Pre-Flight Confirmation card.
/// Retries up to `retries` times (~500ms apart) when Moonraker is still parsing a freshly uploaded file.
async fn fetch_gcode_range(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    filename: &str,
    start_byte: u64,
    end_byte: u64,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let encoded: String = filename
        .split('/')
        .map(|seg| {
            url::form_urlencoded::byte_serialize(seg.as_bytes())
                .collect::<String>()
                .replace('+', "%20")
        })
        .collect::<Vec<_>>()
        .join("/");
    let url = format!("{base_url}/server/files/gcodes/{encoded}");
    let mut req = http
        .get(&url)
        .header("Range", format!("bytes={start_byte}-{end_byte}"))
        .timeout(Duration::from_secs(4));
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", api_key);
    }
    if let Ok(resp) = req.send().await {
        let code = resp.status().as_u16();
        let valid_range = code == 206
            || (code == 200
                && start_byte == 0
                && resp.content_length().unwrap_or(0) <= 512 * 1024);
        if valid_range {
            if let Ok(bytes) = resp.bytes().await {
                let _ = evt_tx.send(MoonrakerEvent::GcodeRangeLoaded {
                    filename: filename.to_string(),
                    start_byte,
                    bytes: bytes.to_vec(),
                });
            }
        }
    }
}

async fn fetch_preflight_metadata(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    filename: &str,
    retries: u8,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let url = format!(
        "{base_url}/server/files/metadata?filename={}",
        url::form_urlencoded::byte_serialize(filename.as_bytes()).collect::<String>()
    );
    let mut last_meta = PreflightMetadata {
        filename: filename.to_string(),
        ..Default::default()
    };
    let attempts = retries.max(1);
    for attempt in 0..attempts {
        if let Some(data) = http_get_json(http, &url, api_key).await {
            if let Some(res) = data.get("result") {
                last_meta.estimated_time = res.get("estimated_time").and_then(|v| v.as_f64());
                last_meta.filament_total_mm = res.get("filament_total").and_then(|v| v.as_f64());
                last_meta.filament_weight_g =
                    res.get("filament_weight_total").and_then(|v| v.as_f64());
                last_meta.filament_type = res
                    .get("filament_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                last_meta.nozzle_diameter = res
                    .get("nozzle_diameter")
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32);
                last_meta.first_layer_extr_temp = res
                    .get("first_layer_extr_temp")
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32);
                last_meta.first_layer_bed_temp = res
                    .get("first_layer_bed_temp")
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32);
                last_meta.layer_height = res
                    .get("layer_height")
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32);

                if let Some(thumbs) = res.get("thumbnails").and_then(|v| v.as_array()) {
                    if let Some(best) = thumbs.iter().max_by_key(|t| {
                        let w = t.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
                        let h = t.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
                        w * h
                    }) {
                        if let Some(rel) = best.get("relative_path").and_then(|v| v.as_str()) {
                            let folder = filename
                                .rsplit_once('/')
                                .map(|(dir, _)| format!("{dir}/"))
                                .unwrap_or_default();
                            let encoded_path: String = format!("{folder}{rel}")
                                .split('/')
                                .map(|seg| {
                                    url::form_urlencoded::byte_serialize(seg.as_bytes())
                                        .collect::<String>()
                                        .replace('+', "%20")
                                })
                                .collect::<Vec<_>>()
                                .join("/");
                            let thumb_url =
                                format!("{base_url}/server/files/gcodes/{encoded_path}");
                            let mut req = http.get(&thumb_url);
                            if !api_key.is_empty() {
                                req = req.header("X-Api-Key", api_key);
                            }
                            if let Ok(resp) = req.send().await {
                                if resp.status().is_success() {
                                    if let Ok(bytes) = resp.bytes().await {
                                        last_meta.thumbnail = Some(bytes.to_vec());
                                    }
                                }
                            }
                        }
                    }
                }

                let has_useful = last_meta.estimated_time.is_some()
                    || last_meta.first_layer_extr_temp.is_some()
                    || last_meta.thumbnail.is_some();
                if has_useful || attempt + 1 >= attempts {
                    break;
                }
            }
        }
        if attempt + 1 < attempts {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    let _ = evt_tx.send(MoonrakerEvent::PreflightMetadataLoaded(last_meta));
}

/// Lightweight on-demand probe for an inactive printer profile in the top-bar switcher popover.
/// Uses a strict 1.5s timeout so powered-off `.local` hosts never stall the UI.
/// Returns `(status_label, tier)` where tier: 0=idle, 1=printing, 2=paused/error, 3=offline.
pub async fn probe_profile_status(base_url: String, api_key: String) -> (String, i32) {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(1200))
        .timeout(Duration::from_millis(1500))
        .build()
        .unwrap_or_default();
    let url = format!(
        "{base_url}/printer/objects/query?print_stats&virtual_sdcard&extruder"
    );
    let mut req = client.get(&url);
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", &api_key);
    }
    let Ok(Ok(resp)) = tokio::time::timeout(Duration::from_millis(1500), req.send()).await else {
        return ("Offline".into(), 3);
    };
    if !resp.status().is_success() {
        return ("Offline".into(), 3);
    }
    let Ok(val) = resp.json::<Value>().await else {
        return ("Online".into(), 0);
    };
    let Some(st) = val.get("result").and_then(|r| r.get("status")) else {
        return ("Online".into(), 0);
    };
    let pstate = st
        .get("print_stats")
        .and_then(|p| p.get("state"))
        .and_then(|v| v.as_str())
        .unwrap_or("standby");
    let prog = st
        .get("virtual_sdcard")
        .and_then(|v| v.get("progress"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let ext = st
        .get("extruder")
        .and_then(|e| e.get("temperature"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    match pstate {
        "printing" => (format!("Printing {:.0}% · {ext:.0}°C", prog * 100.0), 1),
        "paused" => (format!("Paused · {ext:.0}°C"), 2),
        "error" => (format!("Error · {ext:.0}°C"), 2),
        "complete" => (format!("Complete · {ext:.0}°C"), 0),
        _ => (format!("Idle · {ext:.0}°C"), 0),
    }
}

async fn fetch_power_devices(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let url = format!("{base_url}/machine/device_power/devices");
    let Some(data) = http_get_json(http, &url, api_key).await else {
        return;
    };
    let Some(arr) = data
        .get("result")
        .and_then(|r| r.get("devices"))
        .and_then(|v| v.as_array())
    else {
        return;
    };
    let devices = arr
        .iter()
        .filter_map(|d| {
            Some(PowerDevice {
                device: d.get("device")?.as_str()?.to_string(),
                status: d
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("off")
                    .to_string(),
                locked_while_printing: d
                    .get("locked_while_printing")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            })
        })
        .collect();
    let _ = evt_tx.send(MoonrakerEvent::PowerDevicesUpdated(devices));
}

async fn fetch_webcams(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    custom_webcam_url: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    if !custom_webcam_url.is_empty() {
        let resolved = resolve_cam_url(base_url, custom_webcam_url);
        let snap = if resolved.contains("action=stream") {
            resolved.replace("action=stream", "action=snapshot")
        } else {
            String::new()
        };
        let _ = evt_tx.send(MoonrakerEvent::WebcamsDiscovered(vec![WebcamInfo {
            name: "Custom Camera".into(),
            stream_url: resolved,
            snapshot_url: snap,
            flip_h: false,
            flip_v: false,
            rotation: 0,
        }]));
        return;
    }

    let url = format!("{base_url}/server/webcams/list");
    if let Some(data) = http_get_json(http, &url, api_key).await {
        if let Some(cams) = data
            .get("result")
            .and_then(|r| r.get("webcams"))
            .and_then(|v| v.as_array())
        {
            let discovered: Vec<WebcamInfo> = cams
                .iter()
                .filter(|c| c.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true))
                .map(|cam| {
                    let name = cam
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Printer Camera")
                        .to_string();
                    let stream = resolve_cam_url(
                        base_url,
                        cam.get("stream_url").and_then(|v| v.as_str()).unwrap_or(""),
                    );
                    let snap = resolve_cam_url(
                        base_url,
                        cam.get("snapshot_url")
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                    );
                    let flip_h = cam
                        .get("flip_horizontal")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let flip_v = cam
                        .get("flip_vertical")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let rotation = cam
                        .get("rotation")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u16;
                    WebcamInfo {
                        name,
                        stream_url: stream,
                        snapshot_url: snap,
                        flip_h,
                        flip_v,
                        rotation,
                    }
                })
                .collect();
            if !discovered.is_empty() {
                let _ = evt_tx.send(MoonrakerEvent::WebcamsDiscovered(discovered));
                return;
            }
        }
    }

    let _ = evt_tx.send(MoonrakerEvent::WebcamsDiscovered(vec![WebcamInfo {
        name: "Printer Camera".into(),
        stream_url: format!("{base_url}/webcam/?action=stream"),
        snapshot_url: format!("{base_url}/webcam/?action=snapshot"),
        flip_h: false,
        flip_v: false,
        rotation: 0,
    }]));
}

async fn upload_gcode(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    local_path: PathBuf,
    start_print: bool,
    open_preflight: bool,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let fname = local_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "upload.gcode".into());
    let Ok(bytes) = tokio::fs::read(&local_path).await else {
        let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Could not read {fname}")));
        return;
    };
    let part = reqwest::multipart::Part::bytes(bytes).file_name(fname.clone());
    let mut form = reqwest::multipart::Form::new()
        .part("file", part)
        .text("root", "gcodes");
    if start_print {
        form = form.text("print", "true");
    }
    let mut req = http
        .post(format!("{base_url}/server/files/upload"))
        .multipart(form);
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", api_key);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Uploaded {fname}")));
            fetch_files(http, base_url, api_key, evt_tx).await;
            if open_preflight {
                let _ = evt_tx.send(MoonrakerEvent::GcodeUploadedForPreflight(fname.clone()));
                fetch_preflight_metadata(http, base_url, api_key, &fname, 3, evt_tx).await;
            }
        }
        Ok(resp) => {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!(
                "Upload failed: HTTP {}",
                resp.status()
            )));
        }
        Err(e) => {
            let _ = evt_tx.send(MoonrakerEvent::Toast(format!("Upload error: {e}")));
        }
    }
}

async fn fetch_history(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let mut jobs = Vec::new();
    if let Some(data) = http_get_json(
        http,
        &format!("{base_url}/server/history/list?limit=40&order=desc"),
        api_key,
    )
    .await
    {
        if let Some(arr) = data
            .get("result")
            .and_then(|r| r.get("jobs"))
            .and_then(|v| v.as_array())
        {
            for item in arr {
                jobs.push(HistoryJob {
                    job_id: item
                        .get("job_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    filename: item
                        .get("filename")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown")
                        .to_string(),
                    status: item
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_string(),
                    print_duration: item
                        .get("print_duration")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0),
                    filament_used_mm: item
                        .get("filament_used")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0),
                    start_time: item
                        .get("start_time")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0),
                });
            }
        }
    }

    let mut totals = HistoryTotals::default();
    if let Some(data) = http_get_json(http, &format!("{base_url}/server/history/totals"), api_key).await {
        if let Some(jt) = data.get("result").and_then(|r| r.get("job_totals")) {
            totals.total_jobs = jt.get("total_jobs").and_then(|v| v.as_u64()).unwrap_or(0);
            totals.total_print_time = jt
                .get("total_print_time")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            totals.total_filament_mm = jt
                .get("total_filament_used")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
        }
    }

    let _ = evt_tx.send(MoonrakerEvent::HistoryUpdated { jobs, totals });
}

async fn fetch_updates(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    refresh: bool,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let url = if refresh {
        format!("{base_url}/machine/update/status?refresh=true")
    } else {
        format!("{base_url}/machine/update/status")
    };
    let mut req = http.get(&url);
    if refresh {
        req = req.timeout(Duration::from_secs(45));
    }
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", api_key);
    }
    let data: Value = match req.send().await {
        Ok(r) if r.status().is_success() => match r.json().await {
            Ok(v) => v,
            Err(_) => return,
        },
        _ => return,
    };
    let Some(vi) = data
        .get("result")
        .and_then(|r| r.get("version_info"))
        .and_then(|v| v.as_object())
    else {
        return;
    };
    let mut updates = Vec::new();
    for (name, val) in vi {
        let ctype = val
            .get("configured_type")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        // Skip undetected / non-updatable metadata entries like Mainsail
        if name != "system"
            && !matches!(
                ctype,
                "git_repo" | "web" | "zip" | "executable" | "python" | ""
            )
        {
            continue;
        }
        let cur = val
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("—")
            .to_string();
        let rem = val
            .get("remote_version")
            .and_then(|v| v.as_str())
            .unwrap_or(&cur)
            .to_string();
        let pkg_count = val
            .get("package_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        // For git repos, only flag update when commits_behind is non-empty (avoids dirty/ahead false positives)
        let needs = if name == "system" {
            pkg_count > 0
        } else if ctype == "git_repo" || val.get("commits_behind").is_some() {
            val.get("commits_behind")
                .and_then(|v| v.as_array())
                .map(|a| !a.is_empty())
                .unwrap_or(false)
        } else {
            cur != rem && rem != "—" && cur != "—"
        };
        let rem_label = if pkg_count > 0 {
            format!("{pkg_count} packages")
        } else {
            rem
        };
        updates.push(UpdateComponent {
            name: name.clone(),
            current_version: cur,
            remote_version: rem_label,
            needs_update: needs,
        });
    }
    updates.sort_by(|a, b| a.name.cmp(&b.name));
    let _ = evt_tx.send(MoonrakerEvent::UpdatesUpdated(updates));
}

async fn fetch_host_stats(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let Some(data) = http_get_json(http, &format!("{base_url}/machine/proc_stats"), api_key).await else {
        return;
    };
    let Some(res) = data.get("result") else {
        return;
    };
    let mut stats = HostStats::default();
    stats.host_temp = res
        .get("cpu_temp")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0) as f32;
    if let Some(cu) = res
        .get("system_cpu_usage")
        .and_then(|c| c.get("cpu"))
        .and_then(|v| v.as_f64())
    {
        stats.cpu_usage = cu as f32;
    }
    if let Some(mem) = res.get("system_memory") {
        let total_kb = mem.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
        let used_kb = mem.get("used").and_then(|v| v.as_u64()).unwrap_or(0);
        stats.mem_total_mb = total_kb / 1024;
        stats.mem_used_mb = used_kb / 1024;
    }
    let _ = evt_tx.send(MoonrakerEvent::HostStatsUpdated(stats));
}

async fn fetch_server_warnings(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let Some(data) = http_get_json(http, &format!("{base_url}/server/info"), api_key).await else {
        return;
    };
    if let Some(arr) = data
        .get("result")
        .and_then(|r| r.get("warnings"))
        .and_then(|v| v.as_array())
    {
        let warnings: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
        let _ = evt_tx.send(MoonrakerEvent::ServerWarningsUpdated(warnings));
    }
}

async fn fetch_job_queue(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    evt_tx: &mpsc::UnboundedSender<MoonrakerEvent>,
) {
    let Some(data) =
        http_get_json(http, &format!("{base_url}/server/job_queue/status"), api_key).await
    else {
        return;
    };
    let Some(res) = data.get("result") else {
        return;
    };
    let queue_state = res
        .get("queue_state")
        .and_then(|v| v.as_str())
        .unwrap_or("ready")
        .to_string();
    let jobs = res
        .get("queued_jobs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|j| {
                    Some(QueuedJob {
                        job_id: j.get("job_id")?.as_str()?.to_string(),
                        filename: j.get("filename")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let _ = evt_tx.send(MoonrakerEvent::JobQueueUpdated {
        jobs: Some(jobs),
        queue_state,
    });
}

fn resolve_cam_url(base_url: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return trimmed.to_string();
    }
    if let Ok(base) = Url::parse(base_url) {
        if let Ok(joined) = base.join(trimmed) {
            return joined.to_string();
        }
    }
    format!(
        "{}/{}",
        base_url.trim_end_matches('/'),
        trimmed.trim_start_matches('/')
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_stock_klipper_eddy_probe_supports_native_tap() {
        let objs = vec![
            json!("probe"),
            json!("manual_probe"),
            json!("probe_eddy_current btt_eddy"),
            json!("temperature_probe btt_eddy"),
        ];
        let info = detect_probe_info(&objs);
        assert!(info.present);
        assert_eq!(info.kind, "eddy");
        assert_eq!(info.chip_name, "btt_eddy");
        assert!(info.has_temp_probe);
        assert_eq!(info.temp_probe_name, "btt_eddy");
        assert!(info.supports_rapid_scan);
        assert!(info.supports_tap);
        assert_eq!(info.tap_cmd, "PROBE_EDDY_CURRENT_TAP_CALIBRATE");
    }

    #[test]
    fn detect_load_cell_probe_sets_kind_and_tap() {
        let objs = vec![json!("load_cell_probe"), json!("manual_probe")];
        let info = detect_probe_info(&objs);
        assert!(info.present);
        assert_eq!(info.kind, "load_cell");
        assert!(info.supports_tap);
    }
}


