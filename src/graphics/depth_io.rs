//! CPU transfers of the native scanline-ordered 32-by-32 depth tiles.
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
        return Err(Error::Invalid("depth sample region"));
    }
    Ok(())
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
    /// spacing in attachment pixels. This supports downsampling directly into
    /// caller-owned storage without allocating a full-resolution intermediate.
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
        self.await_allocation(&target.0.depth)?;
        // SAFETY: the same owner and completion boundary as upload_depth; every
        // selected sample was validated against the logical attachment above.
        let source = unsafe {
            core::slice::from_raw_parts(target.0.depth.ptr().cast::<f32>(), layout.depth_bytes / 4)
        };
        for (i, dest) in output.iter_mut().enumerate() {
            let x = i as u32 % size[0];
            let y = i as u32 / size[0];
            let position = [origin[0] + x * step[0], origin[1] + y * step[1]];
            *dest = source[layout.sample_offset(position).unwrap()];
        }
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
}
