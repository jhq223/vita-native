//! CPU transfers of native scanline-ordered 32-by-32 depth/stencil tiles.
#[cfg(any(target_os = "vita", test))]
use super::{Error, types::Result};

#[cfg(any(target_os = "vita", test))]
fn sample_region(
    extent: [u32; 2],
    origin: [u32; 2],
    size: [u32; 2],
    step: [u32; 2],
    output_len: usize,
) -> Result<()> {
    if size.contains(&0)
        || step.contains(&0)
        || (size[0] as usize).checked_mul(size[1] as usize) != Some(output_len)
        || (0..2).any(|i| {
            (size[i] - 1)
                .checked_mul(step[i])
                .and_then(|n| origin[i].checked_add(n))
                .is_none_or(|end| end >= extent[i])
        })
    {
        return Err(Error::Invalid("depth/stencil sample region"));
    }
    Ok(())
}

#[cfg(any(target_os = "vita", test))]
fn sample_grid<T: Copy>(
    layout: super::DepthStencilLayout,
    origin: [u32; 2],
    size: [u32; 2],
    step: [u32; 2],
    source: &[T],
    output: &mut [T],
) {
    for (row_index, row) in output.chunks_exact_mut(size[0] as usize).enumerate() {
        let y = origin[1] as usize + row_index * step[1] as usize;
        let row_offset = (y / 32) * layout.stride as usize * 32 + (y % 32) * 32;
        for (column_index, dest) in row.iter_mut().enumerate() {
            let x = origin[0] as usize + column_index * step[0] as usize;
            *dest = source[row_offset + (x / 32) * 1024 + x % 32];
        }
    }
}

#[cfg(target_os = "vita")]
impl super::Context {
    /// Consume normalized floating-point depth rows synchronously. `stride` is
    /// measured in source samples and may include padding. All supplied visible
    /// samples must be finite and in 0..=1. The selected rectangle must fit the
    /// logical attachment. Waits for this depth plane's actual GPU users before
    /// updating its tiled allocation; the stencil plane is preserved.
    pub fn upload_depth(
        &self,
        target: &super::DepthStencil,
        origin: [u32; 2],
        size: [u32; 2],
        data: &[f32],
        stride: usize,
    ) -> Result<()> {
        self.same(&target.0.owner)?;
        let width = size[0] as usize;
        if size.contains(&0)
            || (0..2).any(|i| {
                origin[i]
                    .checked_add(size[i])
                    .is_none_or(|end| end > target.size()[i])
            })
            || stride < width
            || super::layout::upload_span(size[1], stride, width).is_none_or(|n| n > data.len())
        {
            return Err(Error::Invalid("depth upload region"));
        }
        for row in 0..size[1] as usize {
            if data[row * stride..row * stride + width]
                .iter()
                .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
            {
                return Err(Error::Invalid("depth upload sample (0..1)"));
            }
        }
        let layout = super::depth_stencil_layout(target.size())?;
        self.await_allocation(&target.0.depth)?;
        // SAFETY: the owning context has drained all GPU users. The validated
        // rectangle and layout offsets stay inside this live allocation.
        let dest = unsafe {
            core::slice::from_raw_parts_mut(
                target.0.depth.ptr().cast::<f32>(),
                layout.depth_bytes / 4,
            )
        };
        for y in 0..size[1] as usize {
            let mut x = 0;
            while x < width {
                let count = (width - x).min(32 - (origin[0] as usize + x) % 32);
                let offset = layout
                    .sample_offset([origin[0] + x as u32, origin[1] + y as u32])
                    .unwrap();
                dest[offset..offset + count]
                    .copy_from_slice(&data[y * stride + x..y * stride + x + count]);
                x += count;
            }
        }
        Ok(())
    }

    /// Read a packed grid of normalized depth samples after this plane's GPU
    /// users complete. `size` counts output samples and `step` selects their
    /// spacing in attachment pixels. The output contains only selected samples;
    /// temporary cached storage holds a DMA copy of the complete native tiles.
    /// Use `read_depth_samples_with_scratch` to reuse that storage across calls.
    /// The last selected pixel must fit the attachment's logical extent.
    pub fn read_depth_samples(
        &self,
        target: &super::DepthStencil,
        origin: [u32; 2],
        size: [u32; 2],
        step: [u32; 2],
        output: &mut [f32],
    ) -> Result<()> {
        self.same(&target.0.owner)?;
        sample_region(target.size(), origin, size, step, output.len())?;
        let layout = super::depth_stencil_layout(target.size())?;
        let mut scratch = std::vec![0.0; layout.depth_bytes / 4];
        self.read_depth_samples_with_scratch(target, origin, size, step, &mut scratch, output)
    }

    /// Read a packed sample grid through reusable, caller-owned cached MAIN
    /// storage. `scratch` must hold the complete padded floating-point plane
    /// reported by `depth_stencil_layout`; the output grid follows
    /// `read_depth_samples`. A synchronous DMA first copies CDRAM tiles into
    /// scratch, then CPU sampling accesses that cached copy. The method returns
    /// after both buffers are CPU-visible and preserves original SDK errors.
    pub fn read_depth_samples_with_scratch(
        &self,
        target: &super::DepthStencil,
        origin: [u32; 2],
        size: [u32; 2],
        step: [u32; 2],
        scratch: &mut [f32],
        output: &mut [f32],
    ) -> Result<()> {
        self.same(&target.0.owner)?;
        sample_region(target.size(), origin, size, step, output.len())?;
        let layout = super::depth_stencil_layout(target.size())?;
        if scratch.len() < layout.depth_bytes / 4 {
            return Err(Error::Invalid("depth readback scratch extent"));
        }
        self.await_allocation(&target.0.depth)?;
        // SAFETY: all GPU users completed, the source owns the complete padded
        // plane, and the exclusive typed destination covers it with f32 alignment.
        // sceDmacMemcpy uses the same cached-CPU destination contract as read_rgba.
        super::memory::sdk("sceDmacMemcpy(read_depth_samples)", unsafe {
            vitasdk_sys::sceDmacMemcpy(
                scratch.as_mut_ptr().cast(),
                target.0.depth.ptr().cast(),
                layout.depth_bytes as u32,
            )
        })?;
        sample_grid(layout, origin, size, step, scratch, output);
        Ok(())
    }

    /// Read an eight-bit stencil sample grid through reusable cached MAIN
    /// storage. The grid follows `read_depth_samples`; `scratch` must hold
    /// `depth_stencil_layout(target.size())?.stencil_bytes` bytes. Waits for
    /// the stencil plane's GPU users before DMA and preserves the depth plane.
    pub fn read_stencil_samples_with_scratch(
        &self,
        target: &super::DepthStencil,
        origin: [u32; 2],
        size: [u32; 2],
        step: [u32; 2],
        scratch: &mut [u8],
        output: &mut [u8],
    ) -> Result<()> {
        self.same(&target.0.owner)?;
        sample_region(target.size(), origin, size, step, output.len())?;
        let layout = super::depth_stencil_layout(target.size())?;
        if scratch.len() < layout.stencil_bytes {
            return Err(Error::Invalid("stencil readback scratch extent"));
        }
        self.await_allocation(&target.0.stencil)?;
        // SAFETY: all stencil users completed, the source owns the complete
        // padded plane, and the exclusive destination covers every copied byte.
        super::memory::sdk("sceDmacMemcpy(read_stencil_samples)", unsafe {
            vitasdk_sys::sceDmacMemcpy(
                scratch.as_mut_ptr().cast(),
                target.0.stencil.ptr().cast(),
                layout.stencil_bytes as u32,
            )
        })?;
        sample_grid(layout, origin, size, step, scratch, output);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_grids_validate_last_selected_pixel_and_overflow() {
        assert!(sample_region([960, 544], [0, 0], [480, 272], [2, 2], 480 * 272).is_ok());
        assert!(sample_region([65, 33], [32, 32], [33, 1], [1, 1], 33).is_ok());
        assert!(sample_region([65, 33], [33, 32], [33, 1], [1, 1], 33).is_err());
        assert!(sample_region([65, 33], [0, 0], [2, 1], [u32::MAX, 1], 2).is_err());
        assert!(sample_region([65, 33], [0, 0], [2, 1], [0, 1], 2).is_err());
        assert!(sample_region([65, 33], [0, 0], [2, 1], [1, 1], 3).is_err());
    }

    #[test]
    fn cached_grid_sampling_crosses_horizontal_and_vertical_tile_boundaries() {
        let layout = super::super::depth_stencil_layout([65, 35]).unwrap();
        let mut tiles = vec![0.0; layout.depth_bytes / 4];
        for y in 0..layout.rows {
            for x in 0..layout.stride {
                tiles[layout.sample_offset([x, y]).unwrap()] = (1000 * y + x) as f32;
            }
        }
        let mut output = [0.0; 34];
        sample_grid(layout, [31, 31], [17, 2], [2, 2], &tiles, &mut output);
        for (y, row) in output.as_chunks::<17>().0.iter().enumerate() {
            for (x, value) in row.iter().enumerate() {
                assert_eq!(*value, (1000 * (31 + 2 * y) + 31 + 2 * x) as f32);
            }
        }
    }

    #[test]
    fn stencil_grid_selects_odd_native_centers_in_partial_edge_tiles() {
        let layout = super::super::depth_stencil_layout([66, 34]).unwrap();
        let mut tiles = vec![0; layout.stencil_bytes];
        for y in 0..34 {
            for x in 0..66 {
                tiles[layout.sample_offset([x, y]).unwrap()] = (x ^ (y * 3)) as u8;
            }
        }
        let mut output = [0; 33 * 17];
        sample_grid(layout, [1, 1], [33, 17], [2, 2], &tiles, &mut output);
        for (i, &value) in output.iter().enumerate() {
            let x = i % 33 * 2 + 1;
            let y = i / 33 * 2 + 1;
            assert_eq!(value, (x ^ (y * 3)) as u8);
        }
    }
}
