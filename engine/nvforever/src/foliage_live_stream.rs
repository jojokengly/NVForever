// SPDX-License-Identifier: MIT OR Apache-2.0
//! Loopback-only (`127.0.0.1:17421`) RFC 6455 binary WebSocket GPU frame streamer
//! for external live foliage editors.
//!
//! Strictly gated behind NVForever's standard `dev_mode` opt-in (`--codemod-dev` or
//! `NVF_CODEMOD_DEV=1`) and completely idle (zero GPU readbacks,
//! zero allocations) whenever no WebSocket editor client is connected or streaming
//! is disabled. Uses pure Rust stdlib networking + `rayon` — zero extra Cargo
//! dependencies.

use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::PrimaryWindow;
use rayon::prelude::*;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_LIVE_STREAM_PORT: u16 = 17421;
const MIN_STREAM_WIDTH: u32 = 320;
const MIN_STREAM_HEIGHT: u32 = 180;
const MAX_STREAM_DIM: u32 = 3840;
const MIN_STREAM_FPS: f32 = 1.0;
const MAX_STREAM_FPS: f32 = 60.0;
const IN_FLIGHT_TIMEOUT: Duration = Duration::from_secs(3);
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub struct FoliageLiveStreamPlugin {
    pub enabled: bool,
}

impl Plugin for FoliageLiveStreamPlugin {
    fn build(&self, app: &mut App) {
        if !self.enabled {
            return;
        }
        let port = std::env::var("NVF_FOLIAGE_STREAM_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(DEFAULT_LIVE_STREAM_PORT);

        let hub = LiveStreamHub::new(port);
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => {
                info!(
                    "foliage live stream: WebSocket listening on ws://127.0.0.1:{port}"
                );
                let accept_hub = hub.clone();
                let _ = std::thread::Builder::new()
                    .name("foliage-live-stream-accept".into())
                    .spawn(move || accept_loop(listener, accept_hub));
            }
            Err(e) => {
                warn!(
                    "foliage live stream: could not bind 127.0.0.1:{port}: {e}"
                );
            }
        }

        let worker_hub = hub.clone();
        let _ = std::thread::Builder::new()
            .name("foliage-live-stream-encode".into())
            .spawn(move || encoder_loop(worker_hub));

        app.insert_resource(LiveStreamConfig::default())
            .insert_resource(hub)
            .init_resource::<LiveStreamCaptureState>()
            .add_systems(
                PostUpdate,
                drive_stream_capture.after(bevy::transform::TransformSystems::Propagate),
            );
    }
}

/// Live configuration controlling the WebSocket frame stream.
/// Defaults to `enabled: false` until a browser WebSocket client connects or
/// `POST /api/stream-config` enables it.
#[derive(Resource, Clone, Debug)]
pub struct LiveStreamConfig {
    pub enabled: bool,
    pub target_width: u32,
    pub target_height: u32,
    pub target_fps: f32,
}

impl Default for LiveStreamConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            target_width: 1280,
            target_height: 720,
            target_fps: 20.0,
        }
    }
}

impl LiveStreamConfig {
    pub fn clamped_width(&self) -> u32 {
        if self.target_width == 0 {
            0
        } else {
            self.target_width.clamp(MIN_STREAM_WIDTH, MAX_STREAM_DIM)
        }
    }

    pub fn clamped_height(&self) -> u32 {
        if self.target_height == 0 {
            0
        } else {
            self.target_height.clamp(MIN_STREAM_HEIGHT, MAX_STREAM_DIM)
        }
    }

    pub fn clamped_fps(&self) -> f32 {
        if self.target_fps.is_finite() {
            self.target_fps.clamp(MIN_STREAM_FPS, MAX_STREAM_FPS)
        } else {
            20.0
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PendingCaptureMeta {
    frame_id: u64,
    fov_deg: f32,
    near: f32,
    far: f32,
    cam_pos: [f32; 3],
    cam_quat: [f32; 4],
    game_pos: [f32; 3],
    fps: f32,
    target_width: u32,
    target_height: u32,
    hdr_scale: nvf_play::window_shot::HdrScale,
}

struct RawCapturedFrame {
    meta: PendingCaptureMeta,
    src_width: u32,
    src_height: u32,
    format: TextureFormat,
    data: Vec<u8>,
}

#[derive(Resource, Default)]
struct LiveStreamCaptureState {
    in_flight: bool,
    in_flight_since: Option<Instant>,
    last_spawn: Option<Instant>,
    next_frame_id: u64,
    pending_meta: Option<PendingCaptureMeta>,
    smoothed_fps: f32,
}

struct ClientSlot {
    id: u64,
    closed: AtomicBool,
    latest: Mutex<(u64, Option<Arc<Vec<u8>>>)>,
    cvar: Condvar,
}

impl ClientSlot {
    fn new(id: u64) -> Self {
        Self {
            id,
            closed: AtomicBool::new(false),
            latest: Mutex::new((0, None)),
            cvar: Condvar::new(),
        }
    }

    fn publish(&self, seq: u64, frame: Arc<Vec<u8>>) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut guard) = self.latest.lock() {
            *guard = (seq, Some(frame));
            self.cvar.notify_one();
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.cvar.notify_all();
    }
}

struct LiveStreamHubInner {
    port: u16,
    next_client_id: AtomicU64,
    broadcast_seq: AtomicU64,
    last_frame_id: AtomicU64,
    client_count: AtomicUsize,
    client_connected_pulse: AtomicBool,
    clients: Mutex<Vec<Arc<ClientSlot>>>,
    pending_raw: Mutex<Option<RawCapturedFrame>>,
    pending_cvar: Condvar,
}

/// Thread-safe handle shared between the Bevy capture observer, the HTTP live
/// link status endpoint, the background encoder thread, and WebSocket client
/// threads.
#[derive(Resource, Clone)]
pub struct LiveStreamHub {
    inner: Arc<LiveStreamHubInner>,
}

impl LiveStreamHub {
    fn new(port: u16) -> Self {
        Self {
            inner: Arc::new(LiveStreamHubInner {
                port,
                next_client_id: AtomicU64::new(1),
                broadcast_seq: AtomicU64::new(0),
                last_frame_id: AtomicU64::new(0),
                client_count: AtomicUsize::new(0),
                client_connected_pulse: AtomicBool::new(false),
                clients: Mutex::new(Vec::new()),
                pending_raw: Mutex::new(None),
                pending_cvar: Condvar::new(),
            }),
        }
    }

    #[inline]
    pub fn client_count(&self) -> usize {
        self.inner.client_count.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn port(&self) -> u16 {
        self.inner.port
    }

    #[inline]
    pub fn last_frame_id(&self) -> u64 {
        self.inner.last_frame_id.load(Ordering::Relaxed)
    }

    fn take_client_connected_pulse(&self) -> bool {
        self.inner
            .client_connected_pulse
            .swap(false, Ordering::AcqRel)
    }

    fn register_client(&self) -> Arc<ClientSlot> {
        let id = self.inner.next_client_id.fetch_add(1, Ordering::Relaxed);
        let slot = Arc::new(ClientSlot::new(id));
        if let Ok(mut list) = self.inner.clients.lock() {
            list.push(slot.clone());
            self.inner
                .client_count
                .store(list.len(), Ordering::Release);
        }
        self.inner
            .client_connected_pulse
            .store(true, Ordering::Release);
        slot
    }

    fn remove_client(&self, id: u64) {
        if let Ok(mut list) = self.inner.clients.lock() {
            list.retain(|c| c.id != id && !c.closed.load(Ordering::Acquire));
            self.inner
                .client_count
                .store(list.len(), Ordering::Release);
        }
    }

    fn enqueue_raw(&self, frame: RawCapturedFrame) {
        if let Ok(mut slot) = self.inner.pending_raw.lock() {
            // Keep only the newest captured frame so slow encoding never builds a queue.
            *slot = Some(frame);
            self.inner.pending_cvar.notify_one();
        }
    }

    fn broadcast(&self, frame_id: u64, ws_frame: Arc<Vec<u8>>) {
        let seq = self.inner.broadcast_seq.fetch_add(1, Ordering::Relaxed) + 1;
        self.inner.last_frame_id.store(frame_id, Ordering::Relaxed);
        let snapshot: Vec<Arc<ClientSlot>> = match self.inner.clients.lock() {
            Ok(mut list) => {
                list.retain(|c| !c.closed.load(Ordering::Acquire));
                self.inner
                    .client_count
                    .store(list.len(), Ordering::Release);
                list.clone()
            }
            Err(_) => return,
        };
        for client in snapshot {
            client.publish(seq, ws_frame.clone());
        }
    }
}

/// Schedules at most one non-blocking primary-window GPU capture when streaming
/// is active and at least one loopback WebSocket client is connected.
fn drive_stream_capture(
    mut commands: Commands,
    real_time: Res<Time<Real>>,
    mut config: ResMut<LiveStreamConfig>,
    mut state: ResMut<LiveStreamCaptureState>,
    hub: Res<LiveStreamHub>,
    window: Query<&Window, With<PrimaryWindow>>,
    cam: Query<(&GlobalTransform, &Projection), crate::fly::WorldCamera>,
) {
    let dt = real_time.delta_secs();
    if dt > 1e-4 && dt.is_finite() {
        let inst_fps = (1.0 / dt).clamp(1.0, 500.0);
        state.smoothed_fps = if state.smoothed_fps <= 0.0 {
            inst_fps
        } else {
            state.smoothed_fps * 0.85 + inst_fps * 0.15
        };
    }

    // Auto-enable capture as soon as a WebSocket editor client connects.
    if hub.take_client_connected_pulse() {
        config.enabled = true;
    }

    // Zero overhead when disabled or when no client is connected.
    if !config.enabled || hub.client_count() == 0 {
        return;
    }

    let now = Instant::now();
    if state.in_flight {
        if state
            .in_flight_since
            .is_some_and(|started| now.saturating_duration_since(started) >= IN_FLIGHT_TIMEOUT)
        {
            state.in_flight = false;
            state.in_flight_since = None;
            state.pending_meta = None;
        } else {
            return;
        }
    }

    let Ok(win) = window.single() else {
        return;
    };
    if win.physical_width() == 0 || win.physical_height() == 0 {
        return;
    }

    let min_interval = Duration::from_secs_f32(1.0 / config.clamped_fps());
    if state
        .last_spawn
        .is_some_and(|prev| now.saturating_duration_since(prev) < min_interval)
    {
        return;
    }

    let Some((cam_tf, proj)) = cam.iter().next() else {
        return;
    };
    let cam_pos_v = cam_tf.translation();
    let cam_quat_q = cam_tf.rotation();
    let (fov_deg, near, far) = match proj {
        Projection::Perspective(p) => (p.fov.to_degrees(), p.near, p.far),
        _ => (75.0, 4.0, 400_000.0),
    };

    state.next_frame_id = state.next_frame_id.wrapping_add(1).max(1);
    state.pending_meta = Some(PendingCaptureMeta {
        frame_id: state.next_frame_id,
        fov_deg,
        near,
        far,
        cam_pos: cam_pos_v.to_array(),
        cam_quat: cam_quat_q.to_array(),
        game_pos: [cam_pos_v.x, -cam_pos_v.z, cam_pos_v.y],
        fps: state.smoothed_fps,
        target_width: config.clamped_width(),
        target_height: config.clamped_height(),
        hdr_scale: nvf_play::window_shot::HdrScale::now(),
    });
    state.in_flight = true;
    state.in_flight_since = Some(now);
    state.last_spawn = Some(now);

    commands
        .spawn(Screenshot::primary_window())
        .observe(on_stream_frame_captured);
}

fn on_stream_frame_captured(
    ev: On<ScreenshotCaptured>,
    mut state: ResMut<LiveStreamCaptureState>,
    hub: Res<LiveStreamHub>,
) {
    state.in_flight = false;
    state.in_flight_since = None;
    let Some(meta) = state.pending_meta.take() else {
        return;
    };
    if hub.client_count() == 0 {
        return;
    }
    let size = ev.image.texture_descriptor.size;
    let format = ev.image.texture_descriptor.format;
    if size.width == 0 || size.height == 0 {
        return;
    }
    let Some(data) = ev.image.data.clone() else {
        return;
    };
    hub.enqueue_raw(RawCapturedFrame {
        meta,
        src_width: size.width,
        src_height: size.height,
        format,
        data,
    });
}

fn encoder_loop(hub: LiveStreamHub) {
    loop {
        let raw = {
            let Ok(mut guard) = hub.inner.pending_raw.lock() else {
                return;
            };
            while guard.is_none() {
                guard = match hub.inner.pending_cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            guard.take()
        };
        let Some(raw) = raw else {
            continue;
        };
        if hub.client_count() == 0 {
            continue;
        }
        let Some(rgba_src) =
            convert_to_rgba8(&raw.data, raw.src_width, raw.src_height, raw.format, raw.meta.hdr_scale)
        else {
            continue;
        };
        let (dst_w, dst_h) = resolve_target_dims(
            raw.src_width,
            raw.src_height,
            raw.meta.target_width,
            raw.meta.target_height,
        );
        let pixels = if raw.src_width == dst_w && raw.src_height == dst_h {
            rgba_src
        } else {
            resize_rgba8_parallel(&rgba_src, raw.src_width, raw.src_height, dst_w, dst_h)
        };
        let ws_frame = pack_stream_ws_frame(&raw.meta, dst_w, dst_h, &pixels);
        hub.broadcast(raw.meta.frame_id, Arc::new(ws_frame));
    }
}

fn resolve_target_dims(src_w: u32, src_h: u32, req_w: u32, req_h: u32) -> (u32, u32) {
    let sw = src_w.max(1);
    let sh = src_h.max(1);
    match (req_w, req_h) {
        (0, 0) => (
            sw.clamp(MIN_STREAM_WIDTH, MAX_STREAM_DIM),
            sh.clamp(MIN_STREAM_HEIGHT, MAX_STREAM_DIM),
        ),
        (w, 0) => {
            let w = w.clamp(MIN_STREAM_WIDTH, MAX_STREAM_DIM);
            let h = ((sh as f64 * w as f64) / sw as f64).round() as u32;
            (w, h.clamp(MIN_STREAM_HEIGHT, MAX_STREAM_DIM))
        }
        (0, h) => {
            let h = h.clamp(MIN_STREAM_HEIGHT, MAX_STREAM_DIM);
            let w = ((sw as f64 * h as f64) / sh as f64).round() as u32;
            (w.clamp(MIN_STREAM_WIDTH, MAX_STREAM_DIM), h)
        }
        (w, h) => (
            w.clamp(MIN_STREAM_WIDTH, MAX_STREAM_DIM),
            h.clamp(MIN_STREAM_HEIGHT, MAX_STREAM_DIM),
        ),
    }
}

fn convert_to_rgba8(
    raw: &[u8],
    w: u32,
    h: u32,
    format: TextureFormat,
    hdr: nvf_play::window_shot::HdrScale,
) -> Option<Vec<u8>> {
    let pixel_count = (w as usize).checked_mul(h as usize)?;
    if pixel_count == 0 {
        return None;
    }
    match format {
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => {
            let need = pixel_count.checked_mul(4)?;
            if raw.len() < need {
                return None;
            }
            let src = &raw[..need];
            let mut out = vec![0u8; need];
            out.par_chunks_exact_mut(4)
                .zip(src.par_chunks_exact(4))
                .for_each(|(dst, px)| {
                    dst[0] = px[0];
                    dst[1] = px[1];
                    dst[2] = px[2];
                    dst[3] = 255;
                });
            Some(out)
        }
        TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb => {
            let need = pixel_count.checked_mul(4)?;
            if raw.len() < need {
                return None;
            }
            let src = &raw[..need];
            let mut out = vec![0u8; need];
            out.par_chunks_exact_mut(4)
                .zip(src.par_chunks_exact(4))
                .for_each(|(dst, px)| {
                    dst[0] = px[2];
                    dst[1] = px[1];
                    dst[2] = px[0];
                    dst[3] = 255;
                });
            Some(out)
        }
        TextureFormat::Rgb10a2Unorm | TextureFormat::Rgba16Float => {
            let rgb = nvf_play::window_shot::rgb8(raw, w, h, format, hdr).ok()?;
            let mut out = vec![255u8; pixel_count * 4];
            out.par_chunks_exact_mut(4)
                .zip(rgb.par_chunks_exact(3))
                .for_each(|(dst, px)| {
                    dst[0] = px[0];
                    dst[1] = px[1];
                    dst[2] = px[2];
                    dst[3] = 255;
                });
            Some(out)
        }
        _ => None,
    }
}

/// Parallel `rayon` box/bilinear resizer producing crisp RGBA8 output.
fn resize_rgba8_parallel(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut out = vec![0u8; dw * dh * 4];
    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;
    let use_box = scale_x >= 1.5 || scale_y >= 1.5;

    out.par_chunks_exact_mut(dw * 4)
        .enumerate()
        .for_each(|(dy, row)| {
            if use_box {
                let y0 = ((dy as f32 * scale_y).floor() as usize).min(sh - 1);
                let y1 = (((dy + 1) as f32 * scale_y).ceil() as usize)
                    .clamp(y0 + 1, sh);
                for dx in 0..dw {
                    let x0 = ((dx as f32 * scale_x).floor() as usize).min(sw - 1);
                    let x1 = (((dx + 1) as f32 * scale_x).ceil() as usize)
                        .clamp(x0 + 1, sw);
                    let mut r = 0u32;
                    let mut g = 0u32;
                    let mut b = 0u32;
                    let mut count = 0u32;
                    for sy in y0..y1 {
                        let base = sy * sw * 4;
                        for sx in x0..x1 {
                            let idx = base + sx * 4;
                            r += src[idx] as u32;
                            g += src[idx + 1] as u32;
                            b += src[idx + 2] as u32;
                            count += 1;
                        }
                    }
                    let half = count / 2;
                    let di = dx * 4;
                    row[di] = ((r + half) / count) as u8;
                    row[di + 1] = ((g + half) / count) as u8;
                    row[di + 2] = ((b + half) / count) as u8;
                    row[di + 3] = 255;
                }
            } else {
                let fy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
                let y0 = fy.floor() as usize;
                let y1 = (y0 + 1).min(sh - 1);
                let wy = fy - y0 as f32;
                let iy = 1.0 - wy;
                let row0 = y0 * sw * 4;
                let row1 = y1 * sw * 4;
                for dx in 0..dw {
                    let fx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f32);
                    let x0 = fx.floor() as usize;
                    let x1 = (x0 + 1).min(sw - 1);
                    let wx = fx - x0 as f32;
                    let ix = 1.0 - wx;

                    let i00 = row0 + x0 * 4;
                    let i10 = row0 + x1 * 4;
                    let i01 = row1 + x0 * 4;
                    let i11 = row1 + x1 * 4;

                    let w00 = ix * iy;
                    let w10 = wx * iy;
                    let w01 = ix * wy;
                    let w11 = wx * wy;

                    let di = dx * 4;
                    for c in 0..3 {
                        let v = src[i00 + c] as f32 * w00
                            + src[i10 + c] as f32 * w10
                            + src[i01 + c] as f32 * w01
                            + src[i11 + c] as f32 * w11;
                        row[di + c] = v.round().clamp(0.0, 255.0) as u8;
                    }
                    row[di + 3] = 255;
                }
            }
        });
    out
}

fn pack_stream_ws_frame(meta: &PendingCaptureMeta, width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let header_json = serde_json::json!({
        "frame_id": meta.frame_id,
        "width": width,
        "height": height,
        "format": "rgba8",
        "fov_deg": meta.fov_deg,
        "near": meta.near,
        "far": meta.far,
        "cam_pos": meta.cam_pos,
        "cam_quat": meta.cam_quat,
        "game_pos": meta.game_pos,
        "fps": meta.fps,
    })
    .to_string();
    let header_bytes = header_json.as_bytes();
    let payload_len = 4 + header_bytes.len() + rgba.len();
    let mut frame = Vec::with_capacity(10 + payload_len);
    write_ws_binary_header(&mut frame, payload_len);
    frame.extend_from_slice(&(header_bytes.len() as u32).to_le_bytes());
    frame.extend_from_slice(header_bytes);
    frame.extend_from_slice(rgba);
    frame
}

fn write_ws_binary_header(out: &mut Vec<u8>, payload_len: usize) {
    out.push(0x82); // FIN=1, opcode=2 (binary)
    if payload_len < 126 {
        out.push(payload_len as u8);
    } else if payload_len <= u16::MAX as usize {
        out.push(126);
        out.extend_from_slice(&(payload_len as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(payload_len as u64).to_be_bytes());
    }
}

fn accept_loop(listener: TcpListener, hub: LiveStreamHub) {
    for stream in listener.incoming().flatten() {
        let client_hub = hub.clone();
        let _ = std::thread::Builder::new()
            .name("foliage-live-stream-client".into())
            .spawn(move || handle_ws_client(stream, client_hub));
    }
}

fn handle_ws_client(mut stream: TcpStream, hub: LiveStreamHub) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let Some(ws_key) = read_ws_upgrade_key(&mut stream) else {
        let _ = stream.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };

    let accept = ws_accept_key(&ws_key);
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if stream.write_all(handshake.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }

    let Ok(read_stream) = stream.try_clone() else {
        return;
    };
    let _ = read_stream.set_read_timeout(Some(Duration::from_millis(500)));

    let slot = hub.register_client();
    let writer_stream = Arc::new(Mutex::new(stream));

    // Reader thread handles browser Ping/Pong & Close frames cleanly.
    let reader_slot = slot.clone();
    let reader_writer = writer_stream.clone();
    let _ = std::thread::Builder::new()
        .name("foliage-live-stream-rx".into())
        .spawn(move || client_read_loop(read_stream, reader_writer, reader_slot));

    // Writer loop sends only the latest available binary frame to this client.
    let mut last_seq = 0u64;
    'send_loop: loop {
        let next_frame = {
            let Ok(mut guard) = slot.latest.lock() else {
                break 'send_loop;
            };
            while !slot.closed.load(Ordering::Acquire) && guard.0 <= last_seq {
                guard = match slot.cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => {
                        slot.close();
                        break 'send_loop;
                    }
                };
            }
            if slot.closed.load(Ordering::Acquire) {
                break 'send_loop;
            }
            last_seq = guard.0;
            guard.1.clone()
        };
        let Some(bytes) = next_frame else {
            continue;
        };
        let write_ok = match writer_stream.lock() {
            Ok(mut w) => w.write_all(&bytes).is_ok() && w.flush().is_ok(),
            Err(_) => false,
        };
        if !write_ok {
            break;
        }
    }

    slot.close();
    if let Ok(w) = writer_stream.lock() {
        let _ = w.shutdown(Shutdown::Both);
    }
    hub.remove_client(slot.id);
}

fn read_ws_upgrade_key(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                if buf.len() > 16 * 1024 {
                    return None;
                }
            }
            Err(_) => return None,
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut has_upgrade = false;
    let mut key: Option<String> = None;
    for line in head.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("upgrade") && v.eq_ignore_ascii_case("websocket") {
                has_upgrade = true;
            } else if k.eq_ignore_ascii_case("sec-websocket-key") && !v.is_empty() {
                key = Some(v.to_string());
            }
        }
    }
    if has_upgrade {
        key
    } else {
        None
    }
}

fn client_read_loop(
    mut stream: TcpStream,
    writer: Arc<Mutex<TcpStream>>,
    slot: Arc<ClientSlot>,
) {
    let mut hdr = [0u8; 2];
    while !slot.closed.load(Ordering::Acquire) {
        match read_exact_timeout(&mut stream, &mut hdr, &slot.closed) {
            ReadOutcome::Ok => {}
            ReadOutcome::Closed => break,
        }
        let opcode = hdr[0] & 0x0F;
        let masked = (hdr[1] & 0x80) != 0;
        let len7 = (hdr[1] & 0x7F) as u64;
        let payload_len = match len7 {
            0..=125 => len7,
            126 => {
                let mut ext = [0u8; 2];
                if !matches!(
                    read_exact_timeout(&mut stream, &mut ext, &slot.closed),
                    ReadOutcome::Ok
                ) {
                    break;
                }
                u16::from_be_bytes(ext) as u64
            }
            127 => {
                let mut ext = [0u8; 8];
                if !matches!(
                    read_exact_timeout(&mut stream, &mut ext, &slot.closed),
                    ReadOutcome::Ok
                ) {
                    break;
                }
                u64::from_be_bytes(ext)
            }
            _ => break,
        };
        if payload_len > 1024 * 1024 {
            break;
        }
        let mut mask = [0u8; 4];
        if masked
            && !matches!(
                read_exact_timeout(&mut stream, &mut mask, &slot.closed),
                ReadOutcome::Ok
            )
        {
            break;
        }
        let mut payload = vec![0u8; payload_len as usize];
        if !payload.is_empty()
            && !matches!(
                read_exact_timeout(&mut stream, &mut payload, &slot.closed),
                ReadOutcome::Ok
            )
        {
            break;
        }
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
        }

        match opcode {
            0x8 => {
                // Close frame
                if let Ok(mut w) = writer.lock() {
                    let _ = w.write_all(&[0x88, 0x00]);
                    let _ = w.flush();
                }
                break;
            }
            0x9 => {
                // Ping -> Pong (RFC 6455 control frames are <= 125 bytes)
                let pong_len = payload.len().min(125);
                let mut pong = Vec::with_capacity(2 + pong_len);
                pong.push(0x8A);
                pong.push(pong_len as u8);
                pong.extend_from_slice(&payload[..pong_len]);
                let pong_ok = match writer.lock() {
                    Ok(mut w) => w.write_all(&pong).is_ok() && w.flush().is_ok(),
                    Err(_) => false,
                };
                if !pong_ok {
                    break;
                }
            }
            _ => {}
        }
    }
    slot.close();
}

enum ReadOutcome {
    Ok,
    Closed,
}

fn read_exact_timeout(stream: &mut TcpStream, mut buf: &mut [u8], closed: &AtomicBool) -> ReadOutcome {
    while !buf.is_empty() {
        if closed.load(Ordering::Acquire) {
            return ReadOutcome::Closed;
        }
        match stream.read(buf) {
            Ok(0) => return ReadOutcome::Closed,
            Ok(n) => buf = &mut buf[n..],
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                continue;
            }
            Err(_) => return ReadOutcome::Closed,
        }
    }
    ReadOutcome::Ok
}

/// Computes `Sec-WebSocket-Accept` per RFC 6455 §1.3 using inline SHA-1 + Base64.
fn ws_accept_key(client_key: &str) -> String {
    let mut input = Vec::with_capacity(client_key.len() + WS_GUID.len());
    input.extend_from_slice(client_key.trim().as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    base64_encode(&sha1(&input))
}

/// Pure-stdlib FIPS 180-4 SHA-1 used exclusively for the RFC 6455 handshake.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in msg.as_chunks::<64>().0 {
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut digest = [0u8; 20];
    for (i, &word) in h.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6455_websocket_accept_vector_matches() {
        assert_eq!(
            ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn binary_frame_uses_64bit_extended_length_for_video_frames() {
        let meta = PendingCaptureMeta {
            frame_id: 42,
            fov_deg: 75.0,
            near: 4.0,
            far: 400_000.0,
            cam_pos: [1.0, 2.0, 3.0],
            cam_quat: [0.0, 0.0, 0.0, 1.0],
            game_pos: [1.0, -3.0, 2.0],
            fps: 60.0,
            target_width: 320,
            target_height: 180,
            hdr_scale: nvf_play::window_shot::HdrScale::default(),
        };
        let rgba = vec![128u8; 320 * 180 * 4];
        let frame = pack_stream_ws_frame(&meta, 320, 180, &rgba);
        assert_eq!(frame[0], 0x82);
        assert_eq!(frame[1], 127);
        let payload_len = u64::from_be_bytes(frame[2..10].try_into().unwrap()) as usize;
        assert_eq!(frame.len(), 10 + payload_len);
        let header_len = u32::from_le_bytes(frame[10..14].try_into().unwrap()) as usize;
        let header_json: serde_json::Value =
            serde_json::from_slice(&frame[14..14 + header_len]).unwrap();
        assert_eq!(header_json["frame_id"], 42);
        assert_eq!(header_json["width"], 320);
        assert_eq!(header_json["height"], 180);
        assert_eq!(header_json["format"], "rgba8");
        assert_eq!(frame[14 + header_len..].len(), 320 * 180 * 4);
    }

    #[test]
    fn bgra_conversion_and_box_downscale_preserve_channels() {
        let mut bgra = Vec::with_capacity(4 * 4 * 4);
        for _ in 0..16 {
            bgra.extend_from_slice(&[10, 20, 200, 0]);
        }
        let rgba = convert_to_rgba8(
            &bgra,
            4,
            4,
            TextureFormat::Bgra8UnormSrgb,
            nvf_play::window_shot::HdrScale::default(),
        )
        .unwrap();
        assert_eq!(&rgba[0..4], &[200, 20, 10, 255]);
        let scaled = resize_rgba8_parallel(&rgba, 4, 4, 2, 2);
        assert_eq!(scaled.len(), 16);
        assert_eq!(&scaled[0..4], &[200, 20, 10, 255]);
    }
}
