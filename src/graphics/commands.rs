//! Ordered direct GXM draw records with exact fragment clipping.
use super::types::Result;
use super::{
    device::{BoundProgram, Clear, Lease, Recording},
    timing::Call,
    *,
};
use std::{ops::Range, prelude::v1::*, rc::Rc};
use vitasdk_sys::*;
/// Per-instance vertex stream and record range attached to a draw.
pub struct DrawInstances<'a> {
    /// Immutable stream matching the program's instance layout.
    pub vertices: &'a VertexBuffer,
    /// Half-open records within this buffer, at most 65,535 per draw. The stream
    /// starts at this range's first record; base mesh indices wrap per instance.
    pub range: Range<u32>,
}
/// One fully specified direct device draw. Scissor uses top-left x/y/width/height.
pub struct Draw<'a> {
    /// Physical output or the current process scanout buffer.
    pub target: Target<'a>,
    /// Raster viewport extent in pixels (1..=4096 on each axis).
    /// Ordinary targets permit a viewport larger than their physical storage;
    /// scissor coverage is intersected with both extents. Macrotile draws retain
    /// their cell's logical extent as the viewport limit.
    pub size: [u32; 2],
    /// Prepared GXP variants and reflected interface.
    pub program: &'a Program,
    /// Immutable interleaved float input.
    pub vertices: &'a VertexBuffer,
    /// Optional ordered instances, required exactly when the program declares
    /// an instance stream. The base mesh range must contain complete triangles.
    pub instances: Option<DrawInstances<'a>>,
    /// Optional elements; absent input uses bounded reusable sequential indices.
    pub indices: Option<&'a IndexBuffer>,
    /// Half-open element or sequential-vertex range.
    pub range: Range<u32>,
    /// Fragment texture units in compiled TEXUNIT order, covering every declared sampler.
    pub textures: &'a [&'a Texture],
    /// Complete numeric/fixed-sampler values for this draw.
    pub uniforms: &'a [UniformValue<'a>],
    /// Prepared output-combination variant.
    pub blend: Blend,
    /// Optional half-open top-left x/y/width/height rectangle. Internal edges
    /// need 32-pixel alignment unless the program declares a clip uniform.
    pub scissor: Option<[u32; 4]>,
}
impl Context {
    pub(super) fn init_clear(&self, clear: ClearProgram<'_>) -> Result<()> {
        let create = |output| {
            self.create_program_variants(
                ProgramDescriptor {
                    output,
                    vertex: clear.vertex,
                    fragment: clear.fragment,
                    bindings: &[AttributeBinding {
                        location: 0,
                        name: clear.position_attribute,
                    }],
                    stride: 2,
                    attributes: &[VertexAttribute {
                        location: 0,
                        components: 2,
                        offset: 0,
                    }],
                    instance: None,
                    clip_uniform: clear.clip_uniform,
                },
                &[Blend::Replace],
            )
        };
        let programs = [
            create(FragmentOutput::Patched)?,
            create(FragmentOutput::Srgb)?,
        ];
        let color = |program: &Program| {
            program
                .uniform(clear.color_uniform)
                .ok_or(Error::Invalid("clear color uniform"))
        };
        let colors = [color(&programs[0])?, color(&programs[1])?];
        let vertices = self.vertex_buffer(
            &[-1., -1., 3., -1., -1., 3.],
            2,
            &[VertexAttribute {
                location: 0,
                components: 2,
                offset: 0,
            }],
        )?;
        *self.0.clear.borrow_mut() = Some(Clear {
            programs,
            vertices,
            colors,
        });
        Ok(())
    }
    fn target(&self, target: Target<'_>) -> Result<Framebuffer> {
        match target {
            Target::Framebuffer(f) => {
                self.same(&f.0.owner)?;
                Ok(f.clone())
            }
            Target::Screen => {
                let s = self.0.state.borrow();
                Ok(self.0.screens.borrow()[s.screen].clone())
            }
        }
    }
    fn begin(&self, target: Framebuffer, size: [u32; 2]) -> Result<()> {
        let mut s = self.0.state.borrow_mut();
        if let Some(recording) = &mut s.recording {
            let same_macrotile = match (recording.target.macrocell(), target.macrocell()) {
                (Some(previous), Some(next)) => next.follows(previous)?,
                _ => false,
            };
            if (Rc::ptr_eq(&recording.target.0, &target.0) && recording.target.1 == target.1)
                || same_macrotile
            {
                self.viewport(target.origin(), size);
                recording.size = size;
                if same_macrotile {
                    Self::retain(
                        recording,
                        Lease::Allocation(target.0.texture.0.allocation.clone()),
                    );
                    Self::retain(recording, Lease::Target(target.clone()));
                    recording.target = target;
                }
                return Ok(());
            }
        }
        self.end_scene(&mut s)?;
        let (slot, n) = self.reserve_slot(&mut s)?;
        let end = target
            .1
            .map_or_else(|| target.size(), |region| region.end());
        let region = SceGxmValidRegion {
            xMax: end[0] - 1,
            yMax: end[1] - 1,
        };
        let code = self.0.timing.measure(Call::SceneBegin, || unsafe {
            sceGxmBeginScene(
                self.0.core.native.context,
                SCE_GXM_SCENE_FRAGMENT_TRANSFER_SYNC,
                target.0.target.raw,
                if target.macrocell().is_some() {
                    core::ptr::null()
                } else {
                    &region
                },
                core::ptr::null_mut(),
                // Fragment scenes execute in order; transfer flags above establish
                // transfer dependencies. This object only gates display queue access.
                target.0.sync.raw(),
                &target.0.surface,
                target
                    .0
                    .depth_stencil
                    .as_ref()
                    .map_or(core::ptr::null(), |d| &d.0.surface),
            )
        });
        let allocation = target.0.texture.0.allocation.clone();
        let origin = target.origin();
        let mut leases = std::vec![Lease::Allocation(allocation), Lease::Target(target.clone())];
        if let Some(depth) = &target.0.depth_stencil {
            leases.push(Lease::Allocation(depth.0.depth.clone()));
            leases.push(Lease::Allocation(depth.0.stencil.clone()));
        }
        s.recording = Some(Recording {
            target: target.clone(),
            leases,
            slot,
            notification: n.value,
            size,
            #[cfg(feature = "profiling")]
            work: super::SceneWork::default(),
        });
        self.command("sceGxmBeginScene", code)?;
        self.0.bindings.borrow_mut().begin_scene();
        self.viewport(origin, size);
        Ok(())
    }
    fn viewport(&self, origin: [u32; 2], size: [u32; 2]) {
        if !self.0.bindings.borrow_mut().viewport(origin, size) {
            return;
        }
        // SAFETY: recording owns a live immediate context. Viewport changes are
        // scene state; the valid region and color-surface clip retain storage bounds.
        unsafe {
            let c = self.0.core.native.context;
            sceGxmSetViewport(
                c,
                origin[0] as f32 + size[0] as f32 * 0.5,
                size[0] as f32 * 0.5,
                origin[1] as f32 + size[1] as f32 * 0.5,
                -(size[1] as f32) * 0.5,
                0.5,
                0.5,
            );
        }
    }
    /// Clear this use's write region through the prepared production GXP program.
    /// Ordinary framebuffers without a write region cover their physical target.
    /// A macrotile cell includes its padding beyond the logical sampled view.
    pub fn clear(&self, target: Target<'_>, color: [f32; 4]) -> Result<()> {
        self.clear_inner(target, color, None)
    }
    /// Replace color within an x/y/width/height rectangle in target pixels.
    /// The rectangle is clipped to the logical target and its write region.
    /// Unaligned internal edges require a clip uniform in the clear program.
    pub fn clear_rect(&self, target: Target<'_>, rect: [u32; 4], color: [f32; 4]) -> Result<()> {
        self.clear_inner(target, color, Some(rect))
    }
    fn clear_inner(
        &self,
        target: Target<'_>,
        color: [f32; 4],
        scissor: Option<[u32; 4]>,
    ) -> Result<()> {
        let size = match target {
            Target::Screen => self.output_size(),
            Target::Framebuffer(f) if scissor.is_none() => f
                .macrocell()
                .map_or_else(|| f.size(), |cell| cell.layout.cell_size()),
            Target::Framebuffer(f) => f.size(),
        };
        let encoding = self.target(target)?.encoding();
        let index = usize::from(encoding == SurfaceEncoding::Srgb);
        let clear = self.0.clear.borrow();
        let clear = clear
            .as_ref()
            .ok_or(Error::Invalid("clear program initialization"))?;
        self.draw_filtered_impl(
            Draw {
                target,
                size,
                program: &clear.programs[index],
                vertices: &clear.vertices,
                instances: None,
                indices: None,
                range: 0..3,
                textures: &[],
                uniforms: &[UniformValue::Vec4(&clear.colors[index], color)],
                blend: Blend::Replace,
                scissor,
            },
            TextureFilter::Linear,
            scissor.is_none(),
            RasterState::default(),
        )
    }
    /// Submit a direct draw with linear minification and magnification.
    pub fn draw(&self, draw: Draw<'_>) -> Result<()> {
        self.draw_filtered(draw, TextureFilter::Linear)
    }
    /// Submit one indexed hardware draw, retaining its exact owners through fragment completion.
    pub fn draw_filtered(&self, d: Draw<'_>, filter: TextureFilter) -> Result<()> {
        self.draw_with_state(d, filter, RasterState::default())
    }
    /// Submit with explicit raster/depth/stencil state. Depth or stencil access
    /// requires a framebuffer attachment. Changed state is applied in full.
    pub fn draw_with_state(
        &self,
        d: Draw<'_>,
        filter: TextureFilter,
        state: RasterState,
    ) -> Result<()> {
        self.draw_filtered_impl(d, filter, false, state)
    }
    fn draw_filtered_impl(
        &self,
        d: Draw<'_>,
        filter: TextureFilter,
        full_clear: bool,
        state: RasterState,
    ) -> Result<()> {
        self.same(&d.program.0.owner)?;
        if d.program.0.output == FragmentOutput::Declared && d.blend != Blend::Replace {
            return Err(Error::Invalid("declared fragment output owns blending"));
        }
        self.same(&d.vertices.owner)?;
        let instance_draw = match (&d.program.0.instance, &d.instances) {
            (None, None) => None,
            (Some((stride, attributes)), Some(instances)) => {
                self.same(&instances.vertices.owner)?;
                if *stride != instances.vertices.stride
                    || *attributes != instances.vertices.attributes
                {
                    return Err(Error::Invalid("draw instance layout"));
                }
                Some(
                    super::vertex_layout::instance_draw(
                        &instances.range,
                        instances.vertices.count,
                        *stride,
                        d.range
                            .end
                            .checked_sub(d.range.start)
                            .ok_or(Error::Invalid("draw range"))?,
                    )
                    .ok_or(Error::Invalid("draw instance range"))?,
                )
            }
            _ => return Err(Error::Invalid("draw instance stream")),
        };
        if d.range.start > d.range.end
            || d.textures.len() > 16
            || d.textures.len() < d.program.0.texture_slots
            || d.program.0.stride != d.vertices.stride
            || d.program.0.attributes != d.vertices.attributes
        {
            return Err(Error::Invalid("draw layout or range"));
        }
        let target = self.target(d.target)?;
        if state.requires_depth_stencil() && target.0.depth_stencil.is_none() {
            return Err(Error::Invalid("draw requires a depth/stencil attachment"));
        }
        let mut blend_index = d
            .program
            .0
            .fragment
            .iter()
            .position(|(blend, _)| *blend == d.blend)
            .ok_or(Error::Invalid("blend variant was not prepared"))?;
        if d.program.0.output == FragmentOutput::Adaptive {
            if target.encoding() == SurfaceEncoding::Srgb {
                blend_index += d.program.0.fragment.len() / 2;
            }
        } else if (target.encoding() == SurfaceEncoding::Srgb)
            != (d.program.0.output == FragmentOutput::Srgb)
        {
            return Err(Error::Invalid(
                "fragment output and surface encoding mismatch",
            ));
        }
        let bounds = if full_clear {
            target
                .macrocell()
                .map_or_else(|| target.size(), |cell| cell.layout.cell_size())
        } else {
            target.size()
        };
        let (min, max) =
            super::types::draw_clip(d.size, bounds, d.scissor, target.macrocell().is_some())?;
        let (min, max) = target
            .1
            .map_or((min, max), |region| region.intersect(min, max));
        if d.range.is_empty()
            || instance_draw.is_some_and(|draw| draw.count == 0)
            || min[0] >= max[0]
            || min[1] >= max[1]
        {
            return Ok(());
        }
        if d.program.0.clip.is_none() && super::types::needs_fragment_clip(min, max, bounds) {
            return Err(Error::Unsupported("pixel scissor requires a clip uniform"));
        }
        for t in d.textures {
            self.same(&t.0.owner)?;
            if t.format() == TextureFormat::R32Float && filter != TextureFilter::Nearest {
                return Err(Error::Unsupported(
                    "raw F32 texture queries require nearest filtering",
                ));
            }
            let depth = target
                .0
                .depth_stencil
                .as_ref()
                .map(|d| [d.0.depth.id(), d.0.stencil.id()]);
            if super::target_views::attachment_feedback(
                target.0.texture.0.allocation.id(),
                depth,
                t.0.allocation.id(),
            ) {
                return Err(Error::Invalid("same scene texture feedback"));
            }
            if let (Some(source), Some(destination)) = (t.0.macrocell, target.macrocell())
                && !destination.reads(source)
            {
                return Err(Error::Invalid(
                    "macrotile feedback requires an earlier cell",
                ));
            }
        }
        for u in d.uniforms {
            if !Rc::ptr_eq(&u.uniform().program.0, &d.program.0) {
                return Err(Error::Invalid("foreign program uniform"));
            }
        }
        let (indices, index_width) = if let Some(i) = d.indices {
            self.same(&i.owner)?;
            if d.range.end as usize > i.count || i.maximum as usize >= d.vertices.count {
                return Err(Error::Invalid("indexed draw extent"));
            }
            (i.allocation.clone(), i.width)
        } else {
            if d.range.end as usize > d.vertices.count || d.range.end > 1_048_576 {
                return Err(Error::Invalid("sequential draw extent"));
            }
            let mut identity = self.0.identity.borrow_mut();
            let count = (d.range.end.max(1024) as usize).next_power_of_two();
            if identity.as_ref().is_none_or(|a| a.len() < count * 4) {
                let a = self.resource(|| self.0.core.buffers.alloc(count * 4, 4))?;
                let words =
                    unsafe { core::slice::from_raw_parts_mut(a.ptr().cast::<u32>(), count) };
                for (i, w) in words.iter_mut().enumerate() {
                    *w = i as u32;
                }
                *identity = Some(a);
            }
            (identity.as_ref().expect("identity indices").clone(), 4)
        };
        // A cell-aligned origin preserves the existing logical viewport and
        // exact fragment rectangle while keeping every primitive in its cell.
        let origin = target.origin();
        let min = [min[0] + origin[0], min[1] + origin[1]];
        let max = [max[0] + origin[0], max[1] + origin[1]];
        self.begin(target, d.size)?;
        super::pipeline_native::apply(self, state);
        let mut s = self.0.state.borrow_mut();
        let r = s.recording.as_mut().expect("active scene");
        Self::retain(r, Lease::Program(d.program.clone()));
        Self::retain(r, Lease::Allocation(d.vertices.allocation.clone()));
        if let Some(instances) = &d.instances {
            Self::retain(r, Lease::Allocation(instances.vertices.allocation.clone()));
        }
        Self::retain(r, Lease::Allocation(indices.clone()));
        for t in d.textures {
            Self::retain(r, Lease::Allocation(t.0.allocation.clone()));
        }
        let c = self.0.core.native.context;
        let variants = [usize::from(index_width == 4), blend_index];
        let mut bound = self.0.bound_program.borrow_mut();
        if bound
            .as_ref()
            .is_none_or(|b| !Rc::ptr_eq(&b.program.0, &d.program.0) || b.variants != variants)
        {
            unsafe {
                sceGxmSetVertexProgram(c, d.program.0.vertex[variants[0]]);
                sceGxmSetFragmentProgram(c, d.program.0.fragment[variants[1]].1);
                // A zero color mask may otherwise suppress the program, losing
                // fragment discard and depth-replacement side effects.
                sceGxmSetFrontFragmentProgramEnable(c, SCE_GXM_FRAGMENT_PROGRAM_ENABLED);
                sceGxmSetBackFragmentProgramEnable(c, SCE_GXM_FRAGMENT_PROGRAM_ENABLED);
            }
            // Context bindings outlive submissions; replace ownership after both native binds.
            *bound = Some(BoundProgram {
                program: d.program.clone(),
                variants,
            });
        }
        drop(bound);
        let mut bindings = self.0.bindings.borrow_mut();
        if bindings.clip([min[0], min[1], max[0], max[1]]) {
            unsafe {
                sceGxmSetRegionClip(
                    c,
                    SCE_GXM_REGION_CLIP_OUTSIDE,
                    min[0],
                    min[1],
                    max[0] - 1,
                    max[1] - 1,
                );
            }
        }
        let mut vertex = core::ptr::null_mut();
        let mut fragment = core::ptr::null_mut();
        let sizes = d.program.0.uniform_sizes;
        if sizes[0] > 0 {
            self.command("reserve vertex uniforms", unsafe {
                self.0.timing.measure(Call::UniformReserve, || {
                    sceGxmReserveVertexDefaultUniformBuffer(c, &mut vertex)
                })
            })?;
        }
        if sizes[1] > 0 {
            self.command("reserve fragment uniforms", unsafe {
                self.0.timing.measure(Call::UniformReserve, || {
                    sceGxmReserveFragmentDefaultUniformBuffer(c, &mut fragment)
                })
            })?;
        }
        for u in d.uniforms {
            u.upload(vertex, fragment)?;
        }
        if let Some(parameter) = d.program.0.clip {
            let clip = [min[0] as f32, min[1] as f32, max[0] as f32, max[1] as f32];
            parameter.upload(&clip, vertex, fragment)?;
        }
        for (unit, t) in d.textures.iter().enumerate() {
            let mut raw = t.0.raw.get();
            // SAFETY: SceGxmTexture is four initialized control words. Its C
            // layout consists of two 32-bit unions and one 64-bit bitfield,
            // without padding. Constructors zero the complete descriptor.
            let descriptor = unsafe { core::mem::transmute::<SceGxmTexture, [u32; 4]>(raw) };
            if !bindings.texture(unit, descriptor, filter) {
                continue;
            }
            let f = match filter {
                TextureFilter::Nearest => SCE_GXM_TEXTURE_FILTER_POINT,
                TextureFilter::Linear => SCE_GXM_TEXTURE_FILTER_LINEAR,
            };
            self.command("texture mag filter", unsafe {
                sceGxmTextureSetMagFilter(&mut raw, f)
            })?;
            if !t.0.strided {
                self.command("texture min filter", unsafe {
                    sceGxmTextureSetMinFilter(&mut raw, f)
                })?;
            }
            if !t.0.strided {
                self.command("texture mip filter", unsafe {
                    sceGxmTextureSetMipFilter(
                        &mut raw,
                        if t.mip_count() > 1 && matches!(filter, TextureFilter::Linear) {
                            SCE_GXM_TEXTURE_MIP_FILTER_ENABLED
                        } else {
                            SCE_GXM_TEXTURE_MIP_FILTER_DISABLED
                        },
                    )
                })?;
            }
            self.command("fragment texture", unsafe {
                sceGxmSetFragmentTexture(c, unit as u32, &raw)
            })?;
        }
        if bindings.vertex(0, d.vertices.allocation.ptr() as usize) {
            self.command("vertex stream", unsafe {
                sceGxmSetVertexStream(c, 0, d.vertices.allocation.ptr().cast())
            })?;
        }
        if let (Some(instances), Some(draw)) = (&d.instances, instance_draw) {
            // SAFETY: range/stride validation bounded the byte offset and all
            // fetched records; the recording retains the complete allocation.
            let pointer = unsafe {
                instances
                    .vertices
                    .allocation
                    .ptr()
                    .cast::<u8>()
                    .add(draw.offset)
            };
            if bindings.vertex(1, pointer as usize) {
                self.command("instance stream", unsafe {
                    sceGxmSetVertexStream(c, 1, pointer.cast())
                })?;
            }
        }
        #[cfg(feature = "profiling")]
        r.work
            .draw(instance_draw.map_or(d.range.end - d.range.start, |draw| draw.count));
        self.command(
            if instance_draw.is_some() {
                "sceGxmDrawInstanced"
            } else {
                "sceGxmDraw"
            },
            self.0.timing.measure(Call::Draw, || unsafe {
                let pointer = indices
                    .ptr()
                    .cast::<u8>()
                    .add(d.range.start as usize * index_width)
                    .cast();
                let format = if index_width == 2 {
                    SCE_GXM_INDEX_FORMAT_U16
                } else {
                    SCE_GXM_INDEX_FORMAT_U32
                };
                if let Some(draw) = instance_draw {
                    sceGxmDrawInstanced(
                        c,
                        SCE_GXM_PRIMITIVE_TRIANGLES,
                        format,
                        pointer,
                        draw.count,
                        draw.wrap,
                    )
                } else {
                    sceGxmDraw(
                        c,
                        SCE_GXM_PRIMITIVE_TRIANGLES,
                        format,
                        pointer,
                        d.range.end - d.range.start,
                    )
                }
            }),
        )
    }
}
