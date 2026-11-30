//! Device contracts independent of the target SDK.
use std::{prelude::v1::*, sync::Arc};
/// First native failure that leaves completion or ownership unresolved.
#[derive(Debug, PartialEq, Eq)]
pub struct DeviceFault {
    /// Native operation whose first failure remains terminal.
    pub operation: &'static str,
    /// Original signed SDK return code.
    pub code: i32,
    /// Parameters captured when this first failure was recorded, when supplied.
    pub detail: Option<String>,
}
/// Native errors retain the actual operation and SDK status.
#[derive(Debug)]
pub enum Error {
    /// Caller input violates the documented interface.
    Invalid(&'static str),
    /// The selected native format or behavior is unavailable.
    Unsupported(&'static str),
    /// A native domain would exceed its explicit capacity.
    Budget {
        /// Native allocation domain that rejected admission.
        domain: &'static str,
        /// Required simultaneous native capacity.
        requested: u64,
        /// Configured maximum capacity for this domain.
        limit: u64,
    },
    /// Kernel pages could not satisfy a mapped-block request after idle reclamation.
    Allocation {
        /// Physical domain requested by the block.
        domain: &'static str,
        /// Rounded block size requested from the kernel.
        requested: u64,
        /// Kernel free bytes after failure, when its query succeeds. Placement
        /// constraints depend on the domain and may still reject the request.
        available: Option<u64>,
        /// Domain commitments excluding this failed request; includes other
        /// pending reservations and retained blocks.
        committed: u64,
        /// Original signed sceKernelAllocMemBlock result.
        code: i32,
    },
    /// Caller-supplied MAIN physical budget rejected an allocation.
    Admission(crate::memory::MemoryBudgetError),
    /// Native construction failed before submission.
    Sdk(&'static str, i32),
    /// A submitted/native ownership operation failed; owners remain retained.
    Terminal(Arc<DeviceFault>),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
pub(crate) type Result<T> = std::result::Result<T, Error>;
/// Fragment notifications are the GXM submission-completion source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionMode {
    /// Fragment or ordered transfer notification in the libgxm notification region.
    FragmentNotification,
}
/// GXM hardware limits; shader uniform storage is validated from each GXP.
#[derive(Clone, Debug)]
pub struct Capabilities {
    /// Maximum 2D physical texture dimension: 4096 pixels.
    pub max_texture_size: u32,
    /// Fragment sampler slots: 16.
    pub max_texture_units: u32,
    /// Vertex attributes: 16.
    pub max_vertex_attributes: u32,
    /// Direct UBC1/UBC3 sampling and portable BC block upload.
    pub bc: bool,
    /// BGRA8 sampled storage is available.
    pub bgra: bool,
    /// RGBA16F sampled storage is available.
    pub half_float: bool,
    /// Both u16 and u32 element streams are available.
    pub indices_u32: bool,
    /// Programs use offline GXP input.
    pub shader_binary: bool,
    /// Submission completion source.
    pub completion: CompletionMode,
}
/// Direct device and shader ABI identity.
#[derive(Clone, Debug)]
pub struct DriverInfo {
    /// Platform graphics library owner.
    pub vendor: String,
    /// Direct native device identity.
    pub renderer: String,
    /// This owned boundary interface version.
    pub version: String,
    /// Offline shader profiles consumed by this device.
    pub shading_language: String,
}
/// Physical location of an owned sampled texture or offscreen target.
/// Both domains are GPU-cached; MAIN allocations bypass the CPU cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureMemory {
    /// High-bandwidth memory for repeatedly sampled or GPU-written pixels.
    Cdram,
    /// Uncached main memory for source assets, sharing bandwidth with the CPU.
    Main,
}
/// Encoding applied when a color surface is stored to memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SurfaceEncoding {
    /// Store RGBA8 values directly, using packed unsigned-byte output registers.
    #[default]
    Linear,
    /// Encode linear RGB to sRGB in the pixel backend; alpha remains linear.
    /// Draws use `FragmentOutput::Srgb` or `Adaptive` and half4 output registers.
    Srgb,
}
/// Fixed GPU infrastructure and soft idle-cache retention targets.
/// Active arenas share physical MAIN/CDRAM admission. Idle cache targets
/// control retained blocks; pressure releases idle owners first.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Scanout storage encoding. Default preserves application-encoded RGBA8.
    pub display_encoding: SurfaceEncoding,
    /// Idle MAIN texture blocks retained for reuse.
    pub main_texture_retained_bytes: u64,
    /// Idle CDRAM blocks retained for reuse.
    pub pixel_retained_bytes: u64,
    /// Idle MAIN geometry and staging blocks retained for reuse.
    pub buffer_retained_bytes: u64,
    /// Idle firmware scheduling blocks retained for reuse.
    pub render_target_retained_bytes: u64,
    /// Maximum simultaneously owned transfer staging; admission waits real completion at this cap.
    pub upload_staging_bytes: u64,
    /// libgxm-owned CDRAM parameter-buffer size; default 16 MiB.
    pub parameter_bytes: u32,
    /// Mapped VDM command ring size; default 128 KiB.
    pub vdm_ring_bytes: u32,
    /// Mapped vertex uniform/command ring size; default 2 MiB.
    pub vertex_ring_bytes: u32,
    /// Mapped fragment uniform/command ring size; default 512 KiB.
    pub fragment_ring_bytes: u32,
    /// Mapped fragment USSE ring size; default 16 KiB.
    pub fragment_usse_ring_bytes: u32,
    /// Fixed mapped shader-patcher data pool; default 1 MiB.
    pub patcher_buffer_bytes: u32,
    /// Fixed vertex executable pool; default 256 KiB.
    pub patcher_vertex_usse_bytes: u32,
    /// Fixed fragment executable pool; default 512 KiB.
    pub patcher_fragment_usse_bytes: u32,
    /// Queued scenes per shared scheduling target: 1..=8, default 4.
    pub scenes_per_frame: u16,
    /// Offscreen RGBA8 addressing; default linear. Tiled requests use complete
    /// 32x32 storage tiles when both dimensions are at least 32; smaller targets,
    /// Coverage8 and display scanout retain linear storage.
    pub target_storage: super::TargetStorage,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            display_encoding: SurfaceEncoding::Linear,
            main_texture_retained_bytes: 8 * 1024 * 1024,
            pixel_retained_bytes: 8 * 1024 * 1024,
            buffer_retained_bytes: 1024 * 1024,
            render_target_retained_bytes: 4 * 1024 * 1024,
            upload_staging_bytes: 4 * 1024 * 1024,
            parameter_bytes: 16 * 1024 * 1024,
            vdm_ring_bytes: 128 * 1024,
            vertex_ring_bytes: 2 * 1024 * 1024,
            fragment_ring_bytes: 512 * 1024,
            fragment_usse_ring_bytes: 16 * 1024,
            patcher_buffer_bytes: 1024 * 1024,
            patcher_vertex_usse_bytes: 256 * 1024,
            patcher_fragment_usse_bytes: 512 * 1024,
            scenes_per_frame: 4,
            target_storage: super::TargetStorage::Linear,
        }
    }
}
/// One native arena's kernel capacity and live suballocated payload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArenaUsage {
    /// Actual kernel block capacity, including free suballocation intervals.
    pub reserved_bytes: u64,
    /// Live suballocated payload bytes; excludes free alignment gaps.
    pub used_bytes: u64,
    /// Live kernel blocks in this arena.
    pub blocks: u32,
    /// Completely idle capacity retained for reuse, included in reserved_bytes.
    pub idle_bytes: u64,
    /// Successful kernel block allocations since device creation.
    pub block_allocations: u64,
}
/// CPU wall time inside a native SDK call, including any internal blocking.
/// Values are cumulative since context creation and zero without `profiling`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeCallTiming {
    /// Number of measured calls, including calls returning a native error.
    pub calls: u64,
    /// Total CPU wall time in microseconds; this is not GPU execution time.
    pub cpu_us: u64,
}
/// Fixed native submission attribution. Enabled by the `profiling` feature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SubmissionTiming {
    /// BeginScene, including scheduling-target admission inside the SDK.
    pub scene_begin: NativeCallTiming,
    /// EndScene submission inside the SDK.
    pub scene_end: NativeCallTiming,
    /// Vertex and fragment default-uniform reservations inside the SDK.
    pub uniform_reserve: NativeCallTiming,
    /// Draw submission inside the SDK, including any ring-buffer pressure.
    pub draw: NativeCallTiming,
    /// Explicit notification wait when all completion slots are occupied.
    pub notification_capacity_wait: NativeCallTiming,
    /// Explicit notification wait to admit bounded upload staging.
    pub upload_capacity_wait: NativeCallTiming,
    /// Explicit notification wait for resource readers before CPU replacement/capture.
    pub resource_replacement_wait: NativeCallTiming,
    /// Explicit notification wait after a resource construction exhausts physical memory.
    pub allocation_pressure_wait: NativeCallTiming,
    /// CPU wall span validating/planning/coalescing one depth-copy batch.
    pub depth_copy_plan: NativeCallTiming,
    /// Actual RAW32 depth TransferCopy SDK calls and their CPU wall spans.
    pub depth_transfer_copy: NativeCallTiming,
    /// Actual RGBA8 color TransferCopy SDK calls and their CPU wall spans.
    pub color_transfer_copy: NativeCallTiming,
    /// Calling-thread execution and query overhead around EndScene; not GPU time.
    pub scene_end_thread: super::ThreadRunTiming,
    /// Shared scheduling-target and bounded slow-call observations.
    pub scene_queue: super::SceneQueueTiming,
    /// Token publication and first normal-poll observation, kept distinct.
    pub notifications: super::NotificationTiming,
    /// Display-thread flip and vsync waits, independent of EndScene.
    pub display: super::DisplayTiming,
}
/// Physical admission shared by all mapped arenas. MAIN includes CPU arenas
/// when `process-allocator` is enabled. Counters include pending reservations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryState {
    /// Ordinary MAIN physical commitment.
    pub main: crate::memory::PhysicalUsage,
    /// CDRAM blocks after fixed SDK infrastructure has been deducted.
    pub cdram: crate::memory::PhysicalUsage,
    /// Scanout blocks, included in CDRAM commitment.
    pub scanout_bytes: u64,
}
/// Independent native memory domains. Renderer tickets describe their own payloads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    /// Native submission CPU attribution; zero when `profiling` is disabled.
    pub submission_timing: SubmissionTiming,
    /// Caller texture/target CDRAM arena; excludes scanout and parameter memory.
    pub pixels: ArenaUsage,
    /// Owned sampled textures in uncached MAIN; excludes imported media aliases.
    pub main_textures: ArenaUsage,
    /// Geometry and transfer staging arena; includes upload_staging_bytes.
    pub buffers: ArenaUsage,
    /// libgxm parameter-buffer reservation requested at initialization.
    pub parameter_cdram_bytes: u64,
    /// Actual mapped capacity of the four context rings.
    pub context_ring_bytes: u64,
    /// Actual mapped capacity of the three fixed patcher pools.
    pub patcher_pool_bytes: u64,
    /// Current patcher CPU storage returned by its native query.
    pub patcher_host_bytes: u64,
    /// Live fixed data-pool usage from the native shader-patcher query.
    pub patcher_buffer_used_bytes: u64,
    /// Live patched vertex code from the native shader-patcher query.
    pub patcher_vertex_usse_used_bytes: u64,
    /// Live patched fragment code from the native shader-patcher query.
    pub patcher_fragment_usse_used_bytes: u64,
    /// Configured fixed patcher data-pool capacity.
    pub patcher_buffer_capacity_bytes: u64,
    /// Configured fixed patched vertex-code capacity.
    pub patcher_vertex_usse_capacity_bytes: u64,
    /// Configured fixed patched fragment-code capacity.
    pub patcher_fragment_usse_capacity_bytes: u64,
    /// Actual uncached kernel block capacity backing all live render targets.
    pub render_target_driver_bytes: u64,
    /// Read-only media capacity mapped for sampling. Its physical budget belongs
    /// to the producer's frame pool; this is an alias count, not extra storage.
    pub imported_video_bytes: u64,
    /// Live shared firmware targets; scheduling size classes bound this count to 36.
    pub render_targets: u32,
    /// Live display synchronization objects, one per context-owned scanout buffer.
    /// Offscreen targets use ordered scenes and fragment completion notifications.
    pub display_sync_objects: u32,
    /// Scanout payload bytes; a subset of display_reserved_bytes.
    pub display_pixel_bytes: u64,
    /// Actual scanout CDRAM kernel block capacity, separate from pixels.
    pub display_reserved_bytes: u64,
    /// Live transfer-staging cap within the buffer arena; default 4 MiB.
    pub upload_staging_bytes: u64,
    /// Successfully ended direct scenes.
    pub scene_submissions: u64,
    /// Admission waits caused by exhausting the 256 completion slots.
    pub notification_capacity_waits: u64,
    /// Submissions observed at display capacity before native queue admission.
    pub display_queue_waits: u64,
    /// Successfully completed display callbacks.
    pub display_flips: u64,
}
/// Color surface storage used by render-target admission and allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetFormat {
    /// Four unsigned normalized color components in byte-order RGBA.
    Rgba8,
    /// One unsigned normalized coverage component, written and sampled as alpha.
    Coverage8,
}

/// Sample/storage formats. Luma formats retain the GLES `.r` / `.ra` contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    /// Byte-order RGBA8, sampled as linear premultiplied color.
    Rgba8,
    /// Byte-order RGB8 with opaque alpha at sampling.
    Rgb8,
    /// Single-level BT.601 limited-range VYUY 4:2:2 pairs, sampled as opaque RGB.
    Yuv422,
    /// Single-level P8 indices and a 256-entry premultiplied RGBA8 palette.
    Indexed8Rgba,
    /// Byte-order BGRA8.
    Bgra8,
    /// Four IEEE half-float components.
    Rgba16Float,
    /// One IEEE 32-bit float sampled as (R,1,1,1); raw queries require nearest filtering.
    R32Float,
    /// One byte replicated to RGB with alpha one.
    Luma8,
    /// One byte replicated to RGBA, preserving alpha and red coverage consumers.
    Coverage8,
    /// Two bytes sampled as (R,R,R,G), preserving .ra for NV12 chroma.
    LumaAlpha8,
    /// Portable row-major BC1 blocks, sampled with opaque alpha.
    Bc1Rgb,
    /// Portable row-major BC3 blocks with native alpha.
    Bc3Rgba,
    /// BC1 sRGB RGB, decoded by the sampler before filtering; alpha is opaque.
    SrgbBc1Rgb,
    /// BC3 sRGB-encoded premultiplied RGB with linear alpha, decoded before filtering.
    SrgbBc3Rgba,
    /// Opaque byte-order sRGB RGB8, decoded by the sampler before filtering.
    SrgbRgb8,
    /// Byte-order sRGB RGBA8. RGB is decoded before filtering; alpha is linear.
    /// Framebuffer encoding separately controls whether writes apply gamma.
    SrgbRgba8,
}
impl TextureFormat {
    pub(crate) fn pixel_bytes(self) -> usize {
        match self {
            Self::Luma8 | Self::Coverage8 | Self::Indexed8Rgba => 1,
            Self::LumaAlpha8 | Self::Yuv422 => 2,
            Self::Rgb8 | Self::SrgbRgb8 => 3,
            Self::Rgba16Float => 8,
            _ => 4,
        }
    }
    pub(crate) fn compressed(self) -> bool {
        matches!(
            self,
            Self::Bc1Rgb | Self::Bc3Rgba | Self::SrgbBc1Rgb | Self::SrgbBc3Rgba
        )
    }
}
/// Hardware minification/magnification selection for a draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFilter {
    /// Nearest texel selection.
    Nearest,
    /// Linear interpolation of adjacent texels.
    Linear,
}
/// One unscaled rectangle in an ordered native DF32 copy batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepthCopyRegion {
    /// Top-left source sample coordinate.
    pub source: [u32; 2],
    /// Top-left destination sample coordinate.
    pub destination: [u32; 2],
    /// Width and height in native samples.
    pub size: [u32; 2],
}
/// Pipeline output variants prepared when a program is created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    /// Replace all RGBA channels.
    Replace,
    /// Premultiplied source-over: source plus destination times one minus source alpha.
    Premultiplied,
    /// Explicit equation and channel mask, prepared with `create_program_variants`.
    Custom(super::BlendState),
}
/// Offline GXM program, with retained reflection symbols.
#[derive(Clone, Copy)]
pub enum ShaderCode<'a> {
    /// Compiler-padded GXP payload with retained reflection symbols.
    GxpBinary(&'a [u8]),
}
/// Map a caller vertex attribute identity to its retained GXP parameter name.
pub struct AttributeBinding<'a> {
    /// Caller vertex attribute identity.
    pub location: u32,
    /// Retained GXP attribute parameter name.
    pub name: &'a str,
}
/// Interleaved float input. Offsets and stride use f32 elements, matching graphics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VertexAttribute {
    /// Caller vertex attribute identity.
    pub location: u32,
    /// Number of f32 input components, from one through four.
    pub components: u32,
    /// Attribute offset in f32 elements.
    pub offset: u32,
}

/// One interleaved f32 stream. Instance layouts use the hardware's 16-bit
/// instance index; a draw range contains at most 65,535 instances.
#[derive(Clone, Copy)]
pub struct VertexLayout<'a> {
    /// Distance between records, in f32 elements.
    pub stride: u32,
    /// Component count and element offset for each reflected location.
    pub attributes: &'a [VertexAttribute],
}

/// Offline stages and the caller's interleaved f32 vertex interface.
#[derive(Clone, Copy)]
pub struct ProgramDescriptor<'a> {
    /// Fragment output contract matching the supplied GXP entry point.
    pub output: FragmentOutput,
    /// Compiled vertex stage.
    pub vertex: ShaderCode<'a>,
    /// Compiled fragment stage.
    pub fragment: ShaderCode<'a>,
    /// Reflected names assigned to vertex attribute locations.
    pub bindings: &'a [AttributeBinding<'a>],
    /// Distance between vertices, in f32 elements.
    pub stride: u32,
    /// Component count and element offset for each location.
    pub attributes: &'a [VertexAttribute],
    /// Optional second stream, indexed once per instance rather than per vertex.
    /// Its attribute locations must be distinct from the vertex stream.
    pub instance: Option<VertexLayout<'a>>,
    /// Optional float4 fragment uniform receiving half-open pixel clip bounds.
    /// The fragment program must discard pixels outside this rectangle.
    /// Without it, internal scissor edges must be aligned to 32-pixel tiles.
    pub clip_uniform: Option<&'a str>,
}

/// Application-supplied fullscreen clear programs and reflected binding names.
#[derive(Clone, Copy)]
pub struct ClearProgram<'a> {
    /// Vertex stage accepting one float2 position attribute.
    pub vertex: ShaderCode<'a>,
    /// Fragment stage writing the supplied float4 color.
    pub fragment: ShaderCode<'a>,
    /// Name of the vertex float2 position attribute at location zero.
    pub position_attribute: &'a str,
    /// Name of the fragment float4 clear-color uniform.
    pub color_uniform: &'a str,
    /// Optional fragment float4 half-open pixel clip uniform.
    /// Clears cover the entire physical surface, whose bounds GXM enforces.
    /// Use `None` for an unclipped clear shader, avoiding fragment discard.
    /// Use `Some(name)` when reusing a shader that expects clip bounds.
    pub clip_uniform: Option<&'a str>,
}

/// How a fragment program produces the final color-surface value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FragmentOutput {
    /// Prepare both packed linear and half4 sRGB blend variants. Draw selects
    /// the already prepared output matching its surface; no draw-time patching.
    Adaptive,
    /// The SDK patches RGBA8 replacement and premultiplied source-over variants.
    #[default]
    Patched,
    /// The SDK patches half4 replacement and premultiplied source-over variants.
    /// Draw only to `SurfaceEncoding::Srgb` surfaces; supply linear colors.
    Srgb,
    /// The GXP uses `__nativecolor` and declares its output register format.
    /// The shader owns blending; draws must use `Blend::Replace`.
    Declared,
}

/// Intersect raster coverage with physical storage before native submission.
#[cfg(any(target_os = "vita", test))]
pub(super) fn draw_clip(
    viewport: [u32; 2],
    storage: [u32; 2],
    scissor: Option<[u32; 4]>,
    macrocell: bool,
) -> Result<([u32; 2], [u32; 2])> {
    if viewport.into_iter().any(|n| n == 0 || n > 4096) {
        return Err(Error::Invalid("draw viewport (1..4096)"));
    }
    if macrocell && (0..2).any(|i| viewport[i] > storage[i]) {
        return Err(Error::Invalid("logical viewport exceeds target"));
    }
    let bounds: [u32; 2] = std::array::from_fn(|i| viewport[i].min(storage[i]));
    let clip = scissor.unwrap_or([0, 0, bounds[0], bounds[1]]);
    Ok((
        [clip[0].min(bounds[0]), clip[1].min(bounds[1])],
        [
            clip[0].saturating_add(clip[2]).min(bounds[0]),
            clip[1].saturating_add(clip[3]).min(bounds[1]),
        ],
    ))
}

/// Whether a rectangle needs fragment clipping in addition to GXM tile clipping.
/// Color-surface bounds provide exact clipping at the physical allocation edges.
#[cfg(any(target_os = "vita", test))]
pub(super) fn needs_fragment_clip(min: [u32; 2], max: [u32; 2], size: [u32; 2]) -> bool {
    (0..2).any(|axis| {
        !min[axis].is_multiple_of(32) || (max[axis] != size[axis] && !max[axis].is_multiple_of(32))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn larger_raster_viewport_never_expands_physical_coverage() {
        let viewport = [1883, 394];
        let storage = [960, 400];
        assert_eq!(
            draw_clip(viewport, storage, None, false).unwrap(),
            ([0, 0], [960, 394])
        );
        assert_eq!(
            draw_clip(viewport, storage, Some([32, 64, u32::MAX, u32::MAX]), false).unwrap(),
            ([32, 64], [960, 394])
        );
        assert_eq!(
            draw_clip(viewport, storage, Some([961, 0, 100, 100]), false).unwrap(),
            ([960, 0], [960, 100])
        );
        assert!(draw_clip(viewport, storage, None, true).is_err());
        for invalid in [[0, 1], [4097, 1], [1, u32::MAX]] {
            assert!(draw_clip(invalid, storage, None, false).is_err());
        }
        assert_eq!(
            draw_clip([64, 64], [128, 128], None, true).unwrap(),
            ([0, 0], [64, 64])
        );
    }

    #[test]
    fn surface_edges_and_tiles_cover_scissors_without_a_fragment_uniform() {
        assert!(!needs_fragment_clip([0, 0], [513, 273], [513, 273]));
        assert!(!needs_fragment_clip([32, 64], [512, 256], [513, 273]));
        assert!(needs_fragment_clip([1, 0], [513, 273], [513, 273]));
        assert!(needs_fragment_clip([0, 0], [511, 273], [513, 273]));
        assert!(needs_fragment_clip([0, 0], [513, 272], [513, 273]));
    }
}
