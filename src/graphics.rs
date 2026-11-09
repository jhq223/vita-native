//! Direct GXM device boundary, interface version 1.
//!
//! Coordinates and sampled targets use a top-left origin. Applications describe
//! vertex layouts, reflected bindings and optional exact fragment clipping through
//! `ProgramDescriptor`; offline GXP code remains owned with its patched programs.
//!
//! Scenes retain referenced allocations until fragment completion. Display scanout
//! holds separate leases. `finish`, `reset` and `close` drain submitted work.
//! Resource construction under physical memory pressure submits open scene work
//! and retires completed GPU leases before retrying the unsubmitted allocation.
#![deny(missing_docs)]
#[cfg(any(target_os = "vita", test))]
mod bindings;
#[cfg(any(target_os = "vita", test))]
mod completion;
#[cfg(any(target_os = "vita", test))]
mod construction;
mod depth_io;
#[cfg(target_os = "vita")]
mod depth_view;
mod diagnostics;
#[cfg(any(target_os = "vita", test))]
mod display_sync;
#[cfg(any(target_os = "vita", test))]
mod fault;
#[cfg(any(target_os = "vita", test))]
mod gxp;
mod layout;
mod pipeline;
pub use pipeline::*;
#[cfg(any(target_os = "vita", test))]
mod leases;
mod macrotile;
#[cfg(any(target_os = "vita", test))]
mod pressure;
#[cfg(any(target_os = "vita", test))]
mod render_targets;
#[cfg(any(target_os = "vita", test))]
mod retained;
#[cfg(any(target_os = "vita", test))]
mod suballoc;
#[cfg(any(target_os = "vita", test))]
mod target_region;
#[cfg(any(target_os = "vita", test))]
mod target_views;
#[cfg(any(target_os = "vita", test))]
mod texture_copy;
#[cfg(any(target_os = "vita", test))]
mod timing;
mod types;
#[cfg(any(target_os = "vita", test))]
mod uniform_layout;
#[cfg(any(target_os = "vita", test))]
mod vertex_layout;
pub use diagnostics::*;
pub use layout::{
    MipLayout, TargetFootprint, TargetLayout, TargetStorage, TextureLayout, mip_layout,
    mip_texture_layout, target_layout, texture_layout,
};
pub use macrotile::MacrotileLayout;
#[cfg(target_os = "vita")]
pub use macrotile::MacrotileTarget;
pub use types::*;
#[cfg(target_os = "vita")]
mod commands;
#[cfg(target_os = "vita")]
mod device;
#[cfg(target_os = "vita")]
mod memory;
#[cfg(target_os = "vita")]
mod pipeline_native;
#[cfg(target_os = "vita")]
mod program;
#[cfg(target_os = "vita")]
mod resources;
#[cfg(all(target_os = "vita", feature = "video"))]
mod video;
#[cfg(target_os = "vita")]
pub use commands::{Draw, DrawInstances};
#[cfg(target_os = "vita")]
pub use device::{Context, Fence};
#[cfg(target_os = "vita")]
pub use memory::SampledMemory;
#[cfg(target_os = "vita")]
pub use program::{Program, Uniform, UniformValue};
#[cfg(target_os = "vita")]
pub use resources::{DepthStencil, Framebuffer, IndexBuffer, Target, Texture, VertexBuffer};
