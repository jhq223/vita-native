//! Immutable F32 texture metadata sharing the existing tiled depth allocation.
use super::types::Result;
use super::{memory::sdk, resources::TextureInner, *};
use std::{cell::Cell, rc::Rc};
use vitasdk_sys::*;

impl Context {
    /// Create a read-only nearest-sampled F32 view of the existing depth plane.
    /// The descriptor shares the exact allocation identity: submitted texture
    /// readers retain the plane and CPU depth updates wait for those readers.
    /// No pixel memory is copied or allocated. Ordered scenes store DF32 before
    /// later sampling; sampling a plane attached to the same scene is rejected.
    /// The stencil plane and floating-point depth representation are preserved.
    /// Shader queries must explicitly retain F32 precision (for example,
    /// Cg `tex2D<float4>`); an ordinary query can compile to an F16 result.
    /// The texture's size includes complete 32x32 edge tiles; use the depth
    /// attachment's logical size to select the visible region within that view.
    pub fn depth_texture(&self, depth: &DepthStencil) -> Result<Texture> {
        self.same(&depth.0.owner)?;
        let layout = depth_stencil_layout(depth.size())?;
        let size = [layout.stride, layout.rows];
        let mut raw = unsafe { core::mem::zeroed() };
        // SAFETY: descriptor dimensions and tiled stride describe the complete
        // live DF32 allocation, retained with the same Allocation owner below.
        sdk("sceGxmTextureInitTiled(depth view)", unsafe {
            sceGxmTextureInitTiled(
                &mut raw,
                depth.0.depth.ptr().cast(),
                SCE_GXM_TEXTURE_FORMAT_F32_111R,
                size[0],
                size[1],
                1,
            )
        })?;
        sdk("depth view U clamp", unsafe {
            sceGxmTextureSetUAddrMode(&mut raw, SCE_GXM_TEXTURE_ADDR_CLAMP)
        })?;
        sdk("depth view V clamp", unsafe {
            sceGxmTextureSetVAddrMode(&mut raw, SCE_GXM_TEXTURE_ADDR_CLAMP)
        })?;
        sdk("depth view point minification", unsafe {
            sceGxmTextureSetMinFilter(&mut raw, SCE_GXM_TEXTURE_FILTER_POINT)
        })?;
        sdk("depth view point magnification", unsafe {
            sceGxmTextureSetMagFilter(&mut raw, SCE_GXM_TEXTURE_FILTER_POINT)
        })?;
        Ok(Texture(Rc::new(TextureInner {
            allocation: depth.0.depth.clone(),
            raw: Cell::new(raw),
            size,
            format: TextureFormat::R32Float,
            layout: TextureLayout {
                bytes: layout.depth_bytes,
                row_stride_bytes: layout.stride as usize * 4,
            },
            strided: true,
            read_only: true,
            storage: TargetStorage::Tiled,
            mip_count: 1,
            macrocell: None,
            owner: self.0.core.clone(),
        })))
    }
}
