//! Blurs: what the renderer needs to draw backdrop blurs, besides its own passes.
//!
//! A region is blurred in passes over textures as large as the render target, allocated the
//! first time a frame needs them. It's halved by 2x2 averages until the Gaussian left to apply
//! is a few texels wide, blurred along each axis there, and stretched back bilinearly while
//! it's composited, which keeps large blurs cheap.

use bytemuck::{Pod, Zeroable};
use gpui::{DevicePixels, Size};

use crate::wgpu_renderer::{Compiled, compiled};

/// A blurred region is at most this many times smaller than the original per axis.
pub(crate) const MAX_LEVEL: usize = 6;

/// The standard deviation, in texels, below which a level isn't halved again: wide enough
/// that the 2x2 averages and the bilinear stretch don't show.
const MIN_LEVEL_SIGMA: f32 = 2.0;
/// The same for a backdrop. It's cut off in the middle of what's behind it, and halving an odd
/// size counts its last pixels twice, so a level more would show at its edge.
const MIN_BACKDROP_LEVEL_SIGMA: f32 = 3.0;

/// Which edges of a blurred region reflect what's inside it when the blur reads past them,
/// as a bit per edge (left, top, right, bottom): as browsers blur a backdrop, and where a
/// layer goes on past the target. Reads past the other edges are transparent.
pub(crate) fn mirrored_edges([left, top, right, bottom]: [bool; 4]) -> u32 {
    left as u32 | (top as u32) << 1 | (right as u32) << 2 | (bottom as u32) << 3
}

/// How a Gaussian blur of standard deviation `sigma` device pixels is drawn: at which level,
/// with which standard deviation there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BlurPlan {
    /// Halvings before the Gaussian: it's applied at 1 / 2^level of the size.
    pub(crate) level: usize,
    /// The Gaussian's standard deviation at that level, in its texels.
    pub(crate) sigma: f32,
}

impl BlurPlan {
    pub(crate) fn of_layer(sigma: f32) -> Self {
        Self::new(sigma, MIN_LEVEL_SIGMA)
    }

    pub(crate) fn of_backdrop(sigma: f32) -> Self {
        Self::new(sigma, MIN_BACKDROP_LEVEL_SIGMA)
    }

    fn new(sigma: f32, min_level_sigma: f32) -> Self {
        let mut level = 0;
        while level < MAX_LEVEL && sigma / (1 << (level + 1)) as f32 >= min_level_sigma {
            level += 1;
        }
        let scale = (1 << level) as f32;
        // The 2x2 averages blur as much as a box `scale` wide, and the bilinear stretch as a
        // tent `scale` wide on each side; the Gaussian makes up the rest of the variance.
        let resampling_variance = (scale * scale - 1.) / 12. + scale * scale / 6.;
        let variance = if level == 0 {
            sigma * sigma
        } else {
            sigma * sigma - resampling_variance
        };
        Self {
            level,
            sigma: variance.max(0.).sqrt() / scale,
        }
    }

    /// How many texels the Gaussian reads on each side.
    pub(crate) fn radius(&self) -> i32 {
        ((3. * self.sigma).ceil() as i32).max(1)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct BlurPass {
    pub(crate) dst_size: [f32; 2],
    pub(crate) dst_texture_size: [f32; 2],
    pub(crate) src_origin: [i32; 2],
    pub(crate) src_size: [i32; 2],
    pub(crate) direction: [i32; 2],
    pub(crate) sigma: f32,
    pub(crate) radius: i32,
    pub(crate) edges: u32,
    pub(crate) pad: u32,
    pub(crate) dst_origin: [i32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct BlurComposite {
    pub(crate) bounds: [f32; 4],
    pub(crate) content_mask: [f32; 4],
    pub(crate) corner_radii: [f32; 4],
    pub(crate) rotation_scale: [[f32; 2]; 2],
    pub(crate) translation: [f32; 2],
    pub(crate) perspective: [f32; 2],
    pub(crate) w: f32,
    pub(crate) pad: f32,
    pub(crate) region_origin: [f32; 2],
    pub(crate) region_size: [f32; 2],
    pub(crate) level_scale: f32,
    pub(crate) opacity: f32,
    pub(crate) atlas_origin: [f32; 2],
    pub(crate) pad2: [f32; 2],
    /// `ColorFilter::amounts`.
    pub(crate) color_filter: [f32; 4],
}

pub(crate) struct EffectPipelines {
    pub(crate) blur_downsample: Compiled<wgpu::RenderPipeline>,
    pub(crate) blur_gaussian: Compiled<wgpu::RenderPipeline>,
    pub(crate) blur_composite: Compiled<wgpu::RenderPipeline>,
    /// `BlendMode::Screen`'s composite.
    pub(crate) screen_composite: Compiled<wgpu::RenderPipeline>,
    /// `BlendMode::Multiply`'s composite: two draws, in order.
    pub(crate) multiply_composite: [Compiled<wgpu::RenderPipeline>; 2],
    /// The format they draw, and blur textures hold.
    pub(crate) format: wgpu::TextureFormat,
}

impl EffectPipelines {
    /// `layout` binds the globals, one instance record and an image, like sprites do.
    pub(crate) fn new(
        device: &wgpu::Device,
        module: &Compiled<wgpu::ShaderModule>,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> Self {
        let pipeline = |name: &'static str,
                        vs_entry: &'static str,
                        fs_entry: &'static str,
                        blend: Option<wgpu::BlendState>,
                        depth_stencil: Option<wgpu::DepthStencilState>| {
            // Faded layers are common, blurs and blend modes aren't.
            let early = name == "blur_composite";
            let (device, module, layout) = (device.clone(), module.clone(), layout.clone());
            compiled(early, move || {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(name),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some(vs_entry),
                        buffers: &[],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some(fs_entry),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleStrip,
                        ..Default::default()
                    },
                    depth_stencil: depth_stencil.clone(),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            })
        };
        // Composites are drawn in a scene's pass, where later opaque quads were drawn first and
        // cover them. They blend a premultiplied layer color `cs, as` with the backdrop
        // `cb, ab` like CSS: `cs × (1 - ab) + cb × (1 - as) + as × ab × B(cb / ab, cs / as)`.
        let composite = |name: &'static str, fs_entry: &'static str, color, alpha| {
            pipeline(
                name,
                "vs_blur_composite",
                fs_entry,
                Some(wgpu::BlendState { color, alpha }),
                Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Greater),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
            )
        };
        let component = |src_factor, dst_factor| wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        };
        use wgpu::BlendFactor::{One, OneMinusDstAlpha, OneMinusSrc, OneMinusSrcAlpha, Src, Zero};
        let over = component(One, OneMinusSrcAlpha);
        Self {
            format,
            // Normal: `cs + cb × (1 - as)`.
            blur_composite: composite("blur_composite", "fs_blur_composite", over, over),
            // Screen, `B = cb + cs - cb × cs`, works out to `cs + cb × (1 - cs)`.
            screen_composite: composite(
                "screen_composite",
                "fs_blur_composite",
                component(One, OneMinusSrc),
                over,
            ),
            // Multiply, `B = cb × cs`, works out to `cb × (1 - as + cs) + cs × (1 - ab)`: the
            // first draw scales the backdrop, the second adds the layer where it's uncovered.
            multiply_composite: [
                composite(
                    "multiply_backdrop_composite",
                    "fs_blur_composite_multiply",
                    component(Zero, Src),
                    component(Zero, One),
                ),
                composite(
                    "multiply_composite",
                    "fs_blur_composite",
                    component(OneMinusDstAlpha, One),
                    component(OneMinusDstAlpha, One),
                ),
            ],
            blur_downsample: pipeline(
                "blur_downsample",
                "vs_blur_pass",
                "fs_blur_downsample",
                None,
                None,
            ),
            blur_gaussian: pipeline(
                "blur_gaussian",
                "vs_blur_pass",
                "fs_blur_gaussian",
                None,
                None,
            ),
        }
    }
}

#[derive(Clone)]
pub(crate) struct EffectTexture {
    pub(crate) texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
}

/// Scratch textures for blurs, made for one render target size and format.
pub(crate) struct EffectTextures {
    size: Size<DevicePixels>,
    format: wgpu::TextureFormat,
    /// Two textures per level, which the Gaussian passes alternate between; level `n` is the
    /// target's size halved `n` times, rounded up.
    levels: Vec<[EffectTexture; 2]>,
    /// What effect layers are drawn into, as large as the target, per nesting.
    layers: Vec<Vec<EffectTexture>>,
    /// Holds the finished blurred regions of a batched run of non-overlapping backdrop blurs
    /// when they span multiple blur levels, so all of them composite in one pass.
    batch_atlas: Option<EffectTexture>,
}

impl EffectTextures {
    pub(crate) fn new(size: Size<DevicePixels>, format: wgpu::TextureFormat) -> Self {
        Self {
            size,
            format,
            levels: Vec::new(),
            layers: Vec::new(),
            batch_atlas: None,
        }
    }

    pub(crate) fn batch_atlas(&mut self, device: &wgpu::Device) -> &EffectTexture {
        if self.batch_atlas.is_none() {
            self.batch_atlas = Some(self.texture(
                device,
                "blur_batch_atlas",
                self.level_size(0),
                wgpu::TextureUsages::empty(),
            ));
        }
        self.batch_atlas.as_ref().unwrap()
    }

    pub(crate) fn is_for(&self, size: Size<DevicePixels>, format: wgpu::TextureFormat) -> bool {
        self.size == size && self.format == format
    }

    /// The size of level `level`, in texels.
    pub(crate) fn level_size(&self, level: usize) -> [u32; 2] {
        [self.size.width.0, self.size.height.0].map(|side| (side as u32).div_ceil(1 << level))
    }

    /// The `index`th texture that effect layers nested `nesting` deep are drawn into, created the
    /// first time it's needed. Backdrop blurs in them copy from it, and it's copied to another.
    pub(crate) fn layer(
        &mut self,
        device: &wgpu::Device,
        nesting: usize,
        index: usize,
    ) -> &EffectTexture {
        while self.layers.len() <= nesting {
            self.layers.push(Vec::new());
        }
        while self.layers[nesting].len() <= index {
            let texture = self.texture(
                device,
                "effect_layer_texture",
                self.level_size(0),
                wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            );
            self.layers[nesting].push(texture);
        }
        &self.layers[nesting][index]
    }

    fn texture(
        &self,
        device: &wgpu::Device,
        label: &str,
        [width, height]: [u32; 2],
        usage: wgpu::TextureUsages,
    ) -> EffectTexture {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        EffectTexture { texture, view }
    }

    /// The textures of `level`, created the first time they're needed.
    pub(crate) fn level(&mut self, device: &wgpu::Device, level: usize) -> &[EffectTexture; 2] {
        while self.levels.len() <= level {
            let size = self.level_size(self.levels.len());
            let texture =
                || self.texture(device, "blur_texture", size, wgpu::TextureUsages::COPY_DST);
            let textures = [texture(), texture()];
            self.levels.push(textures);
        }
        &self.levels[level]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_plan_keeps_the_gaussian_a_few_texels_wide_and_its_variance_exact() {
        for sigma in [0.5, 4., 8., 12., 16., 24., 40., 64., 500.] {
            let plan = BlurPlan::of_layer(sigma);
            let scale = (1 << plan.level) as f32;
            if plan.level > 0 {
                assert!(plan.sigma >= 1.5, "{sigma}: {plan:?}");
                let variance =
                    (plan.sigma * scale).powi(2) + (scale * scale - 1.) / 12. + scale * scale / 6.;
                assert!(
                    (variance - sigma * sigma).abs() < 1e-2 * sigma * sigma,
                    "{sigma}"
                );
            } else {
                assert_eq!(plan.sigma, sigma);
            }
            if plan.level < MAX_LEVEL {
                assert!(sigma / (2. * scale) < MIN_LEVEL_SIGMA, "{sigma}: {plan:?}");
            }
        }
    }
}
