//! Shared GPU uniform layout used by the ASCII shader.

use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct AsciiUniforms {
    pub resolution: [f32; 4],
    pub prev_resolution: [f32; 4],
    pub grid: [f32; 4],
    pub params0: [f32; 4],
    pub params1: [f32; 4],
    pub params2: [f32; 4],
    pub bg_color: [f32; 4],
    pub uv_rect: [f32; 4],
    pub col1: [f32; 4],
    pub col2: [f32; 4],
    pub col3: [f32; 4],
    pub col4: [f32; 4],
}
