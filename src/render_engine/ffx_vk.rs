//! AMD FidelityFX SDK v2.4.0 (FSR 4.1.2 / FSR 4 Lite / FSR 3.1.6) Vulkan integration.
//!
//! On Windows + Vulkan, this module:
//! 1. Injects the Vulkan device extensions & feature chains required by FSR 4.1.2 (FP8, INT8,
//!    Lightweight INT8 "FSR 4 Lite") and FSR 3.1.6 via Bevy's `RawVulkanInitSettings`.
//! 2. Preserves DirectX 12 / OpenGL backend selection via `RenderCreation::manual` when the user
//!    explicitly chooses a non-Vulkan backend in Video Settings.
//! 3. Dynamically loads AMD's signed `amd_fidelityfx_loader_vk.dll` (with fallback to
//!    `amd_fidelityfx_upscaler_vk.dll`), pre-warms all quality preset pipelines into the Vulkan
//!    driver shader cache at startup, synchronizes context & preset transitions safely on
//!    single-threaded frame boundaries (`wgpu::PollType::wait_indefinitely`), and dispatches
//!    `ffxDispatch` directly onto `wgpu-hal` Vulkan command buffers.
//!
//! On non-Windows platforms (or non-Vulkan backends), `PalmBeachFSR` automatically falls back to
//! the cross-platform spatial EASU + RCAS shader pipeline.

use bevy::prelude::*;

#[cfg(not(target_os = "windows"))]
use bevy::render::settings::{Backends, PowerPreference, RenderCreation, WgpuSettings};

/// Plugin registered BEFORE `DefaultPlugins` so `RenderPlugin` picks up `RawVulkanInitSettings`
/// when creating the Vulkan device on Windows.
#[derive(Default)]
pub struct FfxVulkanInitPlugin;

fn unused_diagnostic_features() -> wgpu::Features {
    // The performance monitor and benchmark use timestamps. Pipeline statistics
    // add queries to render passes and readback work without feeding either UI.
    if std::env::var("PBC_RENDER_PIPELINE_STATS").as_deref() == Ok("1") {
        wgpu::Features::empty()
    } else {
        wgpu::Features::PIPELINE_STATISTICS_QUERY
    }
}

#[cfg(not(target_os = "windows"))]
impl Plugin for FfxVulkanInitPlugin {
    fn build(&self, _app: &mut App) {}
}

#[cfg(not(target_os = "windows"))]
pub fn build_render_creation(
    chosen_backends: Backends,
    power_preference: PowerPreference,
) -> RenderCreation {
    let mut settings = WgpuSettings {
        backends: Some(chosen_backends),
        power_preference,
        disabled_features: Some(unused_diagnostic_features()),
        ..default()
    };
    settings.features |= supported_bc_compression(chosen_backends, power_preference);
    RenderCreation::Automatic(Box::new(settings))
}

#[cfg(not(target_os = "windows"))]
fn supported_bc_compression(
    backends: Backends,
    power_preference: PowerPreference,
) -> wgpu::Features {
    if backends.contains(Backends::GL)
        || !(backends.contains(Backends::VULKAN) || backends.contains(Backends::DX12))
    {
        return wgpu::Features::empty();
    }
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = backends;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = bevy::tasks::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }));
    adapter
        .ok()
        .filter(|adapter| {
            adapter
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
        })
        .map(|_| wgpu::Features::TEXTURE_COMPRESSION_BC)
        .unwrap_or_else(wgpu::Features::empty)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use ash::vk::{self, Handle};
    use bevy::ecs::entity::{EntityHashMap, EntityHashSet};
    use bevy::render::{
        render_resource::TextureUsages,
        renderer::{
            raw_vulkan_init::{AdditionalVulkanFeatures, RawVulkanInitSettings},
            RenderAdapter, RenderAdapterInfo, RenderContext, RenderDevice, RenderInstance,
            RenderQueue,
        },
        settings::{Backends, PowerPreference, RenderCreation, WgpuSettings, WgpuSettingsPriority},
    };
    use libloading::os::windows::Library as WinLibrary;
    use std::ffi::{c_char, c_void, CStr};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Arc, Mutex,
    };
    use std::time::Instant;
    use wgpu::hal::api::Vulkan;

    fn supported_bc_compression(
        backends: Backends,
        power_preference: PowerPreference,
    ) -> wgpu::Features {
        if backends.contains(Backends::GL)
            || !(backends.contains(Backends::VULKAN) || backends.contains(Backends::DX12))
        {
            return wgpu::Features::empty();
        }
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backends;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = bevy::tasks::block_on(instance.request_adapter(
            &wgpu::RequestAdapterOptions {
                power_preference,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            },
        ));
        adapter
            .ok()
            .filter(|adapter| {
                adapter
                    .features()
                    .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            })
            .map(|_| wgpu::Features::TEXTURE_COMPRESSION_BC)
            .unwrap_or_else(wgpu::Features::empty)
    }

    const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0000_0100;
    const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;

    /// Number of initial frames after enabling FSR (or resizing output) that render via the
    /// spatial EASU+RCAS pass with zero camera jitter while Bevy's async `PipelineCache` finishes
    /// specializing `DepthPrepass` + `MotionVectorPrepass` shaders.
    const PREPASS_WARMUP_FRAMES: u8 = 2;

    // -------------------------------------------------------------------------
    // Vulkan feature structs for FSR 4.1.2 (FP8 / INT8 / FSR 4 Lite) & FSR 3.1.6
    // -------------------------------------------------------------------------

    #[repr(C)]
    #[allow(dead_code)]
    struct VkPhysicalDeviceComputeShaderDerivativesFeaturesKHR {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        compute_derivative_group_quads: vk::Bool32,
        compute_derivative_group_linear: vk::Bool32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct VkPhysicalDeviceShaderFloat8FeaturesEXT {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        shader_float8: vk::Bool32,
        shader_float8_cooperative_matrix: vk::Bool32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct VkPhysicalDeviceShaderDemoteToHelperInvocationFeaturesEXT {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        shader_demote_to_helper_invocation: vk::Bool32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct VkPhysicalDeviceSynchronization2FeaturesKHR {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        synchronization2: vk::Bool32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceAntiLagFeaturesAMD {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        anti_lag: vk::Bool32,
    }

    #[repr(C)]
    struct VkAntiLagPresentationInfoAMD {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        stage: u32,
        frame_index: u64,
    }

    #[repr(C)]
    struct VkAntiLagDataAMD {
        s_type: vk::StructureType,
        p_next: *const c_void,
        mode: u32,
        max_fps: u32,
        p_presentation_info: *const VkAntiLagPresentationInfoAMD,
    }

    const _: () = assert!(std::mem::size_of::<VkPhysicalDeviceAntiLagFeaturesAMD>() == 24);
    const _: () = assert!(std::mem::size_of::<VkAntiLagPresentationInfoAMD>() == 32);
    const _: () = assert!(std::mem::size_of::<VkAntiLagDataAMD>() == 32);

    const STYPE_COMPUTE_SHADER_DERIVATIVES_FEATURES_KHR: vk::StructureType =
        vk::StructureType::from_raw(1_000_201_000);
    const STYPE_SHADER_DEMOTE_TO_HELPER_INVOCATION_FEATURES: vk::StructureType =
        vk::StructureType::from_raw(1_000_276_000);
    const STYPE_SYNCHRONIZATION_2_FEATURES: vk::StructureType =
        vk::StructureType::from_raw(1_000_314_007);
    const STYPE_PHYSICAL_DEVICE_ANTI_LAG_FEATURES_AMD: vk::StructureType =
        vk::StructureType::from_raw(1_000_476_000);
    const STYPE_ANTI_LAG_DATA_AMD: vk::StructureType =
        vk::StructureType::from_raw(1_000_476_001);
    const STYPE_ANTI_LAG_PRESENTATION_INFO_AMD: vk::StructureType =
        vk::StructureType::from_raw(1_000_476_002);
    const STYPE_SHADER_FLOAT8_FEATURES_EXT: vk::StructureType =
        vk::StructureType::from_raw(1_000_567_000);

    const VK_ANTI_LAG_MODE_OFF_AMD: u32 = 2;
    const VK_ANTI_LAG_STAGE_INPUT_AMD: u32 = 0;
    const VK_ANTI_LAG_STAGE_PRESENT_AMD: u32 = 1;

    type PfnVkAntiLagUpdateAMD =
        unsafe extern "system" fn(device: vk::Device, p_data: *const VkAntiLagDataAMD);

    /// Marker recorded in `AdditionalVulkanFeatures` when `VK_AMD_anti_lag` and
    /// `VkPhysicalDeviceAntiLagFeaturesAMD::antiLag` were both detected and enabled on the device.
    pub struct AmdAntiLagDeviceEnabled;

    impl Plugin for FfxVulkanInitPlugin {
        fn build(&self, app: &mut App) {
            let mut raw_vk = app
                .world_mut()
                .get_resource_or_init::<RawVulkanInitSettings>();

            // SAFETY: We only enable extensions & feature bits verified as supported on the
            // physical device via vkEnumerateDeviceExtensionProperties + vkGetPhysicalDeviceFeatures2,
            // and never disable any feature requested by wgpu.
            unsafe {
                raw_vk.add_create_device_callback(|args, raw_adapter, extra_features| {
                    let raw_instance = raw_adapter.shared_instance().raw_instance();
                    let phys_device = raw_adapter.raw_physical_device();

                    let Ok(avail_props) =
                        raw_instance.enumerate_device_extension_properties(phys_device)
                    else {
                        return;
                    };

                    let has_ext = |target: &CStr| -> bool {
                        avail_props
                            .iter()
                            .any(|prop| CStr::from_ptr(prop.extension_name.as_ptr()) == target)
                    };

                    let mut push_ext = |ext: &'static CStr| {
                        if !args.extensions.contains(&ext) {
                            args.extensions.push(ext);
                        }
                    };

                    // Query optional feature support via vkGetPhysicalDeviceFeatures2
                    let support_deriv = has_ext(c"VK_KHR_compute_shader_derivatives");
                    let support_fp8 = has_ext(c"VK_EXT_shader_float8");
                    let support_demote = has_ext(c"VK_EXT_shader_demote_to_helper_invocation");
                    let support_sync2 = has_ext(c"VK_KHR_synchronization2");
                    let support_anti_lag = std::env::var("PBC_DISABLE_ANTI_LAG").as_deref()
                        != Ok("1")
                        && has_ext(c"VK_AMD_anti_lag");

                    let mut q_deriv = VkPhysicalDeviceComputeShaderDerivativesFeaturesKHR {
                        s_type: STYPE_COMPUTE_SHADER_DERIVATIVES_FEATURES_KHR,
                        p_next: ptr::null_mut(),
                        compute_derivative_group_quads: 0,
                        compute_derivative_group_linear: 0,
                    };
                    let mut q_fp8 = VkPhysicalDeviceShaderFloat8FeaturesEXT {
                        s_type: STYPE_SHADER_FLOAT8_FEATURES_EXT,
                        p_next: ptr::null_mut(),
                        shader_float8: 0,
                        shader_float8_cooperative_matrix: 0,
                    };
                    let mut q_demote = VkPhysicalDeviceShaderDemoteToHelperInvocationFeaturesEXT {
                        s_type: STYPE_SHADER_DEMOTE_TO_HELPER_INVOCATION_FEATURES,
                        p_next: ptr::null_mut(),
                        shader_demote_to_helper_invocation: 0,
                    };
                    let mut q_sync2 = VkPhysicalDeviceSynchronization2FeaturesKHR {
                        s_type: STYPE_SYNCHRONIZATION_2_FEATURES,
                        p_next: ptr::null_mut(),
                        synchronization2: 0,
                    };
                    let mut q_anti_lag = VkPhysicalDeviceAntiLagFeaturesAMD {
                        s_type: STYPE_PHYSICAL_DEVICE_ANTI_LAG_FEATURES_AMD,
                        p_next: ptr::null_mut(),
                        anti_lag: 0,
                    };

                    let mut query_head: *mut c_void = ptr::null_mut();
                    if support_deriv {
                        q_deriv.p_next = query_head;
                        query_head = (&mut q_deriv as *mut _) as *mut c_void;
                    }
                    if support_fp8 {
                        q_fp8.p_next = query_head;
                        query_head = (&mut q_fp8 as *mut _) as *mut c_void;
                    }
                    if support_demote {
                        q_demote.p_next = query_head;
                        query_head = (&mut q_demote as *mut _) as *mut c_void;
                    }
                    if support_sync2 {
                        q_sync2.p_next = query_head;
                        query_head = (&mut q_sync2 as *mut _) as *mut c_void;
                    }
                    if support_anti_lag {
                        q_anti_lag.p_next = query_head;
                        query_head = (&mut q_anti_lag as *mut _) as *mut c_void;
                    }

                    if !query_head.is_null() {
                        let mut features2 = vk::PhysicalDeviceFeatures2::default();
                        features2.p_next = query_head;
                        raw_instance.get_physical_device_features2(phys_device, &mut features2);
                    }

                    if support_deriv
                        && (q_deriv.compute_derivative_group_quads != 0
                            || q_deriv.compute_derivative_group_linear != 0)
                    {
                        push_ext(c"VK_KHR_compute_shader_derivatives");
                        let leaked = Box::leak(Box::new(
                            VkPhysicalDeviceComputeShaderDerivativesFeaturesKHR {
                                s_type: STYPE_COMPUTE_SHADER_DERIVATIVES_FEATURES_KHR,
                                p_next: args.create_info.p_next as *mut c_void,
                                compute_derivative_group_quads: q_deriv
                                    .compute_derivative_group_quads,
                                compute_derivative_group_linear: q_deriv
                                    .compute_derivative_group_linear,
                            },
                        ));
                        args.create_info.p_next = (leaked
                            as *mut VkPhysicalDeviceComputeShaderDerivativesFeaturesKHR)
                            .cast::<c_void>();
                    }

                    if support_fp8
                        && (q_fp8.shader_float8 != 0 || q_fp8.shader_float8_cooperative_matrix != 0)
                    {
                        push_ext(c"VK_EXT_shader_float8");
                        let leaked = Box::leak(Box::new(VkPhysicalDeviceShaderFloat8FeaturesEXT {
                            s_type: STYPE_SHADER_FLOAT8_FEATURES_EXT,
                            p_next: args.create_info.p_next as *mut c_void,
                            shader_float8: q_fp8.shader_float8,
                            shader_float8_cooperative_matrix: q_fp8
                                .shader_float8_cooperative_matrix,
                        }));
                        args.create_info.p_next = (leaked
                            as *mut VkPhysicalDeviceShaderFloat8FeaturesEXT)
                            .cast::<c_void>();
                    }

                    if support_demote && q_demote.shader_demote_to_helper_invocation != 0 {
                        push_ext(c"VK_EXT_shader_demote_to_helper_invocation");
                        let leaked = Box::leak(Box::new(
                            VkPhysicalDeviceShaderDemoteToHelperInvocationFeaturesEXT {
                                s_type: STYPE_SHADER_DEMOTE_TO_HELPER_INVOCATION_FEATURES,
                                p_next: args.create_info.p_next as *mut c_void,
                                shader_demote_to_helper_invocation: vk::TRUE,
                            },
                        ));
                        args.create_info.p_next = (leaked
                            as *mut VkPhysicalDeviceShaderDemoteToHelperInvocationFeaturesEXT)
                            .cast::<c_void>();
                    }

                    if support_sync2 && q_sync2.synchronization2 != 0 {
                        push_ext(c"VK_KHR_synchronization2");
                        let leaked =
                            Box::leak(Box::new(VkPhysicalDeviceSynchronization2FeaturesKHR {
                                s_type: STYPE_SYNCHRONIZATION_2_FEATURES,
                                p_next: args.create_info.p_next as *mut c_void,
                                synchronization2: vk::TRUE,
                            }));
                        args.create_info.p_next = (leaked
                            as *mut VkPhysicalDeviceSynchronization2FeaturesKHR)
                            .cast::<c_void>();
                    }

                    // Pure extension-only capabilities used by AMD FidelityFX Vulkan backend
                    if has_ext(c"VK_KHR_get_memory_requirements2") {
                        push_ext(c"VK_KHR_get_memory_requirements2");
                    }
                    if has_ext(c"VK_KHR_dedicated_allocation") {
                        push_ext(c"VK_KHR_dedicated_allocation");
                    }
                    if has_ext(c"VK_AMD_buffer_marker") {
                        push_ext(c"VK_AMD_buffer_marker");
                    }
                    if support_anti_lag && q_anti_lag.anti_lag != 0 {
                        push_ext(c"VK_AMD_anti_lag");
                        let leaked = Box::leak(Box::new(VkPhysicalDeviceAntiLagFeaturesAMD {
                            s_type: STYPE_PHYSICAL_DEVICE_ANTI_LAG_FEATURES_AMD,
                            p_next: args.create_info.p_next as *mut c_void,
                            anti_lag: vk::TRUE,
                        }));
                        args.create_info.p_next =
                            (leaked as *mut VkPhysicalDeviceAntiLagFeaturesAMD).cast::<c_void>();
                        extra_features.insert::<AmdAntiLagDeviceEnabled>();
                    }
                });
            }
        }
    }

    /// Builds `RenderCreation` on Windows:
    /// - Uses `RenderCreation::Automatic` (which invokes `RawVulkanInitSettings`) whenever Vulkan is
    ///   included in `chosen_backends`.
    /// - Uses `RenderCreation::manual` when the user explicitly selects DX12 or OpenGL so enabling
    ///   `bevy/raw_vulkan_init` never breaks non-Vulkan graphics API choices.
    pub fn build_render_creation(
        chosen_backends: Backends,
        power_preference: PowerPreference,
    ) -> RenderCreation {
        if chosen_backends.contains(Backends::VULKAN) {
            let mut settings = WgpuSettings {
                backends: Some(chosen_backends),
                power_preference,
                disabled_features: Some(super::unused_diagnostic_features()),
                ..default()
            };
            settings.features |= supported_bc_compression(chosen_backends, power_preference);
            return RenderCreation::Automatic(Box::new(settings));
        }

        let mut options = WgpuSettings {
            backends: Some(chosen_backends),
            power_preference,
            ..default()
        };
        if chosen_backends.contains(Backends::DX12) {
            options.instance_flags =
                (options.instance_flags | wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL).with_env();
        }

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: chosen_backends,
            flags: options.instance_flags,
            memory_budget_thresholds: options.instance_memory_budget_thresholds,
            display: None,
            backend_options: wgpu::BackendOptions {
                gl: wgpu::GlBackendOptions {
                    gles_minor_version: options.gles3_minor_version,
                    fence_behavior: wgpu::GlFenceBehavior::Normal,
                    debug_fns: wgpu::GlDebugFns::Auto,
                },
                dx12: wgpu::Dx12BackendOptions {
                    shader_compiler: options.dx12_shader_compiler.clone(),
                    presentation_system: wgpu::wgt::Dx12SwapchainKind::from_env()
                        .unwrap_or_default(),
                    latency_waitable_object:
                        wgpu::wgt::Dx12UseFrameLatencyWaitableObject::from_env().unwrap_or_default(),
                    force_shader_model: wgpu::ForceShaderModelToken::default(),
                    agility_sdk: None,
                },
                noop: wgpu::NoopBackendOptions::default(),
            },
        });

        let manual_init = async {
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: options.power_preference,
                    compatible_surface: None,
                    force_fallback_adapter: options.force_fallback_adapter,
                    apply_limit_buckets: false,
                })
                .await
                .ok()?;

            let adapter_info = adapter.get_info();
            if (chosen_backends.contains(Backends::VULKAN)
                || chosen_backends.contains(Backends::DX12))
                && !chosen_backends.contains(Backends::GL)
                && adapter
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            {
                options.features |= wgpu::Features::TEXTURE_COMPRESSION_BC;
            }
            let mut features = wgpu::Features::empty();
            let mut limits = options.limits.clone();
            if matches!(options.priority, WgpuSettingsPriority::Functionality) {
                features = adapter.features();
                if adapter_info.device_type == wgpu::DeviceType::DiscreteGpu {
                    features.remove(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
                }
                limits = adapter.limits();
            }
            features |= options.features;
            features.remove(super::unused_diagnostic_features());

            let device_descriptor = wgpu::DeviceDescriptor {
                label: options.device_label.as_ref().map(AsRef::as_ref),
                required_features: features,
                required_limits: limits,
                // SAFETY: Matches Bevy 0.20.1 `initialize_renderer`.
                experimental_features: unsafe { wgpu::ExperimentalFeatures::enabled() },
                memory_hints: options.memory_hints.clone(),
                trace: wgpu::Trace::Off,
            };

            let (device, queue) = adapter.request_device(&device_descriptor).await.ok()?;
            Some((device, queue, adapter_info, adapter))
        };

        if let Some((device, queue, adapter_info, adapter)) = bevy::tasks::block_on(manual_init) {
            info!(
                "Initialized manual non-Vulkan renderer backend: {:?}",
                adapter_info
            );
            RenderCreation::manual(
                RenderDevice::from(device),
                RenderQueue::new(queue),
                RenderAdapterInfo::new(adapter_info),
                RenderAdapter::new(adapter),
                RenderInstance::new(instance),
                AdditionalVulkanFeatures::default(),
            )
        } else {
            warn!(
                "Requested non-Vulkan backend ({:?}) unavailable; falling back to Vulkan.",
                chosen_backends
            );
            let mut settings = WgpuSettings {
                backends: Some(Backends::VULKAN),
                power_preference,
                disabled_features: Some(super::unused_diagnostic_features()),
                ..default()
            };
            settings.features |=
                supported_bc_compression(Backends::VULKAN, power_preference);
            RenderCreation::Automatic(Box::new(settings))
        }
    }

    // -------------------------------------------------------------------------
    // AMD FidelityFX SDK v2.4.0 C ABI (x86_64 Windows ABI verified)
    // -------------------------------------------------------------------------

    type FfxReturnCode = u32;
    type FfxContext = *mut c_void;

    const FFX_API_RETURN_OK: FfxReturnCode = 0;

    const FFX_UPSCALER_VERSION: u32 = 0x0100_1002;
    const FFX_API_QUERY_DESC_TYPE_GET_VERSIONS: u64 = 4;
    const FFX_API_DESC_TYPE_OVERRIDE_VERSION: u64 = 5;
    const FFX_API_QUERY_DESC_TYPE_GET_PROVIDER_VERSION: u64 = 6;
    const FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK: u64 = 0x0100_0003;
    const FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE: u64 = 0x0001_0000;
    const FFX_API_DISPATCH_DESC_TYPE_UPSCALE: u64 = 0x0001_0001;
    const FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTERPHASECOUNT: u64 = 0x0001_0004;
    const FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTEROFFSET: u64 = 0x0001_0005;
    const FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE_VERSION: u64 = 0x0001_000b;

    const FFX_API_RESOURCE_TYPE_TEXTURE2D: u32 = 2;
    const FFX_API_RESOURCE_FLAGS_NONE: u32 = 0;

    const FFX_API_RESOURCE_USAGE_READ_ONLY: u32 = 0;
    const FFX_API_RESOURCE_USAGE_RENDERTARGET: u32 = 1;
    const FFX_API_RESOURCE_USAGE_UAV: u32 = 2;
    const FFX_API_RESOURCE_USAGE_DEPTHTARGET: u32 = 4;
    const FFX_API_RESOURCE_USAGE_STENCILTARGET: u32 = 32;

    const FFX_API_RESOURCE_STATE_UNORDERED_ACCESS: u32 = 2;
    const FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ: u32 = 12;

    const FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE: u32 = 1 << 0;
    const FFX_UPSCALE_ENABLE_DEPTH_INVERTED: u32 = 1 << 3;
    const FFX_UPSCALE_ENABLE_DEPTH_INFINITE: u32 = 1 << 4;
    const FFX_UPSCALE_ENABLE_AUTO_EXPOSURE: u32 = 1 << 5;
    const FFX_UPSCALE_ENABLE_DYNAMIC_RESOLUTION: u32 = 1 << 6;

    // FfxApiSurfaceFormat (verified against ffx_api_types.h v2.4.0)
    const FFX_SURFACE_FORMAT_UNKNOWN: u32 = 0;
    const FFX_SURFACE_FORMAT_R32G32B32A32_UINT: u32 = 2;
    const FFX_SURFACE_FORMAT_R32G32B32A32_FLOAT: u32 = 3;
    const FFX_SURFACE_FORMAT_R16G16B16A16_FLOAT: u32 = 4;
    const FFX_SURFACE_FORMAT_R32G32B32_FLOAT: u32 = 5;
    const FFX_SURFACE_FORMAT_R32G32_FLOAT: u32 = 6;
    const FFX_SURFACE_FORMAT_R8_UINT: u32 = 7;
    const FFX_SURFACE_FORMAT_R32_UINT: u32 = 8;
    const FFX_SURFACE_FORMAT_R8G8B8A8_UNORM: u32 = 10;
    const FFX_SURFACE_FORMAT_R8G8B8A8_SNORM: u32 = 11;
    const FFX_SURFACE_FORMAT_R8G8B8A8_SRGB: u32 = 12;
    const FFX_SURFACE_FORMAT_B8G8R8A8_UNORM: u32 = 14;
    const FFX_SURFACE_FORMAT_B8G8R8A8_SRGB: u32 = 15;
    const FFX_SURFACE_FORMAT_R11G11B10_FLOAT: u32 = 16;
    const FFX_SURFACE_FORMAT_R10G10B10A2_UNORM: u32 = 17;
    const FFX_SURFACE_FORMAT_R16G16_FLOAT: u32 = 18;
    const FFX_SURFACE_FORMAT_R16G16_UINT: u32 = 19;
    const FFX_SURFACE_FORMAT_R16G16_SINT: u32 = 20;
    const FFX_SURFACE_FORMAT_R16_FLOAT: u32 = 21;
    const FFX_SURFACE_FORMAT_R16_UINT: u32 = 22;
    const FFX_SURFACE_FORMAT_R16_UNORM: u32 = 23;
    const FFX_SURFACE_FORMAT_R16_SNORM: u32 = 24;
    const FFX_SURFACE_FORMAT_R8_UNORM: u32 = 25;
    const FFX_SURFACE_FORMAT_R8G8_UNORM: u32 = 26;
    const FFX_SURFACE_FORMAT_R8G8_UINT: u32 = 27;
    const FFX_SURFACE_FORMAT_R32_FLOAT: u32 = 28;
    const FFX_SURFACE_FORMAT_R9G9B9E5_SHAREDEXP: u32 = 29;
    const FFX_SURFACE_FORMAT_R32G32_UINT: u32 = 38;

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct FfxApiHeader {
        type_: u64,
        p_next: *mut FfxApiHeader,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    #[allow(dead_code)]
    struct FfxApiDimensions2D {
        width: u32,
        height: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    #[allow(dead_code)]
    struct FfxApiFloatCoords2D {
        x: f32,
        y: f32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    #[allow(dead_code)]
    struct FfxApiResourceDescription {
        type_: u32,
        format: u32,
        width: u32,
        height: u32,
        depth: u32,
        mip_count: u32,
        flags: u32,
        usage: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct FfxApiResource {
        resource: *mut c_void,
        description: FfxApiResourceDescription,
        state: u32,
    }

    impl Default for FfxApiResource {
        fn default() -> Self {
            Self {
                resource: ptr::null_mut(),
                description: FfxApiResourceDescription::default(),
                state: FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
            }
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct VkDeviceContext {
        vk_device: vk::Device,
        vk_physical_device: vk::PhysicalDevice,
        vk_device_proc_addr: vk::PFN_vkGetDeviceProcAddr,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct FfxCreateBackendVkDesc {
        header: FfxApiHeader,
        device_context: VkDeviceContext,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct FfxQueryDescGetVersions {
        header: FfxApiHeader,
        create_desc_type: u64,
        device: *mut c_void,
        output_count: *mut u64,
        version_ids: *mut u64,
        version_names: *mut *const c_char,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct FfxQueryGetProviderVersion {
        header: FfxApiHeader,
        version_id: u64,
        version_name: *const c_char,
    }

    type FfxApiMessageFp = unsafe extern "C" fn(type_: u32, message: *const u16);

    #[repr(C)]
    #[allow(dead_code)]
    struct FfxCreateContextDescUpscale {
        header: FfxApiHeader,
        flags: u32,
        max_render_size: FfxApiDimensions2D,
        max_upscale_size: FfxApiDimensions2D,
        fp_message: Option<FfxApiMessageFp>,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct FfxCreateContextDescUpscaleVersion {
        header: FfxApiHeader,
        version: u32,
    }

    #[repr(C)]
    struct FfxOverrideVersion {
        header: FfxApiHeader,
        version_id: u64,
    }
    const _: () = assert!(std::mem::size_of::<FfxOverrideVersion>() == 24);

    #[repr(C)]
    #[allow(dead_code)]
    struct FfxDispatchDescUpscale {
        header: FfxApiHeader,
        command_list: *mut c_void,
        color: FfxApiResource,
        depth: FfxApiResource,
        motion_vectors: FfxApiResource,
        exposure: FfxApiResource,
        reactive: FfxApiResource,
        transparency_and_composition: FfxApiResource,
        output: FfxApiResource,
        jitter_offset: FfxApiFloatCoords2D,
        motion_vector_scale: FfxApiFloatCoords2D,
        render_size: FfxApiDimensions2D,
        upscale_size: FfxApiDimensions2D,
        enable_sharpening: bool,
        sharpness: f32,
        frame_time_delta: f32,
        pre_exposure: f32,
        reset: bool,
        camera_near: f32,
        camera_far: f32,
        camera_fov_angle_vertical: f32,
        view_space_to_meters_factor: f32,
        flags: u32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct FfxQueryDescUpscaleGetJitterPhaseCount {
        header: FfxApiHeader,
        render_width: u32,
        display_width: u32,
        p_out_phase_count: *mut i32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct FfxQueryDescUpscaleGetJitterOffset {
        header: FfxApiHeader,
        index: i32,
        phase_count: i32,
        p_out_x: *mut f32,
        p_out_y: *mut f32,
    }

    // Compile-time ABI layout proofs (verified against g++ -m64 -mms-bitfields on SDK v2.4.0)
    const _: () = assert!(std::mem::size_of::<FfxApiHeader>() == 16);
    const _: () = assert!(std::mem::size_of::<FfxApiResourceDescription>() == 32);
    const _: () = assert!(std::mem::size_of::<FfxApiResource>() == 48);
    const _: () = assert!(std::mem::size_of::<VkDeviceContext>() == 24);
    const _: () = assert!(std::mem::size_of::<FfxCreateBackendVkDesc>() == 40);
    const _: () = assert!(std::mem::size_of::<FfxQueryDescGetVersions>() == 56);
    const _: () = assert!(std::mem::size_of::<FfxQueryGetProviderVersion>() == 32);
    const _: () = assert!(std::mem::size_of::<FfxCreateContextDescUpscale>() == 48);
    const _: () = assert!(std::mem::size_of::<FfxCreateContextDescUpscaleVersion>() == 24);
    const _: () = assert!(std::mem::size_of::<FfxDispatchDescUpscale>() == 432);
    const _: () = assert!(std::mem::size_of::<FfxQueryDescUpscaleGetJitterPhaseCount>() == 32);
    const _: () = assert!(std::mem::size_of::<FfxQueryDescUpscaleGetJitterOffset>() == 40);

    type PfnFfxCreateContext = unsafe extern "C" fn(
        context: *mut FfxContext,
        desc: *mut FfxApiHeader,
        mem_cb: *const c_void,
    ) -> FfxReturnCode;
    type PfnFfxDestroyContext =
        unsafe extern "C" fn(context: *mut FfxContext, mem_cb: *const c_void) -> FfxReturnCode;
    type PfnFfxQuery =
        unsafe extern "C" fn(context: *mut FfxContext, desc: *mut FfxApiHeader) -> FfxReturnCode;
    type PfnFfxDispatch =
        unsafe extern "C" fn(context: *mut FfxContext, desc: *const FfxApiHeader) -> FfxReturnCode;

    struct FfxFunctionTable {
        _lib: WinLibrary,
        create_context: PfnFfxCreateContext,
        destroy_context: PfnFfxDestroyContext,
        query: PfnFfxQuery,
        dispatch: PfnFfxDispatch,
    }

    impl FfxFunctionTable {
        fn try_load_from(dll_path: &Path) -> Option<Self> {
            if !dll_path.is_file() {
                return None;
            }
            // SAFETY: Loads official signed AMD FidelityFX SDK DLL with restricted DLL search flags
            // so `amd_fidelityfx_loader_vk.dll` resolves `amd_fidelityfx_upscaler_vk.dll` from its own directory.
            unsafe {
                let lib = WinLibrary::load_with_flags(
                    dll_path,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                )
                .ok()?;
                let create_context = *lib.get::<PfnFfxCreateContext>(b"ffxCreateContext\0").ok()?;
                let destroy_context = *lib
                    .get::<PfnFfxDestroyContext>(b"ffxDestroyContext\0")
                    .ok()?;
                let query = *lib.get::<PfnFfxQuery>(b"ffxQuery\0").ok()?;
                let dispatch = *lib.get::<PfnFfxDispatch>(b"ffxDispatch\0").ok()?;
                Some(Self {
                    _lib: lib,
                    create_context,
                    destroy_context,
                    query,
                    dispatch,
                })
            }
        }
    }

    fn candidate_dll_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                dirs.push(parent.to_path_buf());
                dirs.push(parent.join("vendor").join("amd_fidelityfx"));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            dirs.push(cwd.join("vendor").join("amd_fidelityfx"));
            dirs.push(cwd);
        }
        dirs.push(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("vendor")
                .join("amd_fidelityfx"),
        );
        dirs
    }

    fn query_supported_versions(
        api: &FfxFunctionTable,
        vk_ctx: &mut VkDeviceContext,
    ) -> Option<Vec<(u64, String)>> {
        unsafe {
            let mut count: u64 = 0;
            let mut query_desc = FfxQueryDescGetVersions {
                header: FfxApiHeader {
                    type_: FFX_API_QUERY_DESC_TYPE_GET_VERSIONS,
                    p_next: ptr::null_mut(),
                },
                create_desc_type: FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE,
                device: (vk_ctx as *mut VkDeviceContext).cast::<c_void>(),
                output_count: &mut count,
                version_ids: ptr::null_mut(),
                version_names: ptr::null_mut(),
            };

            let rc = (api.query)(ptr::null_mut(), &mut query_desc.header);
            if rc != FFX_API_RETURN_OK || count == 0 {
                return None;
            }

            let len = count as usize;
            let mut ids = vec![0u64; len];
            let mut names = vec![ptr::null::<c_char>(); len];
            query_desc.version_ids = ids.as_mut_ptr();
            query_desc.version_names = names.as_mut_ptr();

            let rc = (api.query)(ptr::null_mut(), &mut query_desc.header);
            if rc != FFX_API_RETURN_OK {
                return None;
            }

            let mut out = Vec::with_capacity(len);
            for (id, name_ptr) in ids.into_iter().zip(names.into_iter()).take((count as usize).min(len)) {
                let name = if name_ptr.is_null() {
                    format!("0x{id:016x}")
                } else {
                    CStr::from_ptr(name_ptr).to_string_lossy().into_owned()
                };
                out.push((id, name));
            }
            Some(out)
        }
    }

    fn vk_format_to_ffx_surface_format(fmt: vk::Format) -> u32 {
        match fmt {
            vk::Format::R32G32B32A32_SFLOAT => FFX_SURFACE_FORMAT_R32G32B32A32_FLOAT,
            vk::Format::R32G32B32_SFLOAT => FFX_SURFACE_FORMAT_R32G32B32_FLOAT,
            vk::Format::R32G32B32A32_UINT => FFX_SURFACE_FORMAT_R32G32B32A32_UINT,
            vk::Format::R16G16B16A16_SFLOAT => FFX_SURFACE_FORMAT_R16G16B16A16_FLOAT,
            vk::Format::R32G32_SFLOAT => FFX_SURFACE_FORMAT_R32G32_FLOAT,
            vk::Format::R32_UINT | vk::Format::D24_UNORM_S8_UINT => FFX_SURFACE_FORMAT_R32_UINT,
            vk::Format::R8G8B8A8_UNORM => FFX_SURFACE_FORMAT_R8G8B8A8_UNORM,
            vk::Format::R8G8B8A8_SNORM => FFX_SURFACE_FORMAT_R8G8B8A8_SNORM,
            vk::Format::R8G8B8A8_SRGB => FFX_SURFACE_FORMAT_R8G8B8A8_SRGB,
            vk::Format::B8G8R8A8_UNORM => FFX_SURFACE_FORMAT_B8G8R8A8_UNORM,
            vk::Format::B8G8R8A8_SRGB => FFX_SURFACE_FORMAT_B8G8R8A8_SRGB,
            vk::Format::B10G11R11_UFLOAT_PACK32 => FFX_SURFACE_FORMAT_R11G11B10_FLOAT,
            vk::Format::A2B10G10R10_UNORM_PACK32 | vk::Format::A2R10G10B10_UNORM_PACK32 => {
                FFX_SURFACE_FORMAT_R10G10B10A2_UNORM
            }
            vk::Format::R16G16_SFLOAT => FFX_SURFACE_FORMAT_R16G16_FLOAT,
            vk::Format::R16G16_UINT => FFX_SURFACE_FORMAT_R16G16_UINT,
            vk::Format::R16G16_SINT => FFX_SURFACE_FORMAT_R16G16_SINT,
            vk::Format::R16_SFLOAT => FFX_SURFACE_FORMAT_R16_FLOAT,
            vk::Format::R16_UINT => FFX_SURFACE_FORMAT_R16_UINT,
            vk::Format::R16_UNORM | vk::Format::D16_UNORM | vk::Format::D16_UNORM_S8_UINT => {
                FFX_SURFACE_FORMAT_R16_UNORM
            }
            vk::Format::R16_SNORM => FFX_SURFACE_FORMAT_R16_SNORM,
            vk::Format::R8_UNORM => FFX_SURFACE_FORMAT_R8_UNORM,
            vk::Format::R8_UINT | vk::Format::S8_UINT => FFX_SURFACE_FORMAT_R8_UINT,
            vk::Format::R8G8_UNORM => FFX_SURFACE_FORMAT_R8G8_UNORM,
            vk::Format::R8G8_UINT => FFX_SURFACE_FORMAT_R8G8_UINT,
            vk::Format::R32_SFLOAT | vk::Format::D32_SFLOAT | vk::Format::D32_SFLOAT_S8_UINT => {
                FFX_SURFACE_FORMAT_R32_FLOAT
            }
            vk::Format::E5B9G9R9_UFLOAT_PACK32 => FFX_SURFACE_FORMAT_R9G9B9E5_SHAREDEXP,
            vk::Format::R32G32_UINT => FFX_SURFACE_FORMAT_R32G32_UINT,
            _ => FFX_SURFACE_FORMAT_UNKNOWN,
        }
    }

    fn is_vk_depth_format(fmt: vk::Format) -> bool {
        matches!(
            fmt,
            vk::Format::D32_SFLOAT
                | vk::Format::D32_SFLOAT_S8_UINT
                | vk::Format::D24_UNORM_S8_UINT
                | vk::Format::D16_UNORM
                | vk::Format::D16_UNORM_S8_UINT
        )
    }

    fn is_vk_stencil_format(fmt: vk::Format) -> bool {
        matches!(
            fmt,
            vk::Format::D32_SFLOAT_S8_UINT
                | vk::Format::D24_UNORM_S8_UINT
                | vk::Format::D16_UNORM_S8_UINT
                | vk::Format::S8_UINT
        )
    }

    fn wgpu_texture_to_ffx_resource(
        texture: &wgpu::Texture,
        adapter: &wgpu::Adapter,
        state: u32,
        additional_usage: u32,
    ) -> Option<FfxApiResource> {
        unsafe {
            let hal_tex = texture.as_hal::<Vulkan>()?;
            let hal_adapter = adapter.as_hal::<Vulkan>()?;
            let vk_image = hal_tex.raw_handle();
            let vk_format = hal_adapter.texture_format_as_raw(texture.format());
            let ffx_format = vk_format_to_ffx_surface_format(vk_format);
            if ffx_format == FFX_SURFACE_FORMAT_UNKNOWN {
                return None;
            }

            let mut usage = FFX_API_RESOURCE_USAGE_READ_ONLY | additional_usage;
            if is_vk_depth_format(vk_format) {
                usage |= FFX_API_RESOURCE_USAGE_DEPTHTARGET;
            }
            if is_vk_stencil_format(vk_format) {
                usage |= FFX_API_RESOURCE_USAGE_STENCILTARGET;
            }
            if texture.usage().contains(TextureUsages::STORAGE_BINDING) {
                usage |= FFX_API_RESOURCE_USAGE_UAV;
            }

            Some(FfxApiResource {
                resource: vk_image.as_raw() as usize as *mut c_void,
                description: FfxApiResourceDescription {
                    type_: FFX_API_RESOURCE_TYPE_TEXTURE2D,
                    format: ffx_format,
                    width: texture.width(),
                    height: texture.height(),
                    depth: texture.depth_or_array_layers(),
                    mip_count: texture.mip_level_count(),
                    flags: FFX_API_RESOURCE_FLAGS_NONE,
                    usage,
                },
                state,
            })
        }
    }

    struct FfxViewContext {
        handle: FfxContext,
        max_render_size: UVec2,
        upscale_size: UVec2,
        active_render_size: UVec2,
        jitter_index: i32,
        last_jitter: Vec2,
        pending_reset: bool,
        warmup_frames: u8,
        provider_name: String,
        /// Wersja providera, o którą prosiliśmy przy tworzeniu kontekstu.
        provider: super::super::fsr_context_policy::ProviderSelection,
    }

    struct FfxRuntimeInner {
        failed_views: EntityHashMap<(UVec2, UVec2, u64)>,
        views: EntityHashMap<FfxViewContext>,
        vk_ctx: VkDeviceContext,
        api: FfxFunctionTable,
        wgpu_device: wgpu::Device,
        /// Wersje providera (id, nazwa) zapytane z runtime przy starcie.
        versions: Vec<(u64, String)>,
    }

    // SAFETY: Access to `FfxRuntimeInner` is serialized through `Mutex<FfxRuntimeInner>`.
    unsafe impl Send for FfxRuntimeInner {}
    unsafe impl Sync for FfxRuntimeInner {}

    impl FfxRuntimeInner {
        /// Drains all in-flight `wgpu` submissions under `wgpu-core`'s internal queue lock before
        /// waiting for Vulkan device idle, upholding `VUID-vkDeviceWaitIdle-device-06448`.
        fn wait_gpu_idle(&self, reason: &'static str) {
            let _cpu_span = crate::cpu_profile::span("wait_gpu_idle");
            let started = crate::cpu_profile::enabled().then(std::time::Instant::now);
            let poll_result = self.wgpu_device.poll(wgpu::PollType::wait_indefinitely());
            let poll_ms = started.map(|t| t.elapsed().as_secs_f64() * 1000.0);
            unsafe {
                if let Some(hal_dev) = self.wgpu_device.as_hal::<Vulkan>() {
                    let _ = hal_dev.raw_device().device_wait_idle();
                }
            }
            if let Some(started) = started {
                crate::cpu_profile::write_line(&format!(
                    "[ffx-wait] reason={reason} total_ms={:.3} wgpu_poll_ms={:.3} poll_ok={}",
                    started.elapsed().as_secs_f64() * 1000.0, poll_ms.unwrap_or(0.0), poll_result.is_ok()
                ));
            }
        }

        fn destroy_view_context(&mut self, mut ctx: FfxViewContext) {
            if !ctx.handle.is_null() {
                self.wait_gpu_idle("destroy_context");
                unsafe {
                    let _ = (self.api.destroy_context)(&mut ctx.handle, ptr::null());
                }
            }
        }

        #[allow(unused_assignments)]
        fn create_view_context(
            &mut self,
            active_render_size: UVec2,
            upscale_size: UVec2,
            quiet: bool,
            requested_version: u64,
        ) -> Option<FfxViewContext> {
            // No silent substitution of an unavailable provider. Zero is our
            // unresolved request sentinel, never forwarded to the SDK.
            if requested_version == 0 { return None; }
            self.wait_gpu_idle("create_context");
            let max_render_size = upscale_size;
            unsafe {
                let mut override_desc = FfxOverrideVersion {
                    header: FfxApiHeader {
                        type_: FFX_API_DESC_TYPE_OVERRIDE_VERSION,
                        p_next: ptr::null_mut(),
                    },
                    version_id: requested_version,
                };
                let mut version_desc = FfxCreateContextDescUpscaleVersion {
                    header: FfxApiHeader {
                        type_: FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE_VERSION,
                        p_next: &mut override_desc.header,
                    },
                    // API compatibility version, NOT an opaque provider ID.
                    version: FFX_UPSCALER_VERSION,
                };

                let mut backend_desc = FfxCreateBackendVkDesc {
                    header: FfxApiHeader {
                        type_: FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK,
                        p_next: &mut version_desc.header,
                    },
                    device_context: self.vk_ctx,
                };

                let mut create_desc = FfxCreateContextDescUpscale {
                    header: FfxApiHeader {
                        type_: FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE,
                        p_next: &mut backend_desc.header,
                    },
                    flags: FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE
                        | FFX_UPSCALE_ENABLE_DEPTH_INVERTED
                        | FFX_UPSCALE_ENABLE_DEPTH_INFINITE
                        | FFX_UPSCALE_ENABLE_AUTO_EXPOSURE
                        | FFX_UPSCALE_ENABLE_DYNAMIC_RESOLUTION,
                    max_render_size: FfxApiDimensions2D {
                        width: max_render_size.x.max(2),
                        height: max_render_size.y.max(2),
                    },
                    max_upscale_size: FfxApiDimensions2D {
                        width: upscale_size.x.max(2),
                        height: upscale_size.y.max(2),
                    },
                    fp_message: None,
                };

                let mut handle: FfxContext = ptr::null_mut();
                let rc =
                    (self.api.create_context)(&mut handle, &mut create_desc.header, ptr::null());
                if rc != FFX_API_RETURN_OK || handle.is_null() {
                    warn!(
                        "PalmBeachFSR: ffxCreateContext failed with return code 0x{rc:08x} for {:?} -> {:?}",
                        active_render_size, upscale_size
                    );
                    return None;
                }

                let mut provider_query = FfxQueryGetProviderVersion {
                    header: FfxApiHeader {
                        type_: FFX_API_QUERY_DESC_TYPE_GET_PROVIDER_VERSION,
                        p_next: ptr::null_mut(),
                    },
                    version_id: 0,
                    version_name: ptr::null(),
                };
                let provider_name = if (self.api.query)(&mut handle, &mut provider_query.header)
                    == FFX_API_RETURN_OK
                    && !provider_query.version_name.is_null()
                {
                    CStr::from_ptr(provider_query.version_name)
                        .to_string_lossy()
                        .into_owned()
                } else {
                    String::from("FSR SDK")
                };

                let used_version = provider_query.version_id;
                if used_version != requested_version {
                    warn!("PalmBeachFSR provider verification failed: requested=0x{requested_version:016x}, actual=0x{used_version:016x}; using spatial fallback");
                    let _ = (self.api.destroy_context)(&mut handle, ptr::null());
                    return None;
                }
                if !quiet {
                    info!(
                        "PalmBeachFSR created AMD FidelityFX Upscaler context '{}' (render {}x{}, max/output {}x{})",
                        provider_name,
                        active_render_size.x,
                        active_render_size.y,
                        upscale_size.x,
                        upscale_size.y
                    );
                }

                crate::cpu_profile::write_line(&format!(
                    "[ffx-context] created requested=0x{requested_version:08x} actual=0x{used_version:08x} provider={provider_name} render={active_render_size:?} output={upscale_size:?}"
                ));
                Some(FfxViewContext {
                    handle,
                    max_render_size,
                    upscale_size,
                    active_render_size,
                    jitter_index: 0,
                    last_jitter: Vec2::ZERO,
                    pending_reset: true,
                    warmup_frames: PREPASS_WARMUP_FRAMES,
                    provider_name,
                    provider: super::super::fsr_context_policy::ProviderSelection::new(requested_version, used_version),
                })
            }
        }

        /// Pre-compiles all FSR 4.1.2 / 3.1.6 preset compute pipelines into the Vulkan driver's
        /// pipeline cache at engine startup (before any swapchain image is acquired) so enabling
        /// or cycling FSR modes in Video Settings never freezes the live window.
        fn prewarm_presets(
            &mut self,
            render_queue: &RenderQueue,
            render_adapter: &RenderAdapter,
            provider_label: &str,
        ) {
            const PREWARM_DIM: u32 = 256;
            const PRESET_SCALES: [f32; 4] = [0.77, 0.67, 0.59, 0.50];

            let t0 = Instant::now();
            let extent = wgpu::Extent3d {
                width: PREWARM_DIM,
                height: PREWARM_DIM,
                depth_or_array_layers: 1,
            };

            let color_tex = self.wgpu_device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ffx_prewarm_color"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let depth_tex = self.wgpu_device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ffx_prewarm_depth"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let mv_tex = self.wgpu_device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ffx_prewarm_mv"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rg16Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let out_tex = self.wgpu_device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ffx_prewarm_out"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });

            let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let mv_view = mv_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());

            let mut init_enc =
                self.wgpu_device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("ffx_prewarm_init_encoder"),
                    });
            {
                let _pass = init_enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ffx_prewarm_clear"),
                    color_attachments: &[
                        Some(wgpu::RenderPassColorAttachment {
                            view: &color_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                        Some(wgpu::RenderPassColorAttachment {
                            view: &mv_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                        Some(wgpu::RenderPassColorAttachment {
                            view: &out_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                    ],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            }
            init_enc.transition_resources(
                std::iter::empty(),
                [
                    wgpu::TextureTransition {
                        texture: &color_tex,
                        selector: None,
                        state: wgpu::TextureUses::RESOURCE,
                    },
                    wgpu::TextureTransition {
                        texture: &depth_tex,
                        selector: None,
                        state: wgpu::TextureUses::RESOURCE,
                    },
                    wgpu::TextureTransition {
                        texture: &mv_tex,
                        selector: None,
                        state: wgpu::TextureUses::RESOURCE,
                    },
                    wgpu::TextureTransition {
                        texture: &out_tex,
                        selector: None,
                        state: wgpu::TextureUses::STORAGE_READ_WRITE,
                    },
                ]
                .into_iter(),
            );
            render_queue.submit([init_enc.finish()]);
            self.wait_gpu_idle("prewarm_upload");

            let upscale_size = UVec2::splat(PREWARM_DIM);
            let initial_render = UVec2::splat(198);
            let Some(mut temp_ctx) =
                self.create_view_context(initial_render, upscale_size, true, self.versions.first().map_or(0, |(id, _)| *id))
            else {
                return;
            };

            let wgpu_adapter: &wgpu::Adapter = render_adapter;
            let (Some(color_res), Some(depth_res), Some(mv_res), Some(output_res)) = (
                wgpu_texture_to_ffx_resource(
                    &color_tex,
                    wgpu_adapter,
                    FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
                    FFX_API_RESOURCE_USAGE_RENDERTARGET,
                ),
                wgpu_texture_to_ffx_resource(
                    &depth_tex,
                    wgpu_adapter,
                    FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
                    FFX_API_RESOURCE_USAGE_READ_ONLY,
                ),
                wgpu_texture_to_ffx_resource(
                    &mv_tex,
                    wgpu_adapter,
                    FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
                    FFX_API_RESOURCE_USAGE_RENDERTARGET,
                ),
                wgpu_texture_to_ffx_resource(
                    &out_tex,
                    wgpu_adapter,
                    FFX_API_RESOURCE_STATE_UNORDERED_ACCESS,
                    FFX_API_RESOURCE_USAGE_UAV | FFX_API_RESOURCE_USAGE_RENDERTARGET,
                ),
            ) else {
                self.destroy_view_context(temp_ctx);
                return;
            };

            let dispatch_fn = self.api.dispatch;
            for scale in PRESET_SCALES {
                let rdim =
                    (((PREWARM_DIM as f32 * scale).round() as u32) & !1).clamp(64, PREWARM_DIM);
                let mut enc =
                    self.wgpu_device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("ffx_prewarm_dispatch"),
                        });
                unsafe {
                    enc.as_hal_mut::<Vulkan, _, _>(|hal_encoder| {
                        let Some(hal_encoder) = hal_encoder else {
                            return;
                        };
                        let raw_cmd = hal_encoder.raw_handle();
                        let dispatch_desc = FfxDispatchDescUpscale {
                            header: FfxApiHeader {
                                type_: FFX_API_DISPATCH_DESC_TYPE_UPSCALE,
                                p_next: ptr::null_mut(),
                            },
                            command_list: raw_cmd.as_raw() as usize as *mut c_void,
                            color: color_res,
                            depth: depth_res,
                            motion_vectors: mv_res,
                            exposure: FfxApiResource::default(),
                            reactive: FfxApiResource::default(),
                            transparency_and_composition: FfxApiResource::default(),
                            output: output_res,
                            jitter_offset: FfxApiFloatCoords2D::default(),
                            motion_vector_scale: FfxApiFloatCoords2D {
                                x: -(rdim as f32),
                                y: -(rdim as f32),
                            },
                            render_size: FfxApiDimensions2D {
                                width: rdim,
                                height: rdim,
                            },
                            upscale_size: FfxApiDimensions2D {
                                width: PREWARM_DIM,
                                height: PREWARM_DIM,
                            },
                            enable_sharpening: true,
                            sharpness: 0.45,
                            frame_time_delta: 16.667,
                            pre_exposure: 1.0,
                            reset: true,
                            camera_near: 0.1,
                            camera_far: f32::MAX,
                            camera_fov_angle_vertical: 1.0,
                            view_space_to_meters_factor: 1.0,
                            flags: 0,
                        };
                        let _ = (dispatch_fn)(&mut temp_ctx.handle, &dispatch_desc.header);
                    });
                }
                render_queue.submit([enc.finish()]);
                // Drain between presets so FSR 4's internal DestroyModel/CreateModel never
                // touches pipelines or upload buffers still in flight on the GPU.
                self.wait_gpu_idle("prewarm_preset");
            }

            self.destroy_view_context(temp_ctx);
            info!(
                "PalmBeachFSR pre-warmed {} pipelines across 4 quality presets in {:.0} ms",
                provider_label,
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    impl Drop for FfxRuntimeInner {
        fn drop(&mut self) {
            if !self.views.is_empty() {
                self.wait_gpu_idle("runtime_drop");
                for (_entity, mut view_ctx) in self.views.drain() {
                    if !view_ctx.handle.is_null() {
                        unsafe {
                            let _ = (self.api.destroy_context)(&mut view_ctx.handle, ptr::null());
                        }
                    }
                }
            }
        }
    }

    /// Render-world resource driving AMD FidelityFX SDK v2.4.0 on Vulkan.
    #[derive(Resource, Clone)]
    pub struct FfxVulkanRuntime {
        inner: Arc<Mutex<FfxRuntimeInner>>,
    }

    pub struct FfxDispatchInputs<'a> {
        pub entity: Entity,
        pub color_texture: &'a wgpu::Texture,
        pub depth_texture: &'a wgpu::Texture,
        pub motion_vectors_texture: &'a wgpu::Texture,
        pub output_texture: &'a wgpu::Texture,
        pub render_size: UVec2,
        pub upscale_size: UVec2,
        pub sharpness: f32,
        pub frame_time_delta_ms: f32,
        pub camera_near: f32,
        pub camera_far: f32,
        pub camera_fov_vertical: f32,
        pub force_reset: bool,
    }

    impl FfxVulkanRuntime {
        /// Probes the Vulkan device, loads AMD FidelityFX SDK v2.4.0 DLLs, and pre-warms all
        /// quality preset shaders into the Vulkan driver cache before the window loop starts.
        pub fn try_init(
            render_device: &RenderDevice,
            render_queue: &RenderQueue,
            render_adapter: &RenderAdapter,
            adapter_info: &RenderAdapterInfo,
        ) -> Option<(Self, String)> {
            if std::env::var("PBC_DISABLE_FFX").as_deref() == Ok("1") {
                info!("PalmBeachFSR: SDK initialization disabled by PBC_DISABLE_FFX; spatial fallback only");
                crate::cpu_profile::write_line("[ffx-context] SDK disabled by PBC_DISABLE_FFX=1 (no SDK prewarm/contexts/dispatch)");
                return None;
            }
            if adapter_info.backend != wgpu::Backend::Vulkan {
                return None;
            }

            let wgpu_device = render_device.wgpu_device().clone();
            let mut vk_ctx = unsafe {
                let hal_dev = wgpu_device.as_hal::<Vulkan>()?;
                let raw_instance = hal_dev.shared_instance().raw_instance();
                VkDeviceContext {
                    vk_device: hal_dev.raw_device().handle(),
                    vk_physical_device: hal_dev.raw_physical_device(),
                    vk_device_proc_addr: raw_instance.fp_v1_0().get_device_proc_addr,
                }
            };

            let dll_names = [
                "amd_fidelityfx_loader_vk.dll",
                "amd_fidelityfx_upscaler_vk.dll",
            ];

            let mut loaded: Option<(FfxFunctionTable, Vec<(u64, String)>, PathBuf)> = None;
            'search: for dir in candidate_dll_dirs() {
                for dll_name in dll_names {
                    let path = dir.join(dll_name);
                    if let Some(api) = FfxFunctionTable::try_load_from(&path) {
                        if let Some(versions) = query_supported_versions(&api, &mut vk_ctx) {
                            loaded = Some((api, versions, path));
                            break 'search;
                        }
                    }
                }
            }

            let (api, versions, loaded_path) = loaded?;
            let default_version = versions
                .first()
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| String::from("4.1.2"));
            let all_names: Vec<&str> = versions.iter().map(|(_, n)| n.as_str()).collect();
            let label = format!("AMD FSR {default_version} (VK)");

            info!(
                "PalmBeachFSR loaded '{}' on '{}' — default provider: {} (available: {:?})",
                loaded_path.display(),
                adapter_info.name,
                label,
                all_names
            );

            let mut inner = FfxRuntimeInner {
                views: EntityHashMap::default(),
                failed_views: EntityHashMap::default(),
                vk_ctx,
                api,
                wgpu_device,
                versions,
            };
            inner.prewarm_presets(render_queue, render_adapter, &label);

            let runtime = Self {
                inner: Arc::new(Mutex::new(inner)),
            };
            Some((runtime, label))
        }

        /// Resolve an available provider without truncating its opaque 64-bit ID.
        /// Zero means unavailable; creation is suppressed and spatial fallback is used.
        pub fn resolve_version_id(&self, name: Option<&str>) -> u64 {
            let Ok(guard) = self.inner.lock() else { return 0; };
            name.and_then(|name| super::super::fsr_context_policy::resolve_provider(&guard.versions, name))
                .unwrap_or(0)
        }

        /// Synchronizes `FfxViewContext`s from a single-threaded `ExtractSchedule` exclusive
        /// system when no other render systems or GPU queues are active.
        ///
        /// - Reuses a single dynamic-resolution `ffxContext` per camera across all quality presets
        ///   (`UltraQuality`, `Quality`, `Balanced`, `Performance`) and across `Off <-> On` toggles.
        /// - Drains `wgpu` + Vulkan queues cleanly whenever output resolution changes or the preset
        ///   render scale changes (preventing FSR 4's internal `CreateModel`/`DestroyModel` from
        ///   destroying in-flight pipelines or overwriting weight upload buffers).
        pub fn sync_views(
            &self,
            desired_views: &[(Entity, UVec2, UVec2, u64)],
            live_cameras: &EntityHashSet,
        ) {
            let _cpu_span = crate::cpu_profile::span("sync_views");
            let lock_span = crate::cpu_profile::span("ffx.sync_lock_wait");
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            drop(lock_span);

            // Destroy contexts only for despawned camera entities; keep contexts warm when FSR is
            // toggled Off so re-enabling FSR is instant and zero-allocation.
            let despawned: Vec<Entity> = guard
                .views
                .keys()
                .copied()
                .filter(|entity| !live_cameras.contains(entity))
                .collect();
            for entity in despawned {
                if let Some(ctx) = guard.views.remove(&entity) {
                    guard.destroy_view_context(ctx);
                }
            }

            for (entity, ctx) in guard.views.iter_mut() {
                let is_active = desired_views.iter().any(|(e, _, _, _)| e == entity);
                if !is_active {
                    ctx.warmup_frames = PREPASS_WARMUP_FRAMES;
                    ctx.pending_reset = true;
                    ctx.jitter_index = 0;
                    ctx.last_jitter = Vec2::ZERO;
                }
            }

            guard.failed_views.retain(|entity, _| desired_views.iter().any(|(e, _, _, _)| e == entity));
            for &(entity, render_size, upscale_size, wanted_version) in desired_views {
                let request = (render_size, upscale_size, wanted_version);
                if guard.failed_views.get(&entity) == Some(&request) {
                    continue; // No per-frame queue drain / driver initialization retry.
                }
                enum Action {
                    None,
                    PresetChanged,
                    Recreate,
                }

                let action = match guard.views.get(&entity) {
                    None => Action::Recreate,
                    Some(existing)
                        if existing.upscale_size != upscale_size
                            || render_size.x > existing.max_render_size.x
                            || render_size.y > existing.max_render_size.y =>
                    {
                        Action::Recreate
                    }
                    // Zmiana wersji FSR (2.3.4 / 3.1.6 / 4.1.2) = nowy kontekst providera.
                    Some(existing) if existing.provider.request_changed(wanted_version) => {
                        Action::Recreate
                    }
                    Some(existing) if existing.active_render_size != render_size => {
                        Action::PresetChanged
                    }
                    Some(_) => Action::None,
                };

                match action {
                    Action::None => {}
                    Action::PresetChanged => {
                        // Drain in-flight GPU work before FSR 4 switches internal preset models.
                        guard.wait_gpu_idle("preset_changed");
                        if let Some(existing) = guard.views.get_mut(&entity) {
                            existing.active_render_size = render_size;
                            existing.pending_reset = true;
                            existing.jitter_index = 0;
                            existing.last_jitter = Vec2::ZERO;
                        }
                    }
                    Action::Recreate => {
                        if let Some(old_ctx) = guard.views.remove(&entity) {
                            guard.destroy_view_context(old_ctx);
                        }
                        if let Some(new_ctx) = guard.create_view_context(
                            render_size,
                            upscale_size,
                            false,
                            wanted_version,
                        ) {
                            guard.views.insert(entity, new_ctx);
                            guard.failed_views.remove(&entity);
                        } else {
                            guard.failed_views.insert(entity, request);
                            crate::cpu_profile::write_line(&format!(
                                "[ffx-context] create failed; cached until request changes or FSR toggles off/on: entity={entity:?} request={request:?}"
                            ));
                        }
                    }
                }
            }
        }

        /// Provider queried from this camera's context, not the DLL default.
        pub fn view_provider_name(&self, entity: Entity) -> Option<String> {
            let guard = self.inner.lock().ok()?;
            guard.views.get(&entity).map(|view| view.provider_name.clone())
        }

        /// Queries Halton subpixel jitter `(jitter_pixels, active_provider_name)` for the current
        /// frame. Never allocates or destroys Vulkan contexts on parallel worker threads.
        pub fn prepare_view_jitter(
            &self,
            entity: Entity,
            render_size: UVec2,
            upscale_size: UVec2,
        ) -> Option<(Vec2, String)> {
            let mut guard = self.inner.lock().ok()?;
            let query_fn = guard.api.query;
            let view_ctx = guard.views.get_mut(&entity)?;

            if view_ctx.upscale_size != upscale_size {
                view_ctx.last_jitter = Vec2::ZERO;
                return Some((Vec2::ZERO, view_ctx.provider_name.clone()));
            }

            if view_ctx.warmup_frames > 0 {
                view_ctx.last_jitter = Vec2::ZERO;
                return Some((Vec2::ZERO, view_ctx.provider_name.clone()));
            }

            view_ctx.jitter_index = view_ctx.jitter_index.wrapping_add(1);

            let mut phase_count: i32 = 8;
            let mut phase_desc = FfxQueryDescUpscaleGetJitterPhaseCount {
                header: FfxApiHeader {
                    type_: FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTERPHASECOUNT,
                    p_next: ptr::null_mut(),
                },
                render_width: render_size.x.max(1),
                display_width: upscale_size.x.max(1),
                p_out_phase_count: &mut phase_count,
            };

            let mut jx: f32 = 0.0;
            let mut jy: f32 = 0.0;
            unsafe {
                let _ = (query_fn)(&mut view_ctx.handle, &mut phase_desc.header);
                let mut offset_desc = FfxQueryDescUpscaleGetJitterOffset {
                    header: FfxApiHeader {
                        type_: FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTEROFFSET,
                        p_next: ptr::null_mut(),
                    },
                    index: view_ctx.jitter_index,
                    phase_count: phase_count.max(1),
                    p_out_x: &mut jx,
                    p_out_y: &mut jy,
                };
                let _ = (query_fn)(&mut view_ctx.handle, &mut offset_desc.header);
            }

            let jitter = Vec2::new(jx, jy);
            view_ctx.last_jitter = jitter;
            Some((jitter, view_ctx.provider_name.clone()))
        }

        /// Checks whether `entity` has a warm, matching `ffxContext` ready to dispatch on this
        /// frame. During `PREPASS_WARMUP_FRAMES` after enabling FSR (or resizing), this decrements
        /// the warm-up counter and returns `false` before `ViewTarget::post_process_write()` is
        /// invoked so the caller can cleanly run spatial EASU+RCAS (or keep the main target intact
        /// if the spatial shader is still compiling).
        pub fn begin_frame_dispatch(
            &self,
            entity: Entity,
            render_size: UVec2,
            upscale_size: UVec2,
        ) -> bool {
            let Ok(mut guard) = self.inner.lock() else {
                return false;
            };
            let Some(view_ctx) = guard.views.get_mut(&entity) else {
                return false;
            };
            if view_ctx.handle.is_null()
                || view_ctx.upscale_size != upscale_size
                || render_size.x > view_ctx.max_render_size.x
                || render_size.y > view_ctx.max_render_size.y
                || view_ctx.active_render_size != render_size
            {
                return false;
            }
            if view_ctx.warmup_frames > 0 {
                view_ctx.warmup_frames -= 1;
                view_ctx.pending_reset = true;
                return false;
            }
            true
        }

        /// Records `wgpu` resource transitions and dispatches AMD FSR 4.1.2 / 3.1.6 into a
        /// dedicated Vulkan command buffer submitted via `RenderContext::add_command_buffer`.
        /// Returns `false` if any resource invariant isn't met, allowing the caller to fall back
        /// to spatial EASU+RCAS on the same `PostProcessWrite`.
        pub fn dispatch_upscale(
            &self,
            render_context: &mut RenderContext,
            render_adapter: &RenderAdapter,
            inputs: FfxDispatchInputs<'_>,
        ) -> bool {
            let _cpu_span = crate::cpu_profile::span("dispatch_upscale");
            if !inputs
                .output_texture
                .usage()
                .contains(TextureUsages::STORAGE_BINDING)
            {
                return false;
            }
            if inputs.color_texture.width() < inputs.render_size.x
                || inputs.color_texture.height() < inputs.render_size.y
                || inputs.depth_texture.width() < inputs.render_size.x
                || inputs.depth_texture.height() < inputs.render_size.y
                || inputs.motion_vectors_texture.width() < inputs.render_size.x
                || inputs.motion_vectors_texture.height() < inputs.render_size.y
                || inputs.output_texture.width() != inputs.upscale_size.x
                || inputs.output_texture.height() != inputs.upscale_size.y
            {
                return false;
            }

            let lock_span = crate::cpu_profile::span("ffx.dispatch_lock_wait");
            let Ok(mut guard) = self.inner.lock() else {
                return false;
            };
            drop(lock_span);

            let wgpu_adapter: &wgpu::Adapter = render_adapter;
            let Some(color_res) = wgpu_texture_to_ffx_resource(
                inputs.color_texture,
                wgpu_adapter,
                FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
                FFX_API_RESOURCE_USAGE_RENDERTARGET,
            ) else {
                return false;
            };
            let Some(depth_res) = wgpu_texture_to_ffx_resource(
                inputs.depth_texture,
                wgpu_adapter,
                FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
                FFX_API_RESOURCE_USAGE_READ_ONLY,
            ) else {
                return false;
            };
            let Some(mv_res) = wgpu_texture_to_ffx_resource(
                inputs.motion_vectors_texture,
                wgpu_adapter,
                FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
                FFX_API_RESOURCE_USAGE_RENDERTARGET,
            ) else {
                return false;
            };
            let Some(output_res) = wgpu_texture_to_ffx_resource(
                inputs.output_texture,
                wgpu_adapter,
                FFX_API_RESOURCE_STATE_UNORDERED_ACCESS,
                FFX_API_RESOURCE_USAGE_UAV | FFX_API_RESOURCE_USAGE_RENDERTARGET,
            ) else {
                return false;
            };

            let dispatch_fn = guard.api.dispatch;
            let wgpu_device = guard.wgpu_device.clone();

            let Some(view_ctx) = guard.views.get_mut(&inputs.entity) else {
                return false;
            };
            if view_ctx.handle.is_null()
                || view_ctx.upscale_size != inputs.upscale_size
                || inputs.render_size.x > view_ctx.max_render_size.x
                || inputs.render_size.y > view_ctx.max_render_size.y
                || view_ctx.active_render_size != inputs.render_size
            {
                return false;
            }

            let jitter = view_ctx.last_jitter;
            let reset = view_ctx.pending_reset || inputs.force_reset;

            // Transition wgpu tracked textures to the exact layouts FFX expects & restores:
            // inputs -> SHADER_READ_ONLY_OPTIMAL (TextureUses::RESOURCE)
            // output -> GENERAL (TextureUses::STORAGE_READ_WRITE)
            render_context.command_encoder().transition_resources(
                std::iter::empty(),
                [
                    wgpu::TextureTransition {
                        texture: inputs.color_texture,
                        selector: None,
                        state: wgpu::TextureUses::RESOURCE,
                    },
                    wgpu::TextureTransition {
                        texture: inputs.depth_texture,
                        selector: None,
                        state: wgpu::TextureUses::RESOURCE,
                    },
                    wgpu::TextureTransition {
                        texture: inputs.motion_vectors_texture,
                        selector: None,
                        state: wgpu::TextureUses::RESOURCE,
                    },
                    wgpu::TextureTransition {
                        texture: inputs.output_texture,
                        selector: None,
                        state: wgpu::TextureUses::STORAGE_READ_WRITE,
                    },
                ]
                .into_iter(),
            );

            let mut ffx_encoder =
                wgpu_device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("palmbeach_ffx_upscale"),
                });

            // RAW-ONLY encoder: wgpu 30 forbids mixing encoding APIs on one
            // encoder. Do not add wgpu timestamps, passes, copies or diagnostic
            // spans here, including before/after as_hal_mut. Resource transitions
            // above belong to RenderContext's separate, wgpu-only encoder.
            let mut dispatch_ok = false;
            unsafe {
                ffx_encoder.as_hal_mut::<Vulkan, _, _>(|hal_encoder| {
                    let Some(hal_encoder) = hal_encoder else {
                        return;
                    };
                    let raw_cmd = hal_encoder.raw_handle();

                    let dispatch_desc = FfxDispatchDescUpscale {
                        header: FfxApiHeader {
                            type_: FFX_API_DISPATCH_DESC_TYPE_UPSCALE,
                            p_next: ptr::null_mut(),
                        },
                        command_list: raw_cmd.as_raw() as usize as *mut c_void,
                        color: color_res,
                        depth: depth_res,
                        motion_vectors: mv_res,
                        exposure: FfxApiResource::default(),
                        reactive: FfxApiResource::default(),
                        transparency_and_composition: FfxApiResource::default(),
                        output: output_res,
                        jitter_offset: FfxApiFloatCoords2D {
                            x: -jitter.x,
                            y: -jitter.y,
                        },
                        motion_vector_scale: FfxApiFloatCoords2D {
                            x: -(inputs.render_size.x as f32),
                            y: -(inputs.render_size.y as f32),
                        },
                        render_size: FfxApiDimensions2D {
                            width: inputs.render_size.x,
                            height: inputs.render_size.y,
                        },
                        upscale_size: FfxApiDimensions2D {
                            width: inputs.upscale_size.x,
                            height: inputs.upscale_size.y,
                        },
                        enable_sharpening: inputs.sharpness > 0.001,
                        sharpness: inputs.sharpness.clamp(0.0, 1.0),
                        frame_time_delta: inputs.frame_time_delta_ms.clamp(0.5, 250.0),
                        pre_exposure: 1.0,
                        reset,
                        camera_near: inputs.camera_near.max(0.01),
                        camera_far: inputs.camera_far,
                        camera_fov_angle_vertical: inputs.camera_fov_vertical,
                        view_space_to_meters_factor: 1.0,
                        flags: 0,
                    };

                    let rc = {
                        let _span = crate::cpu_profile::span("ffx.sdk_dispatch_cpu");
                        (dispatch_fn)(&mut view_ctx.handle, &dispatch_desc.header)
                    };
                    if rc == FFX_API_RETURN_OK {
                        dispatch_ok = true;
                        // Ensure compute UAV writes to `output` are memory-visible to subsequent
                        // wgpu post-processing passes even when `output` remains in GENERAL layout.
                        if let Some(hal_dev) = wgpu_device.as_hal::<Vulkan>() {
                            let mem_barrier = vk::MemoryBarrier::default()
                                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                                .dst_access_mask(
                                    vk::AccessFlags::SHADER_READ
                                        | vk::AccessFlags::SHADER_WRITE
                                        | vk::AccessFlags::COLOR_ATTACHMENT_READ
                                        | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                                );
                            hal_dev.raw_device().cmd_pipeline_barrier(
                                raw_cmd,
                                vk::PipelineStageFlags::COMPUTE_SHADER,
                                vk::PipelineStageFlags::ALL_GRAPHICS
                                    | vk::PipelineStageFlags::COMPUTE_SHADER,
                                vk::DependencyFlags::empty(),
                                &[mem_barrier],
                                &[],
                                &[],
                            );
                        }
                    } else {
                        warn!("PalmBeachFSR: ffxDispatch returned 0x{rc:08x}");
                    }
                });
            }

            if dispatch_ok {
                render_context.add_command_buffer(ffx_encoder.finish());
                view_ctx.pending_reset = false;
            }
            // Discard a failed SDK buffer; do not submit partially encoded work.
            dispatch_ok
        }
    }

    struct AntiLagShared {
        _wgpu_device: wgpu::Device,
        vk_device: vk::Device,
        update_fn: PfnVkAntiLagUpdateAMD,
        requested_mode: AtomicU32,
        last_sent_mode: AtomicU32,
        next_frame_id: AtomicU64,
        pending_input_frame: AtomicU64,
        pending_input_mode: AtomicU32,
    }

    // SAFETY: `vkAntiLagUpdateAMD` operates on a valid `VkDevice` kept alive by `_wgpu_device`,
    // and cross-thread coordination uses atomics without holding locks across driver pacing waits.
    unsafe impl Send for AntiLagShared {}
    unsafe impl Sync for AntiLagShared {}

    #[derive(Resource, Clone)]
    pub struct AntiLagRuntime {
        shared: Arc<AntiLagShared>,
    }

    #[derive(Resource, Clone, Copy, Default)]
    pub struct AntiLagExtractedFrame {
        pub frame_index: u64,
        pub mode: u32,
    }

    impl AntiLagRuntime {
        pub fn try_init(
            render_device: &RenderDevice,
            adapter_info: &RenderAdapterInfo,
            additional_features: Option<&AdditionalVulkanFeatures>,
        ) -> Option<Self> {
            if std::env::var("PBC_DISABLE_ANTI_LAG").as_deref() == Ok("1") {
                info!("VK_AMD_anti_lag disabled by PBC_DISABLE_ANTI_LAG=1");
                return None;
            }
            if adapter_info.backend != wgpu::Backend::Vulkan {
                return None;
            }
            if !additional_features.is_some_and(|f| f.has::<AmdAntiLagDeviceEnabled>()) {
                return None;
            }

            let wgpu_device = render_device.wgpu_device().clone();
            let (vk_device, update_fn) = unsafe {
                let hal_dev = wgpu_device.as_hal::<Vulkan>()?;
                let raw_instance = hal_dev.shared_instance().raw_instance();
                let vk_device = hal_dev.raw_device().handle();
                let get_device_proc = raw_instance.fp_v1_0().get_device_proc_addr;
                let proc_ptr = get_device_proc(vk_device, c"vkAntiLagUpdateAMD".as_ptr());
                let Some(proc_fn) = proc_ptr else {
                    warn!("VK_AMD_anti_lag was enabled on the device, but vkAntiLagUpdateAMD is missing");
                    return None;
                };
                let update_fn: PfnVkAntiLagUpdateAMD = std::mem::transmute(proc_fn);
                (vk_device, update_fn)
            };

            info!(
                "VK_AMD_anti_lag active on '{}' (driver: {})",
                adapter_info.name, adapter_info.driver_info
            );

            Some(Self {
                shared: Arc::new(AntiLagShared {
                    _wgpu_device: wgpu_device,
                    vk_device,
                    update_fn,
                    requested_mode: AtomicU32::new(crate::settings::AntiLagMode::Driver.vk_mode()),
                    last_sent_mode: AtomicU32::new(u32::MAX),
                    next_frame_id: AtomicU64::new(1),
                    pending_input_frame: AtomicU64::new(0),
                    pending_input_mode: AtomicU32::new(0),
                }),
            })
        }

        pub fn set_mode(&self, mode: crate::settings::AntiLagMode) {
            self.shared
                .requested_mode
                .store(mode.vk_mode(), Ordering::Release);
        }

        /// Called immediately before winit / input processing for the upcoming frame.
        pub fn update_input_stage(&self) {
            let mode = self.shared.requested_mode.load(Ordering::Acquire);
            if mode == VK_ANTI_LAG_MODE_OFF_AMD {
                self.shared.pending_input_frame.store(0, Ordering::Release);
                if self.shared.last_sent_mode.swap(mode, Ordering::AcqRel) != mode {
                    let data = VkAntiLagDataAMD {
                        s_type: STYPE_ANTI_LAG_DATA_AMD,
                        p_next: ptr::null(),
                        mode: VK_ANTI_LAG_MODE_OFF_AMD,
                        max_fps: 0,
                        p_presentation_info: ptr::null(),
                    };
                    unsafe {
                        (self.shared.update_fn)(self.shared.vk_device, &data);
                    }
                }
                return;
            }

            let _cpu_span = crate::cpu_profile::span("anti_lag_input");
            let frame_index = self.shared.next_frame_id.fetch_add(1, Ordering::Relaxed).max(1);
            let pres_info = VkAntiLagPresentationInfoAMD {
                s_type: STYPE_ANTI_LAG_PRESENTATION_INFO_AMD,
                p_next: ptr::null_mut(),
                stage: VK_ANTI_LAG_STAGE_INPUT_AMD,
                frame_index,
            };
            let data = VkAntiLagDataAMD {
                s_type: STYPE_ANTI_LAG_DATA_AMD,
                p_next: ptr::null(),
                mode,
                max_fps: 0,
                p_presentation_info: &pres_info,
            };
            unsafe {
                (self.shared.update_fn)(self.shared.vk_device, &data);
            }
            self.shared.last_sent_mode.store(mode, Ordering::Release);
            self.shared
                .pending_input_mode
                .store(mode, Ordering::Release);
            self.shared
                .pending_input_frame
                .store(frame_index, Ordering::Release);
        }

        /// Consumes the frame tag recorded before input so `ExtractSchedule` forwards it to `RenderApp`.
        pub fn take_extracted_frame(&self) -> AntiLagExtractedFrame {
            let frame_index = self.shared.pending_input_frame.swap(0, Ordering::AcqRel);
            let mode = self.shared.pending_input_mode.load(Ordering::Acquire);
            AntiLagExtractedFrame { frame_index, mode }
        }

        /// Called at the end of `RenderGraph` (`RenderGraphSystems::Finish`) immediately before `present_frames`.
        pub fn update_present_stage(&self, extracted: AntiLagExtractedFrame) {
            if extracted.frame_index == 0 || extracted.mode == VK_ANTI_LAG_MODE_OFF_AMD {
                return;
            }
            let pres_info = VkAntiLagPresentationInfoAMD {
                s_type: STYPE_ANTI_LAG_PRESENTATION_INFO_AMD,
                p_next: ptr::null_mut(),
                stage: VK_ANTI_LAG_STAGE_PRESENT_AMD,
                frame_index: extracted.frame_index,
            };
            let data = VkAntiLagDataAMD {
                s_type: STYPE_ANTI_LAG_DATA_AMD,
                p_next: ptr::null(),
                mode: extracted.mode,
                max_fps: 0,
                p_presentation_info: &pres_info,
            };
            unsafe {
                (self.shared.update_fn)(self.shared.vk_device, &data);
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub use imp::{
    build_render_creation, AntiLagExtractedFrame, AntiLagRuntime, FfxDispatchInputs,
    FfxVulkanRuntime,
};
