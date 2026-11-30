//! Owned mapped textures, render targets and indexed geometry.
use super::types::Result;
use super::{
    device::{Core, Lease},
    display_sync::{DisplaySync, SurfaceKind},
    memory::{Allocation, sdk},
    render_targets::{self, RenderTarget},
    *,
};
use std::{cell::Cell, prelude::v1::*, rc::Rc};
use vitasdk_sys::*;
pub(super) struct TextureInner {
    pub allocation: Allocation,
    pub raw: Cell<SceGxmTexture>,
    /// Logical viewport extent, bounded by physical storage.
    pub size: [u32; 2],
    pub format: TextureFormat,
    pub layout: TextureLayout,
    pub strided: bool,
    pub read_only: bool,
    pub storage: TargetStorage,
    pub mip_count: u32,
    pub macrocell: Option<super::macrotile::Cell>,
    pub owner: Rc<Core>,
}
/// Sampled texture whose native storage survives every submitted reader.
#[derive(Clone)]
pub struct Texture(pub(super) Rc<TextureInner>);
impl PartialEq for Texture {
    fn eq(&self, o: &Self) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }
}
impl Eq for Texture {}
impl Texture {
    /// Physical texture/target extent in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.0.size
    }
    /// Sampling and payload format of the allocation.
    pub fn format(&self) -> TextureFormat {
        self.0.format
    }
    /// Physical allocation domain, retained across uploads and aliases.
    pub fn memory(&self) -> super::TextureMemory {
        self.0.allocation.memory()
    }
    /// Whether this descriptor permits sampling only.
    pub fn is_read_only(&self) -> bool {
        self.0.read_only || !self.0.allocation.writable()
    }
    /// Number of stored levels, including the base.
    pub fn mip_count(&self) -> u32 {
        self.0.mip_count
    }
    /// Exact payload and scanline stride. Consult `target_storage` before CPU
    /// addressing: tiled scanlines are split across 32x32 storage tiles.
    pub fn layout(&self) -> TextureLayout {
        self.0.layout
    }
    /// Actual offscreen addressing, or `None` for ordinary sampled textures and
    /// imported video. Arbitrary PTLA subrectangle copies require linear targets.
    pub fn target_storage(&self) -> Option<TargetStorage> {
        self.0.strided.then_some(self.0.storage)
    }
    /// Retained color allocation bytes; native slab capacity is reported separately.
    /// Each macrotile alias reports the complete shared atlas allocation.
    pub fn allocated_bytes(&self) -> usize {
        self.0.macrocell.map_or(self.0.allocation.len(), |cell| {
            let size = cell.layout.size();
            size[0] as usize * size[1] as usize * 4
        })
    }
}
pub(super) struct FramebufferInner {
    // Destroy sync first: a cleanup failure must quarantine the following storage.
    pub sync: DisplaySync,
    /// RGBA8 color layout consumed by target planning.
    pub texture: Texture,
    /// Shared firmware scheduling backing, independent of this color surface.
    pub target: Rc<RenderTarget>,
    pub surface: SceGxmColorSurface,
    pub encoding: SurfaceEncoding,
    pub depth_stencil: Option<DepthStencil>,
    pub owner: Rc<Core>,
}
pub(super) struct DepthStencilInner {
    pub depth: Allocation,
    pub stencil: Allocation,
    pub surface: SceGxmDepthStencilSurface,
    pub size: [u32; 2],
    pub owner: Rc<Core>,
}
/// Owned tiled DF32/S8 planes retained by every framebuffer and submission.
#[derive(Clone)]
pub struct DepthStencil(pub(super) Rc<DepthStencilInner>);
impl DepthStencil {
    /// Logical attachment size, before native tile padding.
    pub fn size(&self) -> [u32; 2] {
        self.0.size
    }
    /// Live depth and stencil payload, charged to the context's CDRAM arena.
    pub fn allocated_bytes(&self) -> usize {
        self.0.depth.len() + self.0.stencil.len()
    }
}
/// Render-target scheduling backing plus a sampled view of its color allocation.
#[derive(Clone)]
pub struct Framebuffer(
    pub(super) Rc<FramebufferInner>,
    pub(super) Option<super::target_region::WriteRegion>,
);
impl Framebuffer {
    /// Return a per-use write window sharing the same storage and sampled texture.
    /// `None` restores complete physical writes. A rectangle uses x/y/width/height;
    /// its edges must align to 32 pixels or the physical right/bottom edge.
    /// Draws and clears are intersected with this window, while viewport and
    /// sampled coordinates retain their original dimensions. Changing the
    /// window starts another scene. Macrotile cells require complete writes.
    /// The caller must include every subsequently sampled texel, including
    /// linear-filter neighbors, padding and address-mode wraparound.
    pub fn with_write_region(&self, region: Option<[u32; 4]>) -> Result<Self> {
        let region = region
            .map(|rect| {
                super::target_region::WriteRegion::new(
                    rect,
                    self.size(),
                    self.macrocell().is_some(),
                )
            })
            .transpose()?;
        Ok(Self(self.0.clone(), region))
    }
    pub(super) fn macrocell(&self) -> Option<super::macrotile::Cell> {
        self.0.texture.0.macrocell
    }
    pub(super) fn origin(&self) -> [u32; 2] {
        self.macrocell().map_or([0, 0], |cell| {
            let rect = cell
                .layout
                .cell_rect(cell.index)
                .expect("admitted macrotile cell");
            [rect[0], rect[1]]
        })
    }
    /// Physical texture/target extent in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.0.texture.size()
    }
    /// Encoding of bytes stored by this surface. Sampling does not decode sRGB.
    pub fn encoding(&self) -> SurfaceEncoding {
        self.0.encoding
    }
    /// Sampled view sharing this render target's color allocation.
    pub fn texture(&self) -> &Texture {
        &self.0.texture
    }
}
#[derive(Clone, Copy)]
/// Select the ordered scene output.
pub enum Target<'a> {
    /// The admitted process-owned scanout buffer.
    Screen,
    /// A sampled RGBA8/BGRA8 target allocation.
    Framebuffer(&'a Framebuffer),
}
/// Immutable geometry storage; completed buffers can be updated within their capacity.
pub struct VertexBuffer {
    pub(super) allocation: Allocation,
    pub(super) count: usize,
    pub(super) stride: u32,
    pub(super) attributes: Vec<VertexAttribute>,
    pub(super) owner: Rc<Core>,
}
/// Owned immutable element allocation with width and validated maximum index.
pub struct IndexBuffer {
    pub(super) allocation: Allocation,
    pub(super) count: usize,
    pub(super) width: usize,
    pub(super) maximum: u32,
    pub(super) owner: Rc<Core>,
}
pub(super) fn texture_format(f: TextureFormat) -> u32 {
    match f {
        TextureFormat::Rgba8 | TextureFormat::SrgbRgba8 => SCE_GXM_TEXTURE_FORMAT_U8U8U8U8_ABGR,
        TextureFormat::Rgb8 | TextureFormat::SrgbRgb8 => SCE_GXM_TEXTURE_FORMAT_U8U8U8_BGR,
        TextureFormat::Yuv422 => SCE_GXM_TEXTURE_FORMAT_YUYV422_CSC0,
        TextureFormat::Indexed8Rgba => SCE_GXM_TEXTURE_FORMAT_P8_ABGR,
        TextureFormat::Bgra8 => SCE_GXM_TEXTURE_FORMAT_U8U8U8U8_ARGB,
        TextureFormat::Rgba16Float => SCE_GXM_TEXTURE_FORMAT_F16F16F16F16_ABGR,
        TextureFormat::R32Float => SCE_GXM_TEXTURE_FORMAT_F32_111R,
        TextureFormat::Luma8 => SCE_GXM_TEXTURE_FORMAT_U8_1RRR,
        TextureFormat::Coverage8 => SCE_GXM_TEXTURE_FORMAT_U8_RRRR,
        TextureFormat::LumaAlpha8 => SCE_GXM_TEXTURE_FORMAT_U8U8_GRRR,
        TextureFormat::Bc1Rgb | TextureFormat::SrgbBc1Rgb => SCE_GXM_TEXTURE_FORMAT_UBC1_1BGR,
        TextureFormat::Bc3Rgba | TextureFormat::SrgbBc3Rgba => SCE_GXM_TEXTURE_FORMAT_UBC3_ABGR,
    }
}
pub(super) fn rt_params(size: [u32; 2], scenes: u16) -> SceGxmRenderTargetParams {
    SceGxmRenderTargetParams {
        flags: 0,
        width: size[0] as u16,
        height: size[1] as u16,
        scenesPerFrame: scenes,
        multisampleMode: SCE_GXM_MULTISAMPLE_NONE as u16,
        multisampleLocations: 0,
        driverMemBlock: -1,
    }
}
pub(super) fn bytes<T>(data: &[T]) -> &[u8] {
    unsafe { core::slice::from_raw_parts(data.as_ptr().cast(), core::mem::size_of_val(data)) }
}
impl Context {
    /// Exact ordinary texture storage. Linear textures retain repeat addressing.
    pub fn texture_layout(&self, size: [u32; 2], format: TextureFormat) -> Result<TextureLayout> {
        texture_layout(size, format)
    }
    /// Configured offscreen color storage including row or complete-tile padding.
    /// The returned storage kind also controls allocation and texture sampling.
    pub fn target_layout(&self, size: [u32; 2], format: TargetFormat) -> Result<TargetLayout> {
        layout::target_layout_for(size, format, self.0.core.config.target_storage)
    }
    /// Query one shared scheduling class with the configured scene capacity.
    /// Color storage retains its exact extent; compatible surfaces share driver bytes.
    pub fn target_footprint(
        &self,
        size: [u32; 2],
        format: TargetFormat,
    ) -> Result<TargetFootprint> {
        self.check("target footprint")?;
        let texture = self.target_layout(size, format)?;
        let mut bytes = 0;
        sdk("sceGxmGetRenderTargetMemSize", unsafe {
            sceGxmGetRenderTargetMemSize(
                &rt_params(
                    render_targets::extent(size)?,
                    self.0.core.config.scenes_per_frame,
                ),
                &mut bytes,
            )
        })?;
        Ok(TargetFootprint {
            texture,
            render_target_driver_bytes: Some(u64::from(bytes.next_multiple_of(4096))),
        })
    }
    fn allocate_texture(
        &self,
        size: [u32; 2],
        format: TextureFormat,
        target_storage: Option<TargetStorage>,
        display: bool,
        mip_count: u32,
        memory: super::TextureMemory,
    ) -> Result<Texture> {
        self.check("texture creation")?;
        let strided = target_storage.is_some();
        let mut storage = TargetStorage::Linear;
        let l = if let Some(requested) = target_storage {
            let target_format = match format {
                TextureFormat::Rgba8 | TextureFormat::Bgra8 => TargetFormat::Rgba8,
                TextureFormat::Coverage8 => TargetFormat::Coverage8,
                _ => return Err(Error::Unsupported("strided target format")),
            };
            let l = requested.layout(size, target_format)?;
            storage = l.storage;
            TextureLayout {
                bytes: l.texture_bytes as usize,
                row_stride_bytes: l.row_stride_bytes as usize,
            }
        } else {
            layout::mip_texture_layout(size, format, mip_count)?
        };
        let arena = if display {
            &self.0.core.display_pixels
        } else {
            match memory {
                super::TextureMemory::Cdram => &self.0.core.pixels,
                super::TextureMemory::Main => &self.0.core.main_textures,
            }
        };
        let allocation = self.resource(|| arena.alloc(l.bytes, 256))?;
        let mut raw = unsafe { core::mem::zeroed() };
        let result = unsafe {
            if format.compressed() {
                sceGxmTextureInitSwizzled(
                    &mut raw,
                    allocation.ptr().cast(),
                    texture_format(format),
                    size[0],
                    size[1],
                    mip_count,
                )
            } else if storage == TargetStorage::Tiled {
                sceGxmTextureInitTiled(
                    &mut raw,
                    allocation.ptr().cast(),
                    texture_format(format),
                    size[0],
                    size[1],
                    1,
                )
            } else if strided {
                sceGxmTextureInitLinearStrided(
                    &mut raw,
                    allocation.ptr().cast(),
                    texture_format(format),
                    size[0],
                    size[1],
                    l.row_stride_bytes as u32,
                )
            } else {
                sceGxmTextureInitLinear(
                    &mut raw,
                    allocation.ptr().cast(),
                    texture_format(format),
                    size[0],
                    size[1],
                    mip_count,
                )
            }
        };
        sdk("initialize GXM texture", result)?;
        if matches!(
            format,
            TextureFormat::SrgbBc1Rgb
                | TextureFormat::SrgbBc3Rgba
                | TextureFormat::SrgbRgb8
                | TextureFormat::SrgbRgba8
        ) {
            sdk("texture sRGB decode", unsafe {
                sceGxmTextureSetGammaMode(&mut raw, SCE_GXM_TEXTURE_GAMMA_BGR)
            })?;
        }
        if format == TextureFormat::Indexed8Rgba {
            let offset = l.bytes - layout::PALETTE_BYTES;
            // The palette sits in the same mapped allocation as the indices.
            let palette = unsafe { allocation.ptr().cast::<u8>().add(offset) };
            sdk("bind texture palette", unsafe {
                sceGxmTextureSetPalette(&mut raw, palette.cast())
            })?;
        }
        sdk("texture U clamp", unsafe {
            sceGxmTextureSetUAddrMode(&mut raw, SCE_GXM_TEXTURE_ADDR_CLAMP)
        })?;
        sdk("texture V clamp", unsafe {
            sceGxmTextureSetVAddrMode(&mut raw, SCE_GXM_TEXTURE_ADDR_CLAMP)
        })?;
        Ok(Texture(Rc::new(TextureInner {
            allocation,
            raw: Cell::new(raw),
            size,
            format,
            layout: l,
            strided,
            read_only: false,
            storage,
            mip_count,
            macrocell: None,
            owner: self.0.core.clone(),
        })))
    }
    /// Allocate an ordinary sampled texture with the pure `texture_layout` contract.
    /// Initialize indexed data with [`Self::upload_mip_rows`] and
    /// [`Self::upload_indexed_palette`] before sampling.
    pub fn create_texture(
        &self,
        size: [u32; 2],
        format: TextureFormat,
        memory: super::TextureMemory,
    ) -> Result<Texture> {
        self.allocate_texture(size, format, None, false, 1, memory)
    }

    /// Import packed RGBA8 from page-aligned native MAIN memory for clamped
    /// sampling. Every submitted reader retains the owner to fragment completion.
    pub fn import_rgba(
        &self,
        memory: &SampledMemory,
        rgba: &[u8],
        size: [u32; 2],
    ) -> Result<Texture> {
        self.check("import sampled memory")?;
        if rgba.as_ptr() as usize & 15 != 0
            || size.iter().any(|&n| n == 0 || n > 4096)
            || size[0] & 3 != 0
        {
            return Err(Error::Invalid("imported RGBA layout"));
        }
        let stride = size[0] * 4;
        let bytes = (stride * size[1]) as usize;
        let offset = (rgba.as_ptr() as usize)
            .checked_sub(memory.0.base)
            .filter(|_| rgba.len() == bytes)
            .ok_or(Error::Invalid("imported RGBA address"))?;
        let end = offset
            .checked_add(bytes)
            .filter(|&end| end <= memory.0.capacity as usize)
            .ok_or(Error::Invalid("imported RGBA extent"))?;
        let mut imports = self.0.sampled_imports.borrow_mut();
        imports.retain(|weak| weak.strong_count() != 0);
        let existing = imports
            .iter()
            .filter_map(std::rc::Weak::upgrade)
            .find(|mapped| mapped.matches(memory));
        let mapped = if let Some(existing) = existing {
            existing
        } else {
            let mapped = super::memory::External::map(memory, &self.0.core.fault)?;
            imports.push(Rc::downgrade(&mapped));
            mapped
        };
        let allocation = Allocation::external(mapped, offset..end);
        let mut raw = unsafe { core::mem::zeroed() };
        sdk("initialize imported RGBA", unsafe {
            sceGxmTextureInitLinearStrided(
                &mut raw,
                allocation.ptr().cast(),
                texture_format(TextureFormat::Rgba8),
                size[0],
                size[1],
                stride,
            )
        })?;
        Ok(Texture(Rc::new(TextureInner {
            allocation,
            raw: Cell::new(raw),
            size,
            format: TextureFormat::Rgba8,
            layout: TextureLayout {
                bytes,
                row_stride_bytes: stride as usize,
            },
            strided: true,
            read_only: true,
            storage: TargetStorage::Linear,
            mip_count: 1,
            macrocell: None,
            owner: self.0.core.clone(),
        })))
    }
    /// Copy a complete tightly packed linear RGBA8 image using synchronous DMA.
    /// The source slice remains borrowed until DMA completion. Callers needing
    /// an in-flight overwrite or a subrectangle use [`Self::upload`].
    pub fn upload_linear_rgba_dma(&self, texture: &Texture, data: &[u8]) -> Result<()> {
        self.same(&texture.0.owner)?;
        self.poll()?;
        let [width, height] = texture.size().map(|n| n as usize);
        if texture.0.allocation.used()
            || texture.is_read_only()
            || texture.format() != TextureFormat::Rgba8
            || texture.0.storage != TargetStorage::Linear
            || texture.mip_count() != 1
            || texture.0.layout.row_stride_bytes != width * 4
            || data.len() != width * height * 4
        {
            return Err(Error::Invalid(
                "DMA upload requires unused packed RGBA8 storage",
            ));
        }
        sdk("sceDmacMemcpy(RGBA upload)", unsafe {
            sceDmacMemcpy(
                texture.0.allocation.ptr(),
                data.as_ptr().cast(),
                data.len() as u32,
            )
        })
    }
    /// Read-only sRGB sampling alias of one RGBA8 target allocation. Pixel bytes
    /// and their existing writer remain owned by the original texture. The
    /// alias is valid after an encoded write, and retains all native readers.
    pub fn srgb_texture_view(&self, texture: &Texture) -> Result<Texture> {
        self.same(&texture.0.owner)?;
        if texture.format() != TextureFormat::Rgba8
            || texture.mip_count() != 1
            || texture.0.macrocell.is_some()
        {
            return Err(Error::Invalid(
                "sRGB view requires an ordinary RGBA8 target",
            ));
        }
        let mut raw = texture.0.raw.get();
        sdk("sceGxmTextureSetGammaMode", unsafe {
            sceGxmTextureSetGammaMode(&mut raw, SCE_GXM_TEXTURE_GAMMA_BGR)
        })?;
        Ok(Texture(Rc::new(TextureInner {
            allocation: texture.0.allocation.clone(),
            raw: Cell::new(raw),
            size: texture.size(),
            format: TextureFormat::SrgbRgba8,
            layout: texture.0.layout,
            strided: texture.0.strided,
            read_only: true,
            storage: texture.0.storage,
            mip_count: 1,
            macrocell: None,
            owner: self.0.core.clone(),
        })))
    }

    /// Allocate a complete sampled chain; count includes the base level (SDK mipCount).
    /// Indexed textures accept exactly one level. Initialize them with
    /// [`Self::upload_mip_rows`] and [`Self::upload_indexed_palette`] before sampling.
    pub fn create_mip_texture(
        &self,
        size: [u32; 2],
        format: TextureFormat,
        count: u32,
        memory: super::TextureMemory,
    ) -> Result<Texture> {
        self.allocate_texture(size, format, None, false, count, memory)
    }
    /// Write rows of an ordinary uncompressed sampled mip texture after its readers finish.
    /// Source bytes are consumed synchronously; padding follows the native mip layout.
    /// For indexed textures, this updates index rows without changing the palette.
    pub fn upload_mip_rows(
        &self,
        t: &Texture,
        level: u32,
        row: u32,
        rows: u32,
        data: &[u8],
        stride: usize,
    ) -> Result<()> {
        self.same(&t.0.owner)?;
        let mip = layout::mip_layout(t.size(), t.format(), t.mip_count(), level)?;
        let packed = mip.size[0] as usize * t.format().pixel_bytes();
        if t.0.strided
            || t.is_read_only()
            || t.format().compressed()
            || rows == 0
            || row.checked_add(rows).is_none_or(|n| n > mip.size[1])
            || stride < packed
            || layout::upload_span(rows, stride, packed).is_none_or(|span| span > data.len())
        {
            return Err(Error::Invalid("mip upload rows"));
        }
        self.await_allocation(&t.0.allocation)?;
        for y in 0..rows as usize {
            t.0.allocation.write(
                mip.offset + (row as usize + y) * mip.layout.row_stride_bytes,
                &data[y * stride..y * stride + packed],
            );
        }
        Ok(())
    }
    /// Write a P8 texture's 256 premultiplied RGBA8 entries after its readers finish.
    /// This leaves the index rows unchanged.
    pub fn upload_indexed_palette(&self, t: &Texture, entries: &[u8; 1024]) -> Result<()> {
        self.same(&t.0.owner)?;
        if t.format() != TextureFormat::Indexed8Rgba || !t.0.allocation.writable() {
            return Err(Error::Invalid("indexed texture palette"));
        }
        self.await_allocation(&t.0.allocation)?;
        t.0.allocation
            .write(t.0.layout.bytes - layout::PALETTE_BYTES, entries);
        Ok(())
    }
    /// Allocate the exact storage and addressing reported by `target_layout`.
    pub fn create_target_texture(&self, size: [u32; 2], format: TargetFormat) -> Result<Texture> {
        self.create_target_texture_with_storage(size, format, self.0.core.config.target_storage)
    }
    /// Allocate an offscreen target using the exact `storage.layout` footprint.
    /// This overrides the context default for one allocation, allowing arbitrary
    /// PTLA rectangles to retain linear storage alongside tiled effect targets.
    pub fn create_target_texture_with_storage(
        &self,
        size: [u32; 2],
        format: TargetFormat,
        storage: TargetStorage,
    ) -> Result<Texture> {
        self.create_target_texture_with_memory(size, format, storage, super::TextureMemory::Cdram)
    }
    /// Allocate an offscreen target in CDRAM or uncached MAIN with the exact
    /// `storage.layout` footprint. Both locations support GXM rendering and
    /// PTLA copies; MAIN shares bandwidth with the CPU. Display buffers retain
    /// their dedicated CDRAM allocation. Submission leases and completion
    /// rules are identical for both locations.
    pub fn create_target_texture_with_memory(
        &self,
        size: [u32; 2],
        format: TargetFormat,
        storage: TargetStorage,
        memory: super::TextureMemory,
    ) -> Result<Texture> {
        self.allocate_texture(
            size,
            match format {
                TargetFormat::Rgba8 => TextureFormat::Rgba8,
                TargetFormat::Coverage8 => TextureFormat::Coverage8,
            },
            Some(storage),
            false,
            1,
            memory,
        )
    }
    pub(super) fn create_display_texture(&self, size: [u32; 2]) -> Result<Texture> {
        self.allocate_texture(
            size,
            TextureFormat::Rgba8,
            Some(TargetStorage::Linear),
            true,
            1,
            super::TextureMemory::Cdram,
        )
    }
    /// Reorder row-major BC blocks directly into final mapped Morton storage.
    pub fn create_bc_texture(
        &self,
        size: [u32; 2],
        format: TextureFormat,
        blocks: &[u8],
        memory: super::TextureMemory,
    ) -> Result<Texture> {
        if !format.compressed() {
            return Err(Error::Invalid("BC format"));
        }
        let texture = self.create_texture(size, format, memory)?;
        self.upload_bc_texture(&texture, blocks)?;
        Ok(texture)
    }
    /// Wait for this texture's users, then reorder BC blocks into its mapped storage.
    pub fn upload_bc_texture(&self, t: &Texture, blocks: &[u8]) -> Result<()> {
        self.same(&t.0.owner)?;
        if !t.0.format.compressed() || blocks.len() != t.0.layout.bytes {
            return Err(Error::Invalid("BC payload"));
        }
        self.await_allocation(&t.0.allocation)?;
        let dst = unsafe {
            core::slice::from_raw_parts_mut(t.0.allocation.ptr().cast(), t.0.layout.bytes)
        };
        let n = if matches!(
            t.format(),
            TextureFormat::Bc1Rgb | TextureFormat::SrgbBc1Rgb
        ) {
            8
        } else {
            16
        };
        for level in 0..t.mip_count() {
            let mip = layout::mip_layout(t.size(), t.format(), t.mip_count(), level)?;
            let range = mip.offset..mip.offset + mip.layout.bytes;
            layout::morton_bc(
                mip.size.map(|v| v.max(4)),
                n,
                &blocks[range.clone()],
                &mut dst[range],
            )?;
        }
        Ok(())
    }
    /// Copy offline GXM Morton BC blocks directly into mapped texture storage.
    /// Input must have the physical power-of-two extent reported by texture_layout.
    /// Waits only for this allocation's submitted users before overwriting it.
    pub fn upload_bc_morton_texture(&self, t: &Texture, blocks: &[u8]) -> Result<()> {
        self.same(&t.0.owner)?;
        if !t.0.format.compressed() || blocks.len() != t.0.layout.bytes {
            return Err(Error::Invalid("Morton BC payload"));
        }
        self.await_allocation(&t.0.allocation)?;
        t.0.allocation.write(0, blocks);
        Ok(())
    }
    /// Consume CPU rows before returning. In-flight linear textures use staged
    /// GPU copies ordered between fragment scenes. Tiled targets wait for their
    /// own users and scatter CPU rows into the configured tile layout.
    /// Packed YUV422 uploads require an even horizontal origin and width.
    pub fn upload(
        &self,
        t: &Texture,
        origin: [u32; 2],
        size: [u32; 2],
        data: &[u8],
        stride: usize,
    ) -> Result<()> {
        self.same(&t.0.owner)?;
        self.poll()?;
        let bpp = t.format().pixel_bytes();
        let row = size[0] as usize * bpp;
        if size.contains(&0)
            || t.is_read_only()
            || t.format().compressed()
            || !layout::texture_columns_aligned(t.format(), origin[0], size[0])
            || stride < row
            || layout::upload_span(size[1], stride, row).is_none_or(|span| span > data.len())
            || (0..2).any(|i| {
                origin[i]
                    .checked_add(size[i])
                    .is_none_or(|v| v > t.size()[i])
            })
        {
            return Err(Error::Invalid("texture upload bounds"));
        }
        if t.0.storage == TargetStorage::Tiled {
            // PTLA tiled transfers require aligned whole tiles, zero origins and
            // typed formats. Arbitrary CPU uploads instead wait for their own
            // users and scatter rows through the same layout as native readback.
            self.await_allocation(&t.0.allocation)?;
            for y in 0..size[1] as usize {
                let mut x = 0;
                while x < size[0] as usize {
                    let count =
                        t.0.storage
                            .row_run(origin[0] as usize + x, size[0] as usize - x);
                    let offset = t.0.storage.byte_offset(
                        origin[0] as usize + x,
                        origin[1] as usize + y,
                        t.0.layout.row_stride_bytes,
                        bpp,
                    );
                    t.0.allocation.write(
                        offset,
                        &data[y * stride + x * bpp..y * stride + (x + count) * bpp],
                    );
                    x += count;
                }
            }
            return Ok(());
        }
        if bpp == 3 || !t.0.allocation.used() {
            // PTLA has no raw 24-bit transfer mode.
            if bpp == 3 {
                self.await_allocation(&t.0.allocation)?;
            }
            for y in 0..size[1] as usize {
                t.0.allocation.write(
                    (origin[1] as usize + y) * t.0.layout.row_stride_bytes
                        + origin[0] as usize * bpp,
                    &data[y * stride..y * stride + row],
                );
            }
            return Ok(());
        }
        let stage_stride = row.next_multiple_of(4);
        let max_rows =
            (self.0.core.config.upload_staging_bytes as usize / stage_stride).min(size[1] as usize);
        if max_rows == 0 {
            return Err(Error::Budget {
                domain: "native upload row",
                requested: stage_stride as u64,
                limit: self.0.core.config.upload_staging_bytes,
            });
        }
        if max_rows < size[1] as usize {
            let mut y = 0usize;
            while y < size[1] as usize {
                let h = (size[1] as usize - y).min(max_rows);
                self.upload(
                    t,
                    [origin[0], origin[1] + y as u32],
                    [size[0], h as u32],
                    &data[y * stride..],
                    stride,
                )?;
                y += h;
            }
            return Ok(());
        }
        self.admit_staging(stage_stride * size[1] as usize)?;
        let stage = self.resource(|| {
            self.0
                .core
                .buffers
                .upload(stage_stride * size[1] as usize, 16)
        })?;
        for y in 0..size[1] as usize {
            stage.write(y * stage_stride, &data[y * stride..y * stride + row]);
        }
        self.transfer_upload(t, stage, origin, size, stage_stride, bpp)
    }
    fn transfer_upload(
        &self,
        t: &Texture,
        stage: Allocation,
        origin: [u32; 2],
        size: [u32; 2],
        stride: usize,
        bpp: usize,
    ) -> Result<()> {
        let mut s = self.0.state.borrow_mut();
        self.end_scene(&mut s)?;
        let (slot, n) = self.reserve_slot(&mut s)?;
        let format = match bpp {
            1 => SCE_GXM_TRANSFER_FORMAT_U8_R,
            2 => SCE_GXM_TRANSFER_FORMAT_RAW16,
            4 => SCE_GXM_TRANSFER_FORMAT_RAW32,
            8 => SCE_GXM_TRANSFER_FORMAT_RAW64,
            _ => return Err(Error::Invalid("transfer pixel width")),
        };
        let dest_stride = t.0.layout.row_stride_bytes;
        let rows = if stride > 32767 || dest_stride > 32767 {
            1
        } else if bpp == 8 {
            512
        } else {
            1024
        };
        let mut y = 0;
        while y < size[1] {
            let h = (size[1] - y).min(rows);
            let mut x = 0;
            while x < size[0] {
                let w = (size[0] - x).min(1024);
                let direct_row = rows == 1;
                let src = unsafe {
                    stage.ptr().cast::<u8>().add(if direct_row {
                        y as usize * stride + x as usize * bpp
                    } else {
                        0
                    })
                };
                let dst = unsafe {
                    t.0.allocation.ptr().cast::<u8>().add(if direct_row {
                        (origin[1] + y) as usize * dest_stride + (origin[0] + x) as usize * bpp
                    } else {
                        0
                    })
                };
                let last = x + w == size[0] && y + h == size[1];
                let code = unsafe {
                    sceGxmTransferCopy(
                        w,
                        h,
                        0,
                        0,
                        SCE_GXM_TRANSFER_COLORKEY_NONE,
                        format,
                        SCE_GXM_TRANSFER_LINEAR,
                        src.cast(),
                        if direct_row { 0 } else { x },
                        if direct_row { 0 } else { y },
                        if direct_row {
                            (w as usize * bpp) as i32
                        } else {
                            stride as i32
                        },
                        format,
                        SCE_GXM_TRANSFER_LINEAR,
                        dst.cast(),
                        if direct_row { 0 } else { origin[0] + x },
                        if direct_row { 0 } else { origin[1] + y },
                        if direct_row {
                            (w as usize * bpp) as i32
                        } else {
                            dest_stride as i32
                        },
                        core::ptr::null_mut(),
                        SCE_GXM_TRANSFER_FRAGMENT_SYNC,
                        if last { &n } else { core::ptr::null() },
                    )
                };
                self.command("sceGxmTransferCopy(upload)", code)?;
                x += w;
            }
            y += h;
        }
        let staging = stage.len();
        self.publish(
            &mut s,
            slot,
            n,
            std::vec![
                Lease::Allocation(stage),
                Lease::Allocation(t.0.allocation.clone())
            ],
            staging,
        );
        Ok(())
    }
    /// Prepare texture-control-word addressing for subsequent draws; strided targets clamp.
    pub fn set_repeat(&self, t: &Texture, repeat: [bool; 2]) -> Result<()> {
        self.same(&t.0.owner)?;
        if t.0.strided && repeat.iter().any(|v| *v) {
            return Err(Error::Invalid("strided render-target repeat"));
        }
        let mut raw = t.0.raw.get();
        let mode = |v| {
            if v {
                SCE_GXM_TEXTURE_ADDR_REPEAT
            } else {
                SCE_GXM_TEXTURE_ADDR_CLAMP
            }
        };
        sdk("texture U addressing", unsafe {
            sceGxmTextureSetUAddrMode(&mut raw, mode(repeat[0]))
        })?;
        sdk("texture V addressing", unsafe {
            sceGxmTextureSetVAddrMode(&mut raw, mode(repeat[1]))
        })?;
        t.0.raw.set(raw);
        Ok(())
    }
    /// Bind offscreen color storage to shared firmware scheduling backing.
    /// Ordered fragment scenes and transfer flags synchronize GPU access; fragment
    /// notifications retain storage until completion. Display sync objects belong
    /// only to the three context-owned scanout buffers.
    pub fn framebuffer(&self, t: &Texture) -> Result<Framebuffer> {
        self.framebuffer_encoded(t, SurfaceEncoding::Linear)
    }
    /// Bind RGBA8/BGRA8 storage with explicit writeback encoding. sRGB surfaces
    /// require `FragmentOutput::Srgb`; readback and texture views expose encoded
    /// bytes. Coverage8 supports only linear storage. Ownership matches `framebuffer`.
    pub fn framebuffer_encoded(
        &self,
        t: &Texture,
        encoding: SurfaceEncoding,
    ) -> Result<Framebuffer> {
        self.create_framebuffer(t, SurfaceKind::Offscreen, encoding)
    }
    /// Allocate single-sample depth/stencil planes initialized to the supplied
    /// values. Native load/store preserves these planes across scene boundaries.
    pub fn depth_stencil(&self, size: [u32; 2], depth: f32, stencil: u8) -> Result<DepthStencil> {
        self.check("depth/stencil creation")?;
        if !depth.is_finite() || !(0.0..=1.0).contains(&depth) {
            return Err(Error::Invalid("depth initialization (0..1)"));
        }
        let layout = depth_stencil_layout(size)?;
        let d = self.resource(|| {
            self.0.core.pixels.alloc(
                layout.depth_bytes,
                SCE_GXM_DEPTHSTENCIL_SURFACE_ALIGNMENT as usize,
            )
        })?;
        let s = self.resource(|| {
            self.0.core.pixels.alloc(
                layout.stencil_bytes,
                SCE_GXM_DEPTHSTENCIL_SURFACE_ALIGNMENT as usize,
            )
        })?;
        // SAFETY: fresh, exclusively owned mapped allocations cover every sample.
        unsafe {
            core::slice::from_raw_parts_mut(d.ptr().cast::<f32>(), layout.depth_bytes / 4)
                .fill(depth);
            core::ptr::write_bytes(s.ptr().cast::<u8>(), stencil, layout.stencil_bytes);
        }
        let mut surface = unsafe { core::mem::zeroed() };
        sdk("sceGxmDepthStencilSurfaceInit", unsafe {
            sceGxmDepthStencilSurfaceInit(
                &mut surface,
                SCE_GXM_DEPTH_STENCIL_FORMAT_DF32_S8,
                SCE_GXM_DEPTH_STENCIL_SURFACE_TILED,
                layout.stride,
                d.ptr().cast(),
                s.ptr().cast(),
            )
        })?;
        // SAFETY: initialized surface and both mapped planes outlive native use.
        unsafe {
            sceGxmDepthStencilSurfaceSetForceLoadMode(
                &mut surface,
                SCE_GXM_DEPTH_STENCIL_FORCE_LOAD_ENABLED,
            );
            sceGxmDepthStencilSurfaceSetForceStoreMode(
                &mut surface,
                SCE_GXM_DEPTH_STENCIL_FORCE_STORE_ENABLED,
            );
        }
        Ok(DepthStencil(Rc::new(DepthStencilInner {
            depth: d,
            stencil: s,
            surface,
            size,
            owner: self.0.core.clone(),
        })))
    }
    /// Attach independently owned depth/stencil storage to an offscreen color
    /// surface of the same logical size. Both remain retained through completion.
    pub fn framebuffer_with_depth_stencil(
        &self,
        t: &Texture,
        depth: &DepthStencil,
        encoding: SurfaceEncoding,
    ) -> Result<Framebuffer> {
        self.same(&depth.0.owner)?;
        if t.0.macrocell.is_some() {
            return Err(Error::Unsupported("depth/stencil on a macrotile cell"));
        }
        if t.size() != depth.size() {
            return Err(Error::Invalid("depth/stencil attachment extent"));
        }
        let mut framebuffer = self.create_framebuffer(t, SurfaceKind::Offscreen, encoding)?;
        Rc::get_mut(&mut framebuffer.0)
            .expect("new framebuffer")
            .depth_stencil = Some(depth.clone());
        Ok(framebuffer)
    }
    /// Fill complete planes after waiting for their real GPU users. Either plane
    /// may be preserved. Partial or masked clears belong in a rendering program.
    pub fn clear_depth_stencil(
        &self,
        target: &DepthStencil,
        depth: Option<f32>,
        stencil: Option<u8>,
    ) -> Result<()> {
        self.same(&target.0.owner)?;
        if depth.is_some_and(|d| !d.is_finite() || !(0.0..=1.0).contains(&d)) {
            return Err(Error::Invalid("depth clear (0..1)"));
        }
        if let Some(value) = depth {
            self.await_allocation(&target.0.depth)?;
            // SAFETY: completion drained all GPU readers/writers of this plane.
            unsafe {
                core::slice::from_raw_parts_mut(
                    target.0.depth.ptr().cast::<f32>(),
                    target.0.depth.len() / 4,
                )
                .fill(value);
            }
        }
        if let Some(value) = stencil {
            self.await_allocation(&target.0.stencil)?;
            // SAFETY: completion drained all GPU readers/writers of this plane.
            unsafe {
                core::ptr::write_bytes(
                    target.0.stencil.ptr().cast::<u8>(),
                    value,
                    target.0.stencil.len(),
                );
            }
        }
        Ok(())
    }
    pub(super) fn create_framebuffer(
        &self,
        t: &Texture,
        kind: SurfaceKind,
        encoding: SurfaceEncoding,
    ) -> Result<Framebuffer> {
        self.same(&t.0.owner)?;
        if t.0.macrocell.is_some() {
            return Err(Error::Invalid("use the owning macrotile cell framebuffer"));
        }
        if t.is_read_only() {
            return Err(Error::Invalid("read-only texture framebuffer"));
        }
        if encoding == SurfaceEncoding::Srgb
            && !matches!(
                t.format(),
                TextureFormat::Rgba8 | TextureFormat::Bgra8 | TextureFormat::SrgbRgba8
            )
        {
            return Err(Error::Unsupported("sRGB color surface format"));
        }
        let format = match t.format() {
            TextureFormat::Rgba8 | TextureFormat::SrgbRgba8 => SCE_GXM_COLOR_FORMAT_A8B8G8R8,
            TextureFormat::Bgra8 => SCE_GXM_COLOR_FORMAT_A8R8G8B8,
            TextureFormat::Coverage8 => SCE_GXM_COLOR_FORMAT_U8_A,
            _ => return Err(Error::Unsupported("framebuffer color format")),
        };
        let target_format = if t.format() == TextureFormat::Coverage8 {
            TargetFormat::Coverage8
        } else {
            TargetFormat::Rgba8
        };
        let bytes = self
            .target_footprint(t.size(), target_format)?
            .render_target_driver_bytes
            .unwrap();
        let target = self.resource(|| {
            super::render_targets::Pool::get_or_create(&self.0.targets, t.size(), bytes, |size| {
                RenderTarget::new(&self.0.core, size)
            })
        })?;
        let mut surface = unsafe { core::mem::zeroed() };
        sdk("sceGxmColorSurfaceInit", unsafe {
            sceGxmColorSurfaceInit(
                &mut surface,
                format,
                if t.0.storage == TargetStorage::Tiled {
                    SCE_GXM_COLOR_SURFACE_TILED
                } else {
                    SCE_GXM_COLOR_SURFACE_LINEAR
                },
                SCE_GXM_COLOR_SURFACE_SCALE_NONE,
                if encoding == SurfaceEncoding::Srgb {
                    SCE_GXM_OUTPUT_REGISTER_SIZE_64BIT
                } else {
                    SCE_GXM_OUTPUT_REGISTER_SIZE_32BIT
                },
                t.size()[0],
                t.size()[1],
                (t.0.layout.row_stride_bytes / t.format().pixel_bytes()) as u32,
                t.0.allocation.ptr().cast(),
            )
        })?;
        if encoding == SurfaceEncoding::Srgb {
            // SAFETY: the initialized RGBA8/BGRA8 surface uses half4
            // registers. RGB conversion occurs only when its tiles are stored.
            sdk("sceGxmColorSurfaceSetGammaMode", unsafe {
                sceGxmColorSurfaceSetGammaMode(&mut surface, SCE_GXM_COLOR_SURFACE_GAMMA_BGR)
            })?;
        }
        let sync = DisplaySync::new(kind, &self.0.core.fault)?;
        Ok(Framebuffer(
            Rc::new(FramebufferInner {
                texture: t.clone(),
                target,
                surface,
                encoding,
                depth_stencil: None,
                sync,
                owner: self.0.core.clone(),
            }),
            None,
        ))
    }
    /// Upload immutable interleaved f32 geometry; stride and attribute offsets use floats.
    pub fn vertex_buffer(
        &self,
        data: &[f32],
        stride: u32,
        attributes: &[VertexAttribute],
    ) -> Result<VertexBuffer> {
        self.check("vertex creation")?;
        if stride == 0
            || stride > 16383
            || !data.len().is_multiple_of(stride as usize)
            || attributes.iter().any(|a| {
                a.components == 0
                    || a.components > 4
                    || a.location >= 16
                    || a.offset
                        .checked_add(a.components)
                        .is_none_or(|v| v > stride)
            })
        {
            return Err(Error::Invalid("vertex layout"));
        }
        let allocation = self.resource(|| {
            self.0
                .core
                .buffers
                .alloc(core::mem::size_of_val(data).max(4), 16)
        })?;
        allocation.write(0, bytes(data));
        Ok(VertexBuffer {
            allocation,
            count: data.len() / stride as usize,
            stride,
            attributes: attributes.to_vec(),
            owner: self.0.core.clone(),
        })
    }
    fn indices(
        &self,
        data: &[u8],
        count: usize,
        width: usize,
        maximum: u32,
    ) -> Result<IndexBuffer> {
        self.check("index creation")?;
        let allocation = self.resource(|| self.0.core.buffers.alloc(data.len().max(4), 4))?;
        allocation.write(0, data);
        Ok(IndexBuffer {
            allocation,
            count,
            width,
            maximum,
            owner: self.0.core.clone(),
        })
    }
    /// Upload immutable u32 triangle elements.
    pub fn index_buffer(&self, i: &[u32]) -> Result<IndexBuffer> {
        self.indices(bytes(i), i.len(), 4, i.iter().copied().max().unwrap_or(0))
    }
    /// Upload immutable u16 triangle elements.
    pub fn index_buffer_u16(&self, i: &[u16]) -> Result<IndexBuffer> {
        self.indices(
            bytes(i),
            i.len(),
            2,
            u32::from(i.iter().copied().max().unwrap_or(0)),
        )
    }
    /// Replace complete vertices within the original capacity after GPU readers retire.
    pub fn update_vertices(&self, b: &mut VertexBuffer, data: &[f32]) -> Result<()> {
        self.same(&b.owner)?;
        self.poll()?;
        if b.allocation.used()
            || !data.len().is_multiple_of(b.stride as usize)
            || core::mem::size_of_val(data) > b.allocation.len()
        {
            return Err(Error::Invalid(
                "vertex replacement extent or active GPU reader",
            ));
        }
        b.allocation.write(0, bytes(data));
        b.count = data.len() / b.stride as usize;
        Ok(())
    }
    /// Update complete active vertices. `first_vertex` uses vertices, not floats.
    /// A buffer remains immutable while a submitted draw owns its allocation.
    pub fn update_vertex_range(
        &self,
        b: &mut VertexBuffer,
        first_vertex: usize,
        data: &[f32],
    ) -> Result<()> {
        self.same(&b.owner)?;
        self.poll()?;
        let stride = b.stride as usize;
        if b.allocation.used()
            || !data.len().is_multiple_of(stride)
            || first_vertex
                .checked_add(data.len() / stride)
                .is_none_or(|end| end > b.count)
        {
            return Err(Error::Invalid("vertex update extent or active GPU reader"));
        }
        b.allocation.write(first_vertex * stride * 4, bytes(data));
        Ok(())
    }
    fn update_index_bytes(
        &self,
        b: &mut IndexBuffer,
        offset: usize,
        data: &[u8],
        width: usize,
        maximum: u32,
    ) -> Result<()> {
        self.same(&b.owner)?;
        self.poll()?;
        if b.width != width
            || b.allocation.used()
            || offset
                .checked_add(data.len() / width)
                .is_none_or(|n| n > b.count)
        {
            return Err(Error::Invalid("index update extent or active GPU reader"));
        }
        b.allocation.write(offset * width, data);
        b.maximum = b.maximum.max(maximum);
        Ok(())
    }
    /// Update active u32 indices at an element offset after all readers retire.
    pub fn update_index_range(&self, b: &mut IndexBuffer, offset: usize, i: &[u32]) -> Result<()> {
        self.update_index_bytes(b, offset, bytes(i), 4, i.iter().copied().max().unwrap_or(0))
    }
    /// Update active u16 indices at an element offset after all readers retire.
    pub fn update_index_range_u16(
        &self,
        b: &mut IndexBuffer,
        offset: usize,
        i: &[u16],
    ) -> Result<()> {
        self.update_index_bytes(
            b,
            offset,
            bytes(i),
            2,
            u32::from(i.iter().copied().max().unwrap_or(0)),
        )
    }
    /// Replace active u32 elements within completed storage of the original width.
    pub fn update_indices(&self, b: &mut IndexBuffer, i: &[u32]) -> Result<()> {
        self.replace_indices(b, bytes(i), 4, i.iter().copied().max().unwrap_or(0))
    }
    /// Replace active u16 elements within completed storage of the original width.
    pub fn update_indices_u16(&self, b: &mut IndexBuffer, i: &[u16]) -> Result<()> {
        self.replace_indices(
            b,
            bytes(i),
            2,
            u32::from(i.iter().copied().max().unwrap_or(0)),
        )
    }
    fn replace_indices(
        &self,
        b: &mut IndexBuffer,
        data: &[u8],
        width: usize,
        maximum: u32,
    ) -> Result<()> {
        self.same(&b.owner)?;
        self.poll()?;
        if b.width != width || b.allocation.used() || data.len() > b.allocation.len() {
            return Err(Error::Invalid(
                "index replacement extent or active GPU reader",
            ));
        }
        b.allocation.write(0, data);
        b.count = data.len() / width;
        b.maximum = maximum;
        Ok(())
    }
    /// Copy consecutive top-left visible RGBA rows after this target's users complete.
    /// `first_row` and the number of rows in `output` must fit the target.
    /// Large, tightly packed linear spans use synchronous DMA into caller-owned
    /// CPU storage. Padded/tiled rows use layout-aware CPU copies. Both paths
    /// return only after the output bytes are available; SDK failures propagate.
    pub fn read_rgba(&self, target: &Framebuffer, first_row: u32, output: &mut [u8]) -> Result<()> {
        let width = target.size()[0];
        let row = width as usize * 4;
        if row == 0 || !output.len().is_multiple_of(row) {
            return Err(Error::Invalid("capture extent"));
        }
        let rows =
            u32::try_from(output.len() / row).map_err(|_| Error::Invalid("capture extent"))?;
        self.read_rgba_rect(target, [0, first_row], [width, rows], output)
    }

    /// Read a top-left RGBA8 rectangle into tightly packed caller storage.
    /// `output` is exactly `width * height * 4` bytes. This closes any scene
    /// using the target and waits for its submitted users before copying.
    /// All four stored channels are preserved, including the target's alpha.
    pub fn read_rgba_rect(
        &self,
        target: &Framebuffer,
        origin: [u32; 2],
        size: [u32; 2],
        output: &mut [u8],
    ) -> Result<()> {
        self.same(&target.0.owner)?;
        if target.texture().format() != TextureFormat::Rgba8
            || size[0] == 0
            || (0..2).any(|axis| {
                origin[axis]
                    .checked_add(size[axis])
                    .is_none_or(|end| end > target.size()[axis])
            })
            || output.len() != size[0] as usize * size[1] as usize * 4
        {
            return Err(Error::Invalid("capture extent"));
        }
        let t = &target.0.texture;
        self.await_allocation(&t.0.allocation)?;
        // SAFETY: this context owns the mapped allocation and all submitted
        // users have completed. Layout offsets stay within its charged payload.
        let source = unsafe {
            core::slice::from_raw_parts(t.0.allocation.ptr().cast::<u8>(), t.0.layout.bytes)
        };
        let row = size[0] as usize * 4;
        if t.0.storage == TargetStorage::Linear
            && t.0.layout.row_stride_bytes == row
            && origin[0] == 0
            && output.len() >= 32 << 10
        {
            let begin = origin[1] as usize * row;
            let source = &source[begin..begin + output.len()];
            // SAFETY: the native target has completed; the source owner and
            // exclusive destination borrow remain live through synchronous DMA.
            // This is the same cached-CPU destination contract used by video.
            return sdk("sceDmacMemcpy(read_rgba)", unsafe {
                sceDmacMemcpy(
                    output.as_mut_ptr().cast(),
                    source.as_ptr().cast(),
                    output.len() as u32,
                )
            });
        }
        t.0.storage.copy_rgba_rect(
            source,
            t.0.layout.row_stride_bytes,
            origin.map(|n| n as usize),
            size[0] as usize,
            output,
        );
        Ok(())
    }
}
