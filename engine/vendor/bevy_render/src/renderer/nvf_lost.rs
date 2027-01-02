//! NVForever (#10017): a buffer made on a lost device does not panic.
//!
//! The loss is handled between frames (`error_handler::update_state`), so the frame in flight
//! goes on with the dead device. Most calls only give an error there, but a buffer created
//! mapped has no memory to write to, and upstream (wgpu's `create_buffer_init`, the slab
//! allocator, `GpuShaderBuffer`) panics on that. Here such a buffer is left invalid, and the frame ends
//! at the error handler as every other error of the loss does. Without a loss the panic stays.

use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

/// A device of this process was lost. Never unset.
static LOST: AtomicBool = AtomicBool::new(false);

/// How long a failed mapping waits to hear of the loss: wgpu marks the device invalid just
/// before it calls the loss callback, on whichever thread found the loss.
const NEWS: Duration = Duration::from_millis(100);

/// The graphics device is lost: called by the loss callback, and by a test that destroys one.
pub fn nvf_note_device_lost() {
    LOST.store(true, Ordering::SeqCst);
}

/// The memory of `buffer`, just created mapped. `None` when the device is lost: there is
/// nothing to fill or unmap.
pub fn nvf_mapped_at_creation(
    buffer: &wgpu::Buffer,
    len: wgpu::BufferAddress,
) -> Option<wgpu::BufferViewMut> {
    unless_lost(buffer.get_mapped_range_mut(..len), &LOST, NEWS)
}

fn unless_lost<T, E: core::fmt::Debug>(mapped: Result<T, E>, lost: &AtomicBool, news: Duration) -> Option<T> {
    match mapped {
        Ok(mapped) => Some(mapped),
        Err(e) => {
            let asked = std::time::Instant::now();
            while !lost.load(Ordering::SeqCst) {
                assert!(asked.elapsed() < news, "Failed to get mapped range for buffer created with mapped_at_creation: {e:?}");
                std::thread::sleep(Duration::from_millis(1));
            }
            None
        }
    }
}

/// `wgpu::util::DeviceExt::create_buffer_init`, but for a lost device (the module's notes).
pub(super) fn create_buffer_init(
    device: &wgpu::Device,
    desc: &wgpu::util::BufferInitDescriptor,
) -> wgpu::Buffer {
    let len = desc.contents.len() as wgpu::BufferAddress;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: desc.label,
        size: len.next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
        usage: desc.usage,
        mapped_at_creation: len != 0,
    });
    if len != 0 {
        let size = buffer.size();
        if let Some(mut mapped) = nvf_mapped_at_creation(&buffer, size) {
            mapped.slice(..desc.contents.len()).copy_from_slice(desc.contents);
            drop(mapped);
            buffer.unmap();
        }
    }
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_mapping_is_let_through_only_after_a_loss() {
        let lost = AtomicBool::new(false);
        assert_eq!(unless_lost(Ok::<_, ()>(1), &lost, NEWS), Some(1));
        // The callback comes a moment after the failure.
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(5));
                lost.store(true, Ordering::SeqCst);
            });
            assert_eq!(unless_lost(Err::<u8, _>("unmapped"), &lost, Duration::from_secs(20)), None);
        });
    }

    #[test]
    #[should_panic(expected = "Failed to get mapped range")]
    fn a_failed_mapping_without_a_loss_still_panics() {
        unless_lost(Err::<u8, _>("unmapped"), &AtomicBool::new(false), Duration::from_millis(2));
    }
}
