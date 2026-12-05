use super::{Vram, MB};
use ash::vk;
use bevy::prelude::Resource;
use bevy::render::renderer::RenderDevice;

#[derive(Default, Resource)]
pub(super) struct Hardware {
    pub(super) capacity_mb: Option<u64>,
    #[cfg(windows)]
    dxgi: Option<windows::Win32::Graphics::Dxgi::IDXGIAdapter3>,
}

impl Hardware {
    pub(super) fn discover(device: &RenderDevice) -> Self {
        #[cfg(windows)]
        let dxgi = dxgi_adapter(device);
        #[cfg(windows)]
        let dxgi_capacity_mb = dxgi.as_ref().and_then(|adapter| {
            // SAFETY: reads the description of the live adapter.
            let desc = unsafe { adapter.GetDesc1() }.ok()?;
            let mb = desc.DedicatedVideoMemory as u64 / MB;
            (mb != 0).then_some(mb)
        });
        #[cfg(not(windows))]
        let dxgi_capacity_mb = None;
        Self {
            capacity_mb: dxgi_capacity_mb.or_else(|| vulkan_capacity(device)),
            #[cfg(windows)]
            dxgi,
        }
    }

    pub(super) fn live_dxgi(&self) -> Option<Vram> {
        #[cfg(windows)]
        {
            use windows::Win32::Graphics::Dxgi::{
                DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
            };
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            // SAFETY: the adapter is live and DXGI writes a single initialized structure.
            // wgpu opens the default node (0).
            unsafe {
                self.dxgi.as_ref()?.QueryVideoMemoryInfo(
                    0,
                    DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
                    &mut info,
                )
            }
            .ok()?;
            let budget_mb = info.Budget / MB;
            (budget_mb > 0).then(|| Vram {
                budget_mb,
                capacity_mb: self.capacity_mb,
                used_mb: Some(info.CurrentUsage / MB),
                source: "DXGI local segment".into(),
                detail: None,
            })
        }
        #[cfg(not(windows))]
        None
    }
}

fn vulkan_capacity(device: &RenderDevice) -> Option<u64> {
    // SAFETY: the device guard holds the physical device and owning instance live. Only read
    // properties; Vulkan returns them by value.
    let hal = unsafe { device.wgpu_device().as_hal::<wgpu::hal::api::Vulkan>() }?;
    let instance = hal.shared_instance().raw_instance();
    // SAFETY: the physical device was enumerated by this instance.
    let props =
        unsafe { instance.get_physical_device_memory_properties(hal.raw_physical_device()) };
    let total: u64 = props.memory_heaps[..props.memory_heap_count as usize]
        .iter()
        .filter(|heap| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
        .map(|heap| heap.size)
        .sum();
    let mb = total / MB;
    (mb > 0).then_some(mb)
}

#[cfg(windows)]
fn dxgi_adapter(device: &RenderDevice) -> Option<windows::Win32::Graphics::Dxgi::IDXGIAdapter3> {
    use windows::Win32::Foundation::LUID;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory4};

    let wgpu_device = device.wgpu_device();
    // SAFETY: read the identity from the actual live device; never match by display order
    // or by a possibly duplicated vendor/model pair.
    let luid = if let Some(dx12) = unsafe { wgpu_device.as_hal::<wgpu::hal::api::Dx12>() } {
        // SAFETY: the guard owns the borrow of the live ID3D12Device.
        unsafe { dx12.raw_device().GetAdapterLuid() }
    } else {
        // SAFETY: read-only property query on the physical device owned by this instance.
        let vulkan = unsafe { wgpu_device.as_hal::<wgpu::hal::api::Vulkan>() }?;
        let mut ids = vk::PhysicalDeviceIDProperties::default();
        let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut ids);
        // SAFETY: wgpu Vulkan requires Vulkan 1.1; the chained structure is supported in 1.1.
        unsafe {
            vulkan
                .shared_instance()
                .raw_instance()
                .get_physical_device_properties2(vulkan.raw_physical_device(), &mut props)
        };
        if ids.device_luid_valid == vk::FALSE {
            return None;
        }
        let [a, b, c, d, e, f, g, h] = ids.device_luid;
        LUID {
            LowPart: u32::from_le_bytes([a, b, c, d]),
            HighPart: i32::from_le_bytes([e, f, g, h]),
        }
    };
    // SAFETY: this creates a factory and asks it for a retained COM interface for the LUID.
    let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }.ok()?;
    unsafe { factory.EnumAdapterByLuid(luid) }.ok()
}
