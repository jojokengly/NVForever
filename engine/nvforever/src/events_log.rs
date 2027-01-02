//! Structured events (docs/design/player-reports.md §4.1): beside the run log,
//! `<home>\logs\events-<UTC time>-<pid>.jsonl` gets every log event at `info` and above as
//! one JSON line, so a tool (or the reports' server) can group and filter what the run log
//! says in prose:
//!
//! ```json
//! {"t":81234,"frame":4711,"level":"WARN","target":"nvf_play::doors","msg":"…","fields":{"form":"0001A2B3"},
//!  "where":"WastelandNV cell -3,-1 Goodsprings, position …","hour":13.2,"state":"playing"}
//! ```
//!
//! - `t`: milliseconds since the start; `frame`: frames since the start ([`note_context`]).
//! - `fields`: the event's own fields besides `message` (engine code that logs with fields,
//!   `warn!(form = %id, "…")`, gets them here as they are); absent when there are none.
//! - `where`, `hour`, `state`: where the camera is (crash.rs `place_text`), the game hour
//!   and the game state (menu, loading, playing, dialogue, vats, pipboy, paused, viewer);
//!   absent until known.
//! - A line that comes again at once (same level, target, message and fields) is counted,
//!   not written again: the next different line is preceded by `{"repeated":N}`.
//!
//! Local, opted in or not, as the run log (§4: useful in `<home>\logs` to anyone); not sent.
//! Text is redacted as the run log is (crash.rs `redact`). Bounded: [`MAX_BYTES`] a run, then
//! one line saying the rest was left out. The last [`crate::crash::KEEP_LOGS`] are kept.

use bevy::log::tracing_subscriber::{layer::Context, Layer};
use bevy::log::{tracing, BoxedLayer};
use bevy::prelude::*;
use serde_json::{Map, Value};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The most one run's events file grows to [our choice: a run log rarely passes a few MiB].
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Wake the background writer mid-frame if queued bytes pass this threshold [design, #8592].
const CHUNK_BYTES: usize = 64 * 1024;

/// Maximum time [`Sink::finish`] waits for the background writer to drain on exit/panic so
/// abnormal shutdown can never hang indefinitely on a wedged filesystem [design, #8592].
const FINISH_TIMEOUT: Duration = Duration::from_secs(5);

type BoxedWriter = BufWriter<Box<dyn Write + Send>>;

struct EventsState {
    /// Formatted JSONL bytes waiting to be written by the background writer thread.
    pending: Vec<u8>,
    bytes: u64,
    /// The last line written (without `t`, `frame` and context) and how often it came again.
    last: String,
    repeats: u64,
    /// Events written, a repeat counting once.
    events: u64,
    full: bool,
    /// The most this file grows to ([`MAX_BYTES`]; smaller in tests).
    cap: u64,
    /// Flush generation bumped when a frame end, urgent warning/error, chunk threshold,
    /// full-file notice, or `finish()` asks the writer to flush everything queued so far.
    flush_requested: u64,
    /// Highest `flush_requested` generation whose bytes have been written and flushed to the OS.
    flush_completed: u64,
    /// Set on `Sink::drop` (tests) so the writer thread drains and exits cleanly.
    closing: bool,
    /// Set by the writer thread when it exits.
    writer_exited: bool,
    /// Fallback direct writer used only if spawning the background writer thread fails.
    direct: Option<BoxedWriter>,
}

impl EventsState {
    fn new(cap: u64, direct: Option<BoxedWriter>) -> Self {
        Self {
            pending: Vec::new(),
            bytes: 0,
            last: String::new(),
            repeats: 0,
            events: 0,
            full: false,
            cap,
            flush_requested: 0,
            flush_completed: 0,
            closing: false,
            writer_exited: direct.is_some(),
            direct,
        }
    }
    fn flush_direct(&mut self) -> bool {
        let Some(out) = self.direct.as_mut() else {
            return false;
        };
        if !self.pending.is_empty() {
            let _ = out.write_all(&self.pending);
            self.pending.clear();
        }
        if !out.buffer().is_empty() {
            let _ = out.flush();
        }
        true
    }
}

struct Shared {
    state: Mutex<EventsState>,
    wake: Condvar,
    done: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while a lock was held must not stop the log.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// RAII guard for the thread-local [`WRITING`] re-entrancy flag.
struct WritingGuard;

impl WritingGuard {
    fn enter() -> Option<Self> {
        if WRITING.with(std::cell::Cell::get) {
            return None;
        }
        WRITING.with(|w| w.set(true));
        Some(Self)
    }
}

impl Drop for WritingGuard {
    fn drop(&mut self) {
        WRITING.with(|w| w.set(false));
    }
}

/// The events sink: formats and queues JSONL lines in memory under a short-lived RAM mutex,
/// and hands all disk writes and flushes to a dedicated background thread (`nvf-events-log`),
/// matching `log_queue.rs` [design, #8592].
///
/// Previously [`note_context`] tried the file mutex at frame end and called `BufWriter::flush`
/// synchronously on the main thread whenever uncontended (almost every frame); on Windows any
/// NTFS/Defender/OneDrive stall on `WriteFile` froze the main thread for 100 ms–2+ s
/// [observed: #8592]. Now neither logging nor [`Sink::frame_flush`] ever performs file I/O on
/// the calling thread (unless spawning the writer thread failed), while [`Sink::finish`] drains
/// the writer synchronously at exit and panic.
struct Sink {
    /// Fast-path flag so quiet frames skip the mutex completely in [`Sink::frame_flush`].
    dirty: AtomicBool,
    shared: OnceLock<Arc<Shared>>,
    writer: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// What a frame's end did with the sink ([`Sink::frame_flush`]).
#[derive(Debug, PartialEq, Eq)]
enum FrameFlush {
    /// Nothing was waiting.
    Clean,
    /// This thread is already inside the sink (a log line from within a write).
    Skipped,
    /// Flushed synchronously (fallback only when no writer thread could be spawned).
    Flushed,
    /// Handed off to the background writer thread without blocking on disk I/O.
    Handed,
}

impl Drop for Sink {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.get() {
            let mut st = lock(&shared.state);
            st.closing = true;
            shared.wake.notify_one();
        }
        if let Some(handle) = lock(&self.writer).take() {
            let _ = handle.join();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppendOutcome {
    Nothing,
    Queued,
    FlushNow,
}

impl Sink {
    const fn new() -> Self {
        Self { dirty: AtomicBool::new(false), shared: OnceLock::new(), writer: Mutex::new(None) }
    }

    fn open<W: Write + Send + 'static>(&self, out: W, cap: u64) {
        let shared = Arc::new(Shared {
            state: Mutex::new(EventsState::new(cap, None)),
            wake: Condvar::new(),
            done: Condvar::new(),
        });
        let slot: Arc<Mutex<Option<BoxedWriter>>> =
            Arc::new(Mutex::new(Some(BufWriter::new(Box::new(out)))));
        let writer_shared = Arc::clone(&shared);
        let writer_slot = Arc::clone(&slot);
        let spawn = std::thread::Builder::new().name("nvf-events-log".into()).spawn(move || {
            if let Some(buf) = lock(&writer_slot).take() {
                writer_loop(writer_shared, buf);
            }
        });
        match spawn {
            Ok(handle) => match self.shared.set(shared) {
                Ok(()) => *lock(&self.writer) = Some(handle),
                Err(shared) => {
                    let mut st = lock(&shared.state);
                    st.closing = true;
                    shared.wake.notify_one();
                    drop(st);
                    let _ = handle.join();
                }
            },
            Err(_) => {
                // Fallback if OS thread creation fails: write directly under `state`.
                let mut st = lock(&shared.state);
                st.direct = lock(&slot).take();
                st.writer_exited = true;
                drop(st);
                let _ = self.shared.set(shared);
            }
        }
    }

    /// Formats/folds and queues an event under the in-memory staging mutex, unless this
    /// thread is already inside the sink. Never performs disk I/O in normal threaded operation.
    fn append_event(&self, key: String, t_ms: u64, frame: u64, urgent: bool, make_line: impl FnOnce() -> String) {
        let Some(_guard) = WritingGuard::enter() else { return };
        let Some(shared) = self.shared.get() else { return };
        let wake = {
            let mut st = lock(&shared.state);
            match append(&mut st, key, t_ms, frame, urgent, make_line) {
                AppendOutcome::Nothing => false,
                AppendOutcome::Queued => {
                    self.dirty.store(true, Ordering::Release);
                    false
                }
                AppendOutcome::FlushNow => {
                    self.dirty.store(false, Ordering::Release);
                    if st.flush_direct() {
                        false
                    } else {
                        st.flush_requested += 1;
                        true
                    }
                }
            }
        };
        if wake {
            shared.wake.notify_one();
        }
    }

    /// A frame's end: hands any queued lines to the background writer thread without waiting
    /// on disk I/O. Quiet frames return [`FrameFlush::Clean`] without taking the mutex.
    fn frame_flush(&self) -> FrameFlush {
        let Some(_guard) = WritingGuard::enter() else {
            return FrameFlush::Skipped;
        };
        if !self.dirty.load(Ordering::Acquire) {
            return FrameFlush::Clean;
        }
        let Some(shared) = self.shared.get() else {
            return FrameFlush::Clean;
        };
        let result = {
            let mut st = lock(&shared.state);
            if !self.dirty.swap(false, Ordering::AcqRel) || st.pending.is_empty() {
                return FrameFlush::Clean;
            }
            if st.flush_direct() {
                FrameFlush::Flushed
            } else {
                st.flush_requested += 1;
                FrameFlush::Handed
            }
        };
        if result == FrameFlush::Handed {
            shared.wake.notify_one();
        }
        result
    }

    /// At a panic and at exit: queues any pending `{"repeated":N}` line, wakes the writer
    /// thread, and waits (bounded by [`FINISH_TIMEOUT`]) for everything queued so far to be
    /// flushed to the OS. Returns the events written so far when the sink is open.
    fn finish(&self) -> Option<u64> {
        let _guard = WritingGuard::enter()?;
        let shared = self.shared.get()?;
        let mut st = lock(&shared.state);
        if st.repeats > 0 {
            let note = format!("{{\"repeated\":{}}}\n", st.repeats);
            st.pending.extend_from_slice(note.as_bytes());
            st.repeats = 0;
            st.last.clear();
        }
        self.dirty.store(false, Ordering::Release);
        let events = st.events;
        if st.flush_direct() {
            return Some(events);
        }
        if !st.pending.is_empty() {
            st.flush_requested += 1;
        }
        let target = st.flush_requested;
        if target > st.flush_completed && !st.writer_exited {
            shared.wake.notify_one();
            let deadline = Instant::now() + FINISH_TIMEOUT;
            while st.flush_completed < target && !st.writer_exited {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else { break };
                let (guard, wait) = shared.done.wait_timeout(st, rem).unwrap_or_else(|e| e.into_inner());
                st = guard;
                if wait.timed_out() {
                    break;
                }
            }
        }
        Some(events)
    }

    #[cfg(test)]
    fn wait_flushed(&self) {
        let Some(shared) = self.shared.get() else { return };
        let mut st = lock(&shared.state);
        let target = st.flush_requested;
        let deadline = Instant::now() + FINISH_TIMEOUT;
        while st.flush_completed < target && !st.writer_exited {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else { break };
            let (guard, wait) = shared.done.wait_timeout(st, rem).unwrap_or_else(|e| e.into_inner());
            st = guard;
            if wait.timed_out() {
                break;
            }
        }
    }
}

fn writer_loop(shared: Arc<Shared>, mut out: BoxedWriter) {
    let mut batch = Vec::with_capacity(8192);
    let mut completed = 0u64;
    loop {
        let (target_gen, closing) = {
            let mut st = lock(&shared.state);
            while st.flush_requested == completed && !st.closing {
                st = shared.wake.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            std::mem::swap(&mut batch, &mut st.pending);
            (st.flush_requested, st.closing)
        };

        if !batch.is_empty() {
            let _ = out.write_all(&batch);
            batch.clear();
        }
        if (target_gen != completed || closing) && !out.buffer().is_empty() {
            let _ = out.flush();
        }

        let mut st = lock(&shared.state);
        completed = target_gen;
        st.flush_completed = completed;
        shared.done.notify_all();
        if closing && st.pending.is_empty() && st.flush_requested == completed {
            st.writer_exited = true;
            shared.done.notify_all();
            break;
        }
    }
}

static SINK: Sink = Sink::new();
static PATH: OnceLock<PathBuf> = OnceLock::new();
static FRAME: AtomicU64 = AtomicU64::new(0);
/// The game hour (×100, `u64::MAX` unknown) and state of the last frame.
static HOUR: AtomicU64 = AtomicU64::new(u64::MAX);
/// The game states events name; [`STATE`] is an index into it (no lock for the threads that
/// log to read it).
const STATES: [&str; 9] = ["", "loading", "vats", "pipboy", "paused", "menu", "dialogue", "playing", "viewer"];
static STATE: AtomicU8 = AtomicU8::new(0);

thread_local! {
    /// This thread is writing to the file now: an event it logs meanwhile (a panic inside a
    /// write, the panic hook's own lines) is left out rather than wait on itself.
    static WRITING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// Opens this run's events file in the logs folder `dir` (crash.rs `install`).
pub fn install(dir: &Path, stamp: &str) {
    start();
    let path = dir.join(format!("events-{stamp}-{}.jsonl", std::process::id()));
    if let Err(e) = fnv_install::guard_write(&path, None) {
        eprintln!("events log: not written ({e})");
        return;
    }
    match std::fs::File::create(&path) {
        Ok(f) => {
            SINK.open(f, MAX_BYTES);
            let _ = PATH.set(path);
        }
        Err(e) => eprintln!("events log: {}: {e}", crate::crash::redact(&path.display().to_string())),
    }
}

/// This run's events file, if one is written.
pub fn path() -> Option<&'static Path> {
    PATH.get().map(PathBuf::as_path)
}

/// The game state and hour of the last frame, as events say them (reports' anomaly events
/// use the same).
pub fn context() -> (Option<f32>, &'static str) {
    let h = HOUR.load(Ordering::Relaxed);
    let hour = (h != u64::MAX).then_some(h as f32 / 100.0);
    (hour, STATES.get(usize::from(STATE.load(Ordering::Relaxed))).copied().unwrap_or(""))
}

/// The Pip-Boy, VATS and the pause menu, for the game state.
type Menus<'w> = (Option<Res<'w, nvf_play::pipboy::PipBoy>>, Option<Res<'w, nvf_play::vats_mode::VatsMode>>, Option<Res<'w, nvf_play::pause::Paused>>);

/// Each frame: the frame count, the game hour and state for the events of the next frame;
/// any queued lines are handed to the background writer thread so the main thread never
/// waits on disk I/O and quiet frames skip the lock ([`Sink`]).
pub fn note_context(loading: Option<Res<nvf_play::loading::Loading>>, state: Option<Res<State<nvf_play::PlayState>>>, menus: Menus, sim: Option<Res<nvf_play::sim::SimState>>) {
    FRAME.fetch_add(1, Ordering::Relaxed);
    let (pip, vats, paused) = menus;
    let hour = {
        let _span = info_span!("events_log::game_hour").entered();
        sim.as_ref().map(|s| nvf_play::music::game_hour(s))
    };
    HOUR.store(hour.map_or(u64::MAX, |h| (h * 100.0).round() as u64), Ordering::Relaxed);
    let now = if loading.as_ref().is_some_and(|l| l.active()) {
        "loading"
    } else if vats.as_ref().is_some_and(|v| v.active()) {
        "vats"
    } else if pip.as_ref().is_some_and(|p| p.open()) {
        "pipboy"
    } else if paused.as_ref().is_some_and(|p| p.0) {
        "paused"
    } else {
        match state.as_ref().map(|s| *s.get()) {
            Some(nvf_play::PlayState::Menu) => "menu",
            Some(nvf_play::PlayState::Dialogue) => "dialogue",
            Some(nvf_play::PlayState::Loading) => "loading",
            Some(nvf_play::PlayState::Playing) => "playing",
            None => "viewer",
        }
    };
    let code = STATES.iter().position(|s| *s == now);
    debug_assert!(code.is_some(), "game state {now:?} missing from STATES");
    STATE.store(code.unwrap_or(0) as u8, Ordering::Relaxed);
    SINK.frame_flush();
}

/// The message and the other fields of an event.
#[derive(Default)]
struct Fields {
    msg: String,
    rest: Map<String, Value>,
}

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let text = format!("{value:?}");
        if field.name() == "message" {
            self.msg = text;
        } else {
            self.rest.insert(field.name().to_string(), Value::from(text));
        }
    }
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.msg = value.to_string();
        } else {
            self.rest.insert(field.name().to_string(), Value::from(value));
        }
    }
    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.rest.insert(field.name().to_string(), Value::from(value));
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.rest.insert(field.name().to_string(), Value::from(value));
    }
    fn record_f64(&mut self, field: &tracing::field::Field, value: f64) {
        self.rest.insert(field.name().to_string(), Value::from(value));
    }
    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.rest.insert(field.name().to_string(), Value::from(value));
    }
}

/// The part of a line that says what happened (compared to fold repeats).
fn body(level: &str, target: &str, f: &Fields) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("level".into(), Value::from(level));
    m.insert("target".into(), Value::from(target));
    m.insert("msg".into(), Value::from(crate::crash::redact(&f.msg).into_owned()));
    if !f.rest.is_empty() {
        let rest = f.rest.iter().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.clone(), |s| Value::from(crate::crash::redact(s).into_owned())))).collect();
        m.insert("fields".into(), Value::Object(rest));
    }
    m
}

/// The line to write for an event: `t`, `frame`, then `body`, then the context.
fn line(t_ms: u64, frame: u64, body: Map<String, Value>, place: &str, hour: Option<f32>, state: &str) -> String {
    let mut m = Map::new();
    m.insert("t".into(), Value::from(t_ms));
    m.insert("frame".into(), Value::from(frame));
    m.extend(body);
    if !place.is_empty() {
        m.insert("where".into(), Value::from(place));
    }
    if let Some(h) = hour {
        m.insert("hour".into(), Value::from((f64::from(h) * 10.0).round() / 10.0));
    }
    if !state.is_empty() {
        m.insert("state".into(), Value::from(state));
    }
    Value::Object(m).to_string()
}

/// What to write for an event whose `body` text is `key`: nothing (a repeat, counted), or the
/// line after a `{"repeated":N}` line for the one before it.
fn fold(f: &mut EventsState, key: String, line: impl FnOnce() -> String) -> Option<String> {
    if key == f.last {
        f.repeats += 1;
        return None;
    }
    let note = (f.repeats > 0).then(|| format!("{{\"repeated\":{}}}\n", f.repeats));
    f.last = key;
    f.repeats = 0;
    Some(note.unwrap_or_default() + &line() + "\n")
}

struct EventsLayer;

impl<S: tracing::Subscriber> Layer<S> for EventsLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if WRITING.with(std::cell::Cell::get) {
            return;
        }
        let meta = event.metadata();
        // info and up (§4.1); `[Log]`'s debug and trace stay in the run log.
        if *meta.level() > tracing::Level::INFO {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        let body = body(meta.level().as_str(), meta.target(), &fields);
        let key = Value::Object(body.clone()).to_string();
        let t_ms = start().elapsed().as_millis() as u64;
        let frame = FRAME.load(Ordering::Relaxed);
        let (hour, state) = context();
        let place = crate::crash::place_text();
        let urgent = *meta.level() <= tracing::Level::WARN;
        SINK.append_event(key, t_ms, frame, urgent, || line(t_ms, frame, body, &place, hour, state));
    }
}

/// Queues an event whose `body` text is `key` into `f`: folded ([`fold`]), within the cap.
/// Returns [`AppendOutcome::FlushNow`] when the caller should wake the writer thread at once
/// (urgent warning/error, full-file notice, or queued bytes passing [`CHUNK_BYTES`]).
fn append(f: &mut EventsState, key: String, t_ms: u64, frame: u64, urgent: bool, line: impl FnOnce() -> String) -> AppendOutcome {
    if f.full {
        return AppendOutcome::Nothing;
    }
    let Some(text) = fold(f, key, line) else { return AppendOutcome::Nothing };
    if f.bytes + text.len() as u64 > f.cap {
        f.full = true;
        let note = format!("{{\"t\":{t_ms},\"frame\":{frame},\"level\":\"WARN\",\"target\":\"nvforever::events_log\",\"msg\":\"events file full ({} MiB): the rest of this run is in the run log only\"}}\n", f.cap >> 20);
        f.pending.extend_from_slice(note.as_bytes());
        return AppendOutcome::FlushNow;
    }
    f.bytes += text.len() as u64;
    f.events += 1;
    f.pending.extend_from_slice(text.as_bytes());
    if urgent || f.pending.len() >= CHUNK_BYTES {
        AppendOutcome::FlushNow
    } else {
        AppendOutcome::Queued
    }
}

/// The layer, for the log plugin (crash.rs `file_layer`), when the file is open.
pub fn layer() -> Option<BoxedLayer> {
    PATH.get().is_some().then(|| Box::new(EventsLayer) as BoxedLayer)
}

/// Flushed at a panic and at exit (crash.rs). Returns the events written so far, when the
/// file could be reached.
pub fn flush() -> Option<u64> {
    SINK.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn state() -> EventsState {
        EventsState::new(MAX_BYTES, None)
    }

    /// A sink of its own (not the global one, so tests run side by side) on a file named
    /// after `name`.
    fn sink(name: &str, cap: u64) -> (Sink, PathBuf) {
        let p = std::env::temp_dir().join(format!("nvf-events-test-{name}-{}.jsonl", std::process::id()));
        let s = Sink::new();
        s.open(std::fs::File::create(&p).unwrap(), cap);
        (s, p)
    }

    /// What is on disk (what reached the OS), not what waits in the buffer.
    fn on_disk(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    fn info(s: &Sink, key: &str, text: &str) {
        s.append_event(key.into(), 0, 0, false, || text.into());
    }

    #[test]
    fn a_frame_flushes_only_what_was_written() {
        let (s, p) = sink("dirty", MAX_BYTES);
        assert_eq!(s.frame_flush(), FrameFlush::Clean);
        info(&s, "a", "A");
        assert_eq!(on_disk(&p), "", "an info line waits in the staging buffer until frame end");
        assert!(s.dirty.load(Ordering::Acquire));
        assert_eq!(s.frame_flush(), FrameFlush::Handed);
        s.wait_flushed();
        assert_eq!(on_disk(&p), "A\n");
        assert!(!s.dirty.load(Ordering::Acquire));
        assert_eq!(s.frame_flush(), FrameFlush::Clean);
        // A repeat writes nothing, so leaves nothing to flush.
        info(&s, "a", "A");
        assert_eq!(s.frame_flush(), FrameFlush::Clean);
        // A warning wakes the background writer immediately.
        s.append_event("w".into(), 0, 0, true, || "W".into());
        s.wait_flushed();
        assert_eq!(on_disk(&p), "A\n{\"repeated\":1}\nW\n");
        assert_eq!(s.frame_flush(), FrameFlush::Clean);
        // Inside a write (re-entrant logging), the frame leaves the sink alone.
        let _g = WritingGuard::enter().unwrap();
        assert_eq!(s.frame_flush(), FrameFlush::Skipped);
        drop(_g);
        drop(s);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn a_stalled_disk_flush_never_blocks_the_main_thread() {
        struct StallingWriter {
            buf: Arc<Mutex<Vec<u8>>>,
            entered: Mutex<Option<mpsc::Sender<()>>>,
            release: Mutex<Option<mpsc::Receiver<()>>>,
        }
        impl Write for StallingWriter {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.buf.lock().unwrap().extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                if let Some(tx) = self.entered.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = self.release.lock().unwrap().take() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(())
            }
        }

        let buf = Arc::new(Mutex::new(Vec::new()));
        let (enter_tx, enter_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let s = Sink::new();
        s.open(
            StallingWriter {
                buf: Arc::clone(&buf),
                entered: Mutex::new(Some(enter_tx)),
                release: Mutex::new(Some(release_rx)),
            },
            MAX_BYTES,
        );

        // Uncontended frame flush triggers a stalled OS flush on the background thread,
        // without blocking the caller even for a millisecond.
        info(&s, "a", "A");
        let t0 = Instant::now();
        assert_eq!(s.frame_flush(), FrameFlush::Handed);
        assert!(t0.elapsed() < Duration::from_millis(100), "frame_flush waited {:?}", t0.elapsed());
        enter_rx.recv_timeout(Duration::from_secs(2)).expect("writer entered flush");

        // While the writer is stalled inside flush(), further info, urgent warnings, and
        // subsequent frame_flush() calls all return immediately without waiting on disk.
        let t1 = Instant::now();
        info(&s, "b", "B");
        s.append_event("w".into(), 0, 0, true, || "W".into());
        info(&s, "c", "C");
        assert_eq!(s.frame_flush(), FrameFlush::Handed);
        assert!(t1.elapsed() < Duration::from_millis(100), "writes/flush waited {:?}", t1.elapsed());

        // Release the stalled disk flush and verify every line arrives intact and in order.
        release_tx.send(()).unwrap();
        assert_eq!(s.finish(), Some(4));
        let written = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        assert_eq!(written, "A\nB\nW\nC\n");
    }

    #[test]
    fn finishing_writes_the_pending_repeat() {
        let (s, p) = sink("finish", MAX_BYTES);
        for _ in 0..3 {
            info(&s, "a", "A");
        }
        assert_eq!(s.finish(), Some(1));
        assert_eq!(on_disk(&p), "A\n{\"repeated\":2}\n");
        assert!(!s.dirty.load(Ordering::Acquire));
        drop(s);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn a_full_file_says_so_once_and_takes_no_more() {
        let (s, p) = sink("full", 6);
        info(&s, "a", "AAAA");
        info(&s, "a", "AAAA");
        // `{"repeated":1}` and `B` pass the cap of 6 bytes.
        info(&s, "b", "B");
        info(&s, "c", "C");
        assert_eq!(s.finish(), Some(1));
        let text = on_disk(&p);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert_eq!(lines[0], "AAAA");
        let v: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(v["level"], "WARN");
        assert!(v["msg"].as_str().unwrap().starts_with("events file full"));
        drop(s);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn a_line_has_its_fields_and_context() {
        let mut f = Fields { msg: "door locked".into(), ..Default::default() };
        f.rest.insert("form".into(), Value::from("0001A2B3"));
        let l = line(1500, 90, body("WARN", "nvf_play::doors", &f), "WastelandNV cell 0,0", Some(13.25), "playing");
        let v: Value = serde_json::from_str(&l).unwrap();
        assert_eq!(v["t"], 1500);
        assert_eq!(v["frame"], 90);
        assert_eq!(v["level"], "WARN");
        assert_eq!(v["target"], "nvf_play::doors");
        assert_eq!(v["msg"], "door locked");
        assert_eq!(v["fields"]["form"], "0001A2B3");
        assert_eq!(v["where"], "WastelandNV cell 0,0");
        assert_eq!(v["hour"], 13.3);
        assert_eq!(v["state"], "playing");
        // Before the camera has a place: no context keys, no empty fields.
        let v: Value = serde_json::from_str(&line(0, 0, body("INFO", "x", &Fields { msg: "m".into(), ..Default::default() }), "", None, "")).unwrap();
        assert!(v.get("where").is_none() && v.get("hour").is_none() && v.get("state").is_none() && v.get("fields").is_none());
    }

    #[test]
    fn repeats_are_folded() {
        let mut f = state();
        assert_eq!(fold(&mut f, "a".into(), || "A".into()).as_deref(), Some("A\n"));
        assert_eq!(fold(&mut f, "a".into(), || "A".into()), None);
        assert_eq!(fold(&mut f, "a".into(), || "A".into()), None);
        assert_eq!(fold(&mut f, "b".into(), || "B".into()).as_deref(), Some("{\"repeated\":2}\nB\n"));
        assert_eq!(fold(&mut f, "a".into(), || "A".into()).as_deref(), Some("A\n"));
    }
}
