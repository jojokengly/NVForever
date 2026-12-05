use crate::diagnostic::internal::DiagnosticsRecorder;
use crate::render_phase::TrackedRenderPass;
use crate::render_resource::{CommandEncoder, RenderPassDescriptor};
use crate::renderer::{wgpu_wrapper, RenderDevice};
use alloc::borrow::Cow;
use bevy_derive::{Deref, DerefMut};
use bevy_ecs::change_detection::Tick;
use bevy_ecs::component::ComponentId;
use bevy_ecs::prelude::*;
use bevy_ecs::query::{QueryData, QueryFilter, QueryState};
use bevy_ecs::system::{
    Deferred, SystemAccess, SystemBuffer, SystemMeta, SystemName, SystemParam,
    SystemParamValidationError,
};
use bevy_ecs::world::unsafe_world_cell::UnsafeWorldCell;
use bevy_ecs::world::DeferredWorld;
#[cfg(feature = "trace")]
use bevy_log::info_span;
#[cfg(not(target_arch = "wasm32"))]
use bevy_tasks::ComputeTaskPool;
use core::marker::PhantomData;
use std::sync::{Mutex, MutexGuard};
use wgpu::CommandBuffer;

struct SharedEncoder {
    encoder: CommandEncoder,
    #[cfg(not(target_arch = "wasm32"))]
    heavy: bool,
    #[cfg(feature = "trace")]
    name: Cow<'static, str>,
}

#[derive(Default)]
struct PendingCommandBuffersInner {
    commands: Vec<PendingCommandBuffer>,
    shared_encoder: Option<SharedEncoder>,
    /// True while a [`RenderContext`] currently holds the shared encoder slot.
    in_flight_shared: bool,
    /// Command buffers recorded concurrently while another system held the shared encoder;
    /// drained immediately after that shared encoder flushes so topological order is preserved.
    deferred_concurrent: Vec<PendingCommandBuffer>,
}

impl PendingCommandBuffersInner {
    fn flush_shared_encoder(&mut self) {
        if let Some(shared) = self.shared_encoder.take() {
            let cmd = finish_or_early(
                shared.encoder,
                #[cfg(not(target_arch = "wasm32"))]
                shared.heavy,
                #[cfg(feature = "trace")]
                shared.name,
            );
            self.commands.push(cmd);
        }
        if !self.deferred_concurrent.is_empty() {
            self.commands.append(&mut self.deferred_concurrent);
        }
    }
}

enum PendingCommandBuffer {
    Buffer(CommandBuffer),
    Encoder {
        encoder: CommandEncoder,
        #[cfg(feature = "trace")]
        name: Cow<'static, str>,
    },
    // NVForever early finish (#1427): an encoder whose system is done, already handed to
    // the compute threads to finish while the render thread records the systems after it.
    #[cfg(not(target_arch = "wasm32"))]
    Early(alloc::sync::Arc<early::EarlyFinish>),
}

/// Returns true for multi-draw geometry/shadow/fullscreen render systems whose command encoders
/// contain enough recorded work to justify off-thread [`early::EarlyFinish`] submission
/// instead of finishing inline [design].
#[cfg(not(target_arch = "wasm32"))]
fn is_heavy_render_system(name: &str) -> bool {
    name.contains("shadow_pass")
        || name.contains("prepass")
        || name.contains("main_opaque_pass")
        || name.contains("main_transparent_pass")
        || name.contains("main_transmissive_pass")
        || name.contains("deferred_opaque_pass")
        || name.contains("ao_lighting_pass")
        || name.contains("medium_trace_pass")
}

fn short_system_name(name: &str) -> &str {
    let short = name.split('<').next().unwrap_or(name);
    short.rsplit("::").next().unwrap_or(short)
}

/// Coarse phase boundaries where the shared command encoder is split and dispatched to
/// [`early::EarlyFinish`] so command-buffer finishing overlaps with subsequent phases
/// instead of stalling at queue submission [design].
fn is_coarse_split_after(name: &str) -> bool {
    let short = short_system_name(name);
    short == "late_prepass" || short.starts_with("main_transparent_pass")
}

fn finish_or_early(
    encoder: CommandEncoder,
    #[cfg(not(target_arch = "wasm32"))] heavy: bool,
    #[cfg(feature = "trace")] name: Cow<'static, str>,
) -> PendingCommandBuffer {
    #[cfg(target_arch = "wasm32")]
    {
        PendingCommandBuffer::Encoder {
            encoder,
            #[cfg(feature = "trace")]
            name,
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if heavy {
            PendingCommandBuffer::Early(early::EarlyFinish::start(
                encoder,
                #[cfg(feature = "trace")]
                name,
            ))
        } else {
            #[cfg(feature = "trace")]
            let _span = info_span!("finish_command_buffer", system = name.as_ref()).entered();
            PendingCommandBuffer::Buffer(encoder.finish())
        }
    }
}

/// NVForever early finish (#1427). Upstream finishes every pending encoder at once, in
/// `submit_pending_command_buffers`, while the render thread waits. Here an encoder is
/// handed to the compute threads as soon as its coarse phase finishes, so most are
/// finished by the time the frame is submitted. Whichever of a compute thread or the
/// submission reaches an encoder first finishes it; the submission waits only for one
/// already being finished. The command buffers are submitted in the same order as upstream.
#[cfg(not(target_arch = "wasm32"))]
mod early {
    use super::*;
    use alloc::sync::Arc;
    use std::sync::Condvar;

    enum State {
        Waiting {
            encoder: CommandEncoder,
            #[cfg(feature = "trace")]
            name: Cow<'static, str>,
        },
        Running,
        Done(CommandBuffer),
        Taken,
    }

    pub(super) struct EarlyFinish {
        state: Mutex<State>,
        done: Condvar,
    }

    /// Marks the slot taken if the finishing thread unwinds, so the submission panics
    /// instead of waiting for ever.
    struct UnwindGuard<'a>(&'a EarlyFinish, bool);

    impl Drop for UnwindGuard<'_> {
        fn drop(&mut self) {
            if !self.1 {
                *self.0.state.lock().unwrap_or_else(|e| e.into_inner()) = State::Taken;
                self.0.done.notify_all();
            }
        }
    }

    fn finish(
        encoder: CommandEncoder,
        #[cfg(feature = "trace")] name: &Cow<'static, str>,
    ) -> CommandBuffer {
        #[cfg(feature = "trace")]
        let _span = info_span!("finish_command_buffer", system = name.as_ref()).entered();
        encoder.finish()
    }

    impl EarlyFinish {
        /// Hands `encoder` to the compute threads.
        pub(super) fn start(
            encoder: CommandEncoder,
            #[cfg(feature = "trace")] name: Cow<'static, str>,
        ) -> Arc<Self> {
            let slot = Arc::new(Self {
                state: Mutex::new(State::Waiting {
                    encoder,
                    #[cfg(feature = "trace")]
                    name,
                }),
                done: Condvar::new(),
            });
            let task_slot = slot.clone();
            ComputeTaskPool::get()
                .spawn(async move { task_slot.run() })
                .detach();
            slot
        }

        /// On a compute thread: finishes the encoder unless the submission took it first.
        fn run(&self) {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !matches!(*guard, State::Waiting { .. }) {
                return;
            }
            let State::Waiting {
                encoder,
                #[cfg(feature = "trace")]
                name,
            } = core::mem::replace(&mut *guard, State::Running)
            else {
                unreachable!()
            };
            drop(guard);
            let mut unwind = UnwindGuard(self, false);
            let buffer = finish(
                encoder,
                #[cfg(feature = "trace")]
                &name,
            );
            unwind.1 = true;
            *self.state.lock().unwrap_or_else(|e| e.into_inner()) = State::Done(buffer);
            self.done.notify_all();
        }

        /// The command buffer if a compute thread has finished it.
        pub(super) fn try_take(&self) -> Option<CommandBuffer> {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !matches!(*guard, State::Done(_)) {
                return None;
            }
            let State::Done(buffer) = core::mem::replace(&mut *guard, State::Taken) else {
                unreachable!()
            };
            Some(buffer)
        }

        /// The command buffer: finished here if no compute thread has started on it,
        /// else waited for.
        pub(super) fn wait(&self) -> CommandBuffer {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                match core::mem::replace(&mut *guard, State::Taken) {
                    State::Waiting {
                        encoder,
                        #[cfg(feature = "trace")]
                        name,
                    } => {
                        drop(guard);
                        return finish(
                            encoder,
                            #[cfg(feature = "trace")]
                            &name,
                        );
                    }
                    State::Done(buffer) => return buffer,
                    State::Running => {
                        *guard = State::Running;
                        guard = self.done.wait(guard).unwrap_or_else(|e| e.into_inner());
                    }
                    State::Taken => {
                        panic!("finishing a command encoder failed on a compute thread")
                    }
                }
            }
        }
    }
}

wgpu_wrapper!(struct WgpuPendingCommandBuffersInner(Mutex<PendingCommandBuffersInner>));

/// A resource that holds command buffers and encoders that are pending submission to the render queue.
#[derive(Resource)]
pub struct PendingCommandBuffers(WgpuPendingCommandBuffersInner);

impl Default for PendingCommandBuffers {
    fn default() -> Self {
        Self(WgpuPendingCommandBuffersInner::new(Mutex::new(
            PendingCommandBuffersInner::default(),
        )))
    }
}

impl PendingCommandBuffers {
    fn lock(&self) -> MutexGuard<'_, PendingCommandBuffersInner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn push(&mut self, buffers: impl IntoIterator<Item = CommandBuffer>) {
        let mut inner = self.lock();
        inner.flush_shared_encoder();
        inner
            .commands
            .extend(buffers.into_iter().map(PendingCommandBuffer::Buffer));
    }

    pub fn push_encoder(&mut self, encoder: CommandEncoder, name: impl Into<Cow<'static, str>>) {
        #[cfg(not(feature = "trace"))]
        let _ = name;

        let mut inner = self.lock();
        inner.flush_shared_encoder();
        inner.commands.push(PendingCommandBuffer::Encoder {
            encoder,
            #[cfg(feature = "trace")]
            name: name.into(),
        });
    }

    /// Records commands onto the currently open shared encoder when idle, or onto a fresh
    /// lightweight shared encoder otherwise, preserving strict submission order after all
    /// previously queued commands without pushing a raw encoder into parallel finish.
    pub fn record_shared(
        &mut self,
        render_device: &RenderDevice,
        name: impl Into<Cow<'static, str>>,
        f: impl FnOnce(&mut CommandEncoder),
    ) {
        #[cfg(not(feature = "trace"))]
        let _ = name;

        let mut inner = self.lock();
        if !inner.in_flight_shared
            && inner.deferred_concurrent.is_empty()
            && let Some(shared) = inner.shared_encoder.as_mut()
        {
            f(&mut shared.encoder);
            return;
        }
        inner.flush_shared_encoder();
        let mut encoder =
            render_device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        f(&mut encoder);
        inner.shared_encoder = Some(SharedEncoder {
            encoder,
            #[cfg(not(target_arch = "wasm32"))]
            heavy: false,
            #[cfg(feature = "trace")]
            name: name.into(),
        });
    }

    pub fn finish(&mut self) -> impl Iterator<Item = CommandBuffer> {
        #[cfg(feature = "trace")]
        let _finish_command_buffers_span = info_span!("finish_command_buffers").entered();

        let commands = {
            let mut inner = self.lock();
            inner.flush_shared_encoder();
            core::mem::take(&mut inner.commands)
        };
        let commands = commands.into_iter();

        #[cfg(target_arch = "wasm32")]
        {
            finish_sequential(commands)
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            finish_parallel(commands)
        }
    }

    pub fn is_empty(&self) -> bool {
        let inner = self.lock();
        inner.commands.is_empty()
            && inner.shared_encoder.is_none()
            && inner.deferred_concurrent.is_empty()
    }

    pub fn len(&self) -> usize {
        let inner = self.lock();
        inner.commands.len()
            + usize::from(inner.shared_encoder.is_some())
            + inner.deferred_concurrent.len()
    }
}

/// Finishes pending command buffers sequentially, preserving their order.
///
/// Used on wasm, where wgpu command encoders and buffers are `!Send` and so
/// cannot be finished across task pool threads.
#[cfg(target_arch = "wasm32")]
fn finish_sequential(
    commands: impl Iterator<Item = PendingCommandBuffer>,
) -> impl Iterator<Item = CommandBuffer> {
    commands.into_iter().map(|command| match command {
        PendingCommandBuffer::Buffer(command_buffer) => command_buffer,
        PendingCommandBuffer::Encoder { encoder, .. } => encoder.finish(),
    })
}

/// Returns true only when multiple raw (unstarted) command encoders remain pending and
/// justify waking [`ComputeTaskPool::scope`]; at most one raw encoder finishes inline while
/// any [`early::EarlyFinish`] tasks continue running on background workers [design].
#[cfg(not(target_arch = "wasm32"))]
fn should_finish_encoders_in_parallel(encoder_count: usize) -> bool {
    encoder_count > 1
}

/// Finishes pending command encoders in parallel on the [`ComputeTaskPool`],
/// then reassembles the command buffers in their original order.
#[cfg(not(target_arch = "wasm32"))]
fn finish_parallel(
    commands: impl Iterator<Item = PendingCommandBuffer>,
) -> impl Iterator<Item = CommandBuffer> {
    struct PendingRawEncoder {
        index: usize,
        encoder: CommandEncoder,
        #[cfg(feature = "trace")]
        name: Cow<'static, str>,
    }

    let mut command_buffers = Vec::with_capacity(commands.size_hint().0);
    let mut pending_early = Vec::new();
    let mut pending_encoders = Vec::new();
    for (index, command) in commands.into_iter().enumerate() {
        match command {
            PendingCommandBuffer::Buffer(command_buffer) => {
                command_buffers.push((index, command_buffer));
            }
            // NVForever early finish (#1427): most are done by now.
            PendingCommandBuffer::Early(slot) => match slot.try_take() {
                Some(command_buffer) => command_buffers.push((index, command_buffer)),
                None => pending_early.push((index, slot)),
            },
            PendingCommandBuffer::Encoder {
                encoder,
                #[cfg(feature = "trace")]
                name,
            } => {
                pending_encoders.push(PendingRawEncoder {
                    index,
                    encoder,
                    #[cfg(feature = "trace")]
                    name,
                });
            }
        }
    }

    let had_pending = !pending_encoders.is_empty() || !pending_early.is_empty();
    if should_finish_encoders_in_parallel(pending_encoders.len()) {
        let mut finished_encoders = ComputeTaskPool::get().scope(|scope| {
            for PendingRawEncoder {
                index,
                encoder,
                #[cfg(feature = "trace")]
                name,
            } in pending_encoders
            {
                scope.spawn(async move {
                    #[cfg(feature = "trace")]
                    let _span =
                        info_span!("finish_command_buffer", system = name.as_ref()).entered();
                    (index, encoder.finish())
                });
            }
        });
        command_buffers.append(&mut finished_encoders);
    } else {
        for PendingRawEncoder {
            index,
            encoder,
            #[cfg(feature = "trace")]
            name,
        } in pending_encoders
        {
            #[cfg(feature = "trace")]
            let _span = info_span!("finish_command_buffer", system = name.as_ref()).entered();
            command_buffers.push((index, encoder.finish()));
        }
    }

    for (index, slot) in pending_early {
        command_buffers.push((index, slot.wait()));
    }

    if had_pending {
        command_buffers.sort_unstable_by_key(|(index, _)| *index);
    }

    command_buffers
        .into_iter()
        .map(|(_, command_buffer)| command_buffer)
}

#[derive(Default)]
struct RenderContextStateInner {
    command_encoder: Option<CommandEncoder>,
    // NVForever coarse encoder coalescing: true when `command_encoder` holds the
    // shared encoder slot from `PendingCommandBuffers`.
    borrowed_shared: bool,
    // NVForever encoder spans: ID of the GPU time span currently open on `command_encoder`.
    encoder_span_id: Option<u64>,
    // NVForever lightweight inline finish: true when the open encoder recorded a heavy
    // geometry/shadow pass or was split via `nvf_split_encoder`.
    #[cfg(not(target_arch = "wasm32"))]
    encoder_heavy: bool,
    #[cfg(feature = "trace")]
    encoder_name: Cow<'static, str>,
}

wgpu_wrapper!(struct WgpuRenderContextStateInner(RenderContextStateInner));

/// A resource that holds the current render context state, including command encoder and command buffers.
/// This is used internally by the [`RenderContext`] system parameter. Implements [`SystemBuffer`] to
/// append command buffers and unfinished encoders in topological system order. Pending encoders are
/// finished in parallel immediately before submission.
pub struct RenderContextState(WgpuRenderContextStateInner);

impl Default for RenderContextState {
    fn default() -> Self {
        Self(WgpuRenderContextStateInner::new(
            RenderContextStateInner::default(),
        ))
    }
}

impl SystemBuffer for RenderContextState {
    fn queue(&mut self, _system_meta: &SystemMeta, _world: DeferredWorld) {
        // NVForever coarse encoder coalescing: `RenderContext::drop` already returns or
        // flushes the command encoder to `PendingCommandBuffers` as soon as each render
        // system completes, so consecutive systems can share one encoder across a phase.
        self.0.encoder_span_id = None;
    }
}

/// NVForever encoder spans (measurement aid, `NVF_PLAY_TEST_PROFILE_ENCODERS=1`): a GPU
/// time span around everything each render system records, named `enc:<system>`, so the
/// work between and after the passes' own spans (copies, resolves, passes without a
/// span) is timed too. The passes' spans nest inside it.
fn encoder_spans_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("NVF_PLAY_TEST_PROFILE_ENCODERS").is_ok_and(|v| v == "1"))
}

impl Drop for RenderContext<'_, '_> {
    fn drop(&mut self) {
        self.end_encoder_span();
        let split = is_coarse_split_after(self.system_name.as_str());
        self.release_local_encoder(split);
    }
}

/// A system parameter that provides access to a command encoder and render device for issuing
/// rendering commands inside any system running beneath the root [`super::RenderGraph`] schedule in the
/// [`super::render_system`] system.
#[derive(SystemParam)]
pub struct RenderContext<'w, 's> {
    state: Deferred<'s, RenderContextState>,
    system_name: SystemName,
    render_device: Res<'w, RenderDevice>,
    pending: Res<'w, PendingCommandBuffers>,
    diagnostics_recorder: Option<Res<'w, DiagnosticsRecorder>>,
}

impl<'w, 's> RenderContext<'w, 's> {
    fn acquire_encoder(&mut self) -> &mut CommandEncoder {
        if self.state.0.command_encoder.is_none() {
            let name = self.system_name.as_str();
            let mut inner = self.pending.lock();
            if !inner.in_flight_shared {
                inner.in_flight_shared = true;
                self.state.0.borrowed_shared = true;
                if let Some(shared) = inner.shared_encoder.take() {
                    self.state.0.command_encoder = Some(shared.encoder);
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.state.0.encoder_heavy |= shared.heavy;
                    }
                    #[cfg(feature = "trace")]
                    {
                        self.state.0.encoder_name = shared.name;
                    }
                } else {
                    drop(inner);
                    let encoder = self.render_device.create_command_encoder(
                        &wgpu::CommandEncoderDescriptor { label: Some(name) },
                    );
                    self.state.0.command_encoder = Some(encoder);
                    #[cfg(feature = "trace")]
                    {
                        self.state.0.encoder_name = Cow::Owned(name.into());
                    }
                }
            } else {
                drop(inner);
                self.state.0.borrowed_shared = false;
                let encoder = self.render_device.create_command_encoder(
                    &wgpu::CommandEncoderDescriptor { label: Some(name) },
                );
                self.state.0.command_encoder = Some(encoder);
                #[cfg(feature = "trace")]
                {
                    self.state.0.encoder_name = Cow::Owned(name.into());
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if is_heavy_render_system(self.system_name.as_str()) {
            self.state.0.encoder_heavy = true;
        }
        self.state.0.command_encoder.as_mut().unwrap()
    }

    fn release_local_encoder(&mut self, force_flush: bool) {
        let encoder = self.state.0.command_encoder.take();
        let borrowed_shared = core::mem::take(&mut self.state.0.borrowed_shared);
        #[cfg(not(target_arch = "wasm32"))]
        let heavy = core::mem::take(&mut self.state.0.encoder_heavy);
        #[cfg(feature = "trace")]
        let name = core::mem::take(&mut self.state.0.encoder_name);

        if let Some(encoder) = encoder {
            if borrowed_shared {
                let mut guard = self.pending.lock();
                let inner = &mut *guard;
                inner.in_flight_shared = false;
                let has_deferred = !inner.deferred_concurrent.is_empty();
                if force_flush || has_deferred {
                    let cmd = finish_or_early(
                        encoder,
                        #[cfg(not(target_arch = "wasm32"))]
                        heavy,
                        #[cfg(feature = "trace")]
                        name,
                    );
                    inner.commands.push(cmd);
                    if has_deferred {
                        inner.commands.append(&mut inner.deferred_concurrent);
                    }
                } else {
                    inner.shared_encoder = Some(SharedEncoder {
                        encoder,
                        #[cfg(not(target_arch = "wasm32"))]
                        heavy,
                        #[cfg(feature = "trace")]
                        name,
                    });
                }
            } else {
                let cmd = finish_or_early(
                    encoder,
                    #[cfg(not(target_arch = "wasm32"))]
                    heavy,
                    #[cfg(feature = "trace")]
                    name,
                );
                let mut inner = self.pending.lock();
                if inner.in_flight_shared {
                    inner.deferred_concurrent.push(cmd);
                } else {
                    inner.flush_shared_encoder();
                    inner.commands.push(cmd);
                }
            }
        } else if borrowed_shared {
            let mut guard = self.pending.lock();
            let inner = &mut *guard;
            inner.in_flight_shared = false;
            inner.commands.append(&mut inner.deferred_concurrent);
        } else if force_flush {
            let mut inner = self.pending.lock();
            if !inner.in_flight_shared {
                inner.flush_shared_encoder();
            }
        }
    }

    /// Returns the render device associated with this render context.
    pub fn render_device(&self) -> &RenderDevice {
        &self.render_device
    }

    /// Returns the diagnostics recorder, if available.
    pub fn diagnostic_recorder(&self) -> Option<Res<'w, DiagnosticsRecorder>> {
        self.diagnostics_recorder.as_ref().map(Res::clone)
    }

    /// Returns the current command encoder, creating or borrowing the shared phase encoder
    /// if one does not already exist for this system.
    pub fn command_encoder(&mut self) -> &mut CommandEncoder {
        self.begin_encoder_span();
        self.acquire_encoder()
    }

    // NVForever encoder spans: see `encoder_spans_on`.
    fn begin_encoder_span(&mut self) {
        if self.state.0.encoder_span_id.is_some() || !encoder_spans_on() {
            return;
        }
        if self.diagnostics_recorder.is_none() {
            return;
        }
        let short = short_system_name(self.system_name.as_str());
        let span_name = alloc::format!("enc:{short}");
        let _ = self.acquire_encoder();
        if let (Some(recorder), Some(encoder)) = (
            self.diagnostics_recorder.as_deref(),
            self.state.0.command_encoder.as_mut(),
        ) {
            let id = crate::diagnostic::RecordDiagnostics::begin_time_span_id(
                recorder,
                encoder,
                span_name.into(),
            );
            self.state.0.encoder_span_id = Some(id);
        }
    }

    fn end_encoder_span(&mut self) {
        let Some(span_id) = self.state.0.encoder_span_id.take() else {
            return;
        };
        if let (Some(recorder), Some(encoder)) = (
            self.diagnostics_recorder.as_deref(),
            self.state.0.command_encoder.as_mut(),
        ) {
            crate::diagnostic::RecordDiagnostics::end_time_span_id(recorder, encoder, span_id);
        }
    }

    /// Begins a tracked render pass with the given descriptor.
    pub fn begin_tracked_render_pass<'a>(
        &'a mut self,
        descriptor: RenderPassDescriptor<'_>,
    ) -> TrackedRenderPass<'a> {
        self.begin_encoder_span();
        let _ = self.acquire_encoder();
        let command_encoder = self.state.0.command_encoder.as_mut().unwrap();
        let render_pass = command_encoder.begin_render_pass(&descriptor);
        TrackedRenderPass::new(&self.render_device, render_pass)
    }

    /// NVForever split encoders (2026-11-25, engine/vendor/README.md "hosted shadow views"):
    /// what the system records from here goes into a new command encoder, submitted after
    /// the one so far. A system's encoders are finished side by side on the compute threads
    /// (early finish, above), so a system that records much can split what it records and
    /// not have the submission wait for one long encoder.
    pub fn nvf_split_encoder(&mut self) {
        self.end_encoder_span();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.state.0.encoder_heavy = true;
        }
        self.release_local_encoder(true);
    }

    /// Adds a finished command buffer to be submitted later.
    pub fn add_command_buffer(&mut self, command_buffer: CommandBuffer) {
        self.end_encoder_span();
        self.release_local_encoder(true);
        let mut inner = self.pending.lock();
        let cmd = PendingCommandBuffer::Buffer(command_buffer);
        if inner.in_flight_shared {
            inner.deferred_concurrent.push(cmd);
        } else {
            inner.flush_shared_encoder();
            inner.commands.push(cmd);
        }
    }
}

/// A system parameter that can be used to explicitly flush pending command buffers to the render queue.
/// This is typically not necessary, as command buffers are automatically flushed at the end of each
/// render system. However, in some cases it may be useful to flush command buffers earlier.
#[derive(SystemParam)]
pub struct FlushCommands<'w> {
    pending: ResMut<'w, PendingCommandBuffers>,
    queue: Res<'w, super::RenderQueue>,
}

impl<'w> FlushCommands<'w> {
    /// Flushes all pending command buffers to the render queue.
    pub fn flush(&mut self) {
        let mut buffers = self.pending.finish().peekable();
        if buffers.peek().is_some() {
            self.queue.submit(buffers);
        }
    }
}

/// The entity corresponding to the current view being rendered.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Deref, DerefMut)]
pub struct CurrentView(pub Entity);

/// A query that fetches components for the entity corresponding to the current view being rendered,
/// as defined by the [`CurrentView`] resource, equivalent to `query.get(current_view.entity())`.
pub struct ViewQuery<'w, 's, D: QueryData, F: QueryFilter = ()> {
    entity: Entity,
    item: D::Item<'w, 's>,
    _filter: PhantomData<F>,
}

impl<'w, 's, D: QueryData, F: QueryFilter> ViewQuery<'w, 's, D, F> {
    #[inline]
    pub fn entity(&self) -> Entity {
        self.entity
    }

    #[inline]
    pub fn into_inner(self) -> D::Item<'w, 's> {
        self.item
    }
}

pub struct ViewQueryState<D: QueryData, F: QueryFilter> {
    resource_id: ComponentId,
    query_state: QueryState<D, F>,
}

// SAFETY: ViewQuery accesses the CurrentView resource (read) and query components.
// Access is properly registered in init_access.
unsafe impl<'a, D: QueryData + 'static, F: QueryFilter + 'static> SystemParam
    for ViewQuery<'a, '_, D, F>
{
    type State = ViewQueryState<D, F>;
    type Item<'w, 's> = ViewQuery<'w, 's, D, F>;

    fn init_state(world: &mut World) -> Self::State {
        ViewQueryState {
            resource_id: world
                .components_registrator()
                .register_component::<CurrentView>(),
            query_state: QueryState::new(world),
        }
    }

    fn init_access(
        state: &Self::State,
        system_meta: &mut SystemMeta,
        system_access: &mut SystemAccess,
        world: &mut World,
    ) {
        let component_access_set = system_access.require_shared_access::<Self>(system_meta);
        component_access_set.add_resource_read(state.resource_id);

        <Query<'_, '_, D, F> as SystemParam>::init_access(
            &state.query_state,
            system_meta,
            system_access,
            world,
        );
    }

    #[inline]
    unsafe fn get_param<'w, 's>(
        state: &'s mut Self::State,
        _system_meta: &SystemMeta,
        world: UnsafeWorldCell<'w>,
        _change_tick: Tick,
    ) -> Result<Self::Item<'w, 's>, SystemParamValidationError> {
        // SAFETY: We have registered resource read access in init_access
        let current_view = unsafe { world.get_resource::<CurrentView>() };

        let Some(current_view) = current_view else {
            return Err(SystemParamValidationError::skipped::<Self>(
                "CurrentView resource not present",
            ));
        };

        let entity = current_view.entity();

        // SAFETY: Query state access is properly registered in init_access.
        // The caller ensures the world matches the one used in init_state.
        let item = unsafe { state.query_state.get_unchecked(world, entity) }.map_err(|_| {
            SystemParamValidationError::skipped::<Self>("Current view entity does not match query")
        })?;

        Ok(ViewQuery {
            entity,
            item,
            _filter: PhantomData,
        })
    }
}

// SAFETY: ViewQuery with ReadOnlyQueryData only reads from the world.
unsafe impl<'w, 's, D: bevy_ecs::query::ReadOnlyQueryData + 'static, F: QueryFilter + 'static>
    bevy_ecs::system::ReadOnlySystemParam for ViewQuery<'w, 's, D, F>
{
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coarse_split_flushes_after_late_prepass_and_main_transparent_pass() {
        assert!(is_coarse_split_after("bevy_core_pipeline::core_3d::main_transparent_pass_3d"));
        assert!(is_coarse_split_after("main_transparent_pass_2d"));
        assert!(is_coarse_split_after("bevy_core_pipeline::prepass::late_prepass"));
        assert!(is_coarse_split_after("late_prepass"));
        assert!(!is_coarse_split_after("late_prepass_build_indirect_parameters"));
        assert!(!is_coarse_split_after("main_opaque_pass_3d"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn single_raw_encoder_finishes_inline_without_scope() {
        assert!(!should_finish_encoders_in_parallel(0));
        assert!(!should_finish_encoders_in_parallel(1));
        assert!(should_finish_encoders_in_parallel(2));
    }
}
