use glam::{Mat4, Quat, Vec3, Vec4};
use xr_runtime::openxr::View;

fn camera(view: &View) -> (Mat4, Mat4) {
    let f = view.fov;
    let near = 0.05;
    let clip_from_eye = Mat4::frustum_rh(
        near * f.angle_left.tan(),
        near * f.angle_right.tan(),
        near * f.angle_down.tan(),
        near * f.angle_up.tan(),
        near,
        50.,
    );
    let p = view.pose.position;
    let q = view.pose.orientation;
    let eye = Mat4::from_rotation_translation(
        Quat::from_xyzw(q.x, q.y, q.z, q.w),
        Vec3::new(p.x, p.y, p.z),
    );
    (clip_from_eye, eye)
}

pub fn views(views: &[View; 2], anchor: Mat4) -> [[f32; 16]; 2] {
    views.map(|v| {
        let (clip, eye) = camera(&v);
        (clip * eye.inverse() * anchor).to_cols_array()
    })
}

/// Column-major, +Y up. For a screen, transform the unit quad (±1, ±1, 0, 1)
/// into clip coordinates. For a hemisphere, unproject (ndc.x, ndc.y, 1, 1)
/// into an anchor-space ray (-Z forward); ignore its homogeneous component.
pub fn matrices(views: &[View; 2], anchor: Mat4, stereo: bool) -> [[f32; 16]; 2] {
    views.map(|view| {
        let (clip_from_eye, eye) = camera(&view);
        let transform = if stereo {
            // Captured stereo already contains the eye separation. A direction
            // at infinity rotates with the head but does not translate with it.
            let mut anchor_from_eye = anchor.inverse() * eye;
            anchor_from_eye.w_axis = Vec4::W;
            anchor_from_eye * clip_from_eye.inverse()
        } else {
            let screen = Mat4::from_scale_rotation_translation(
                Vec3::new(1.2, 0.9, 1.),
                Quat::IDENTITY,
                Vec3::new(0., 0., -2.),
            );
            clip_from_eye * eye.inverse() * anchor * screen
        };
        transform.to_cols_array()
    })
}

#[cfg(feature = "stereo-test")]
pub use fixture::Test;

#[cfg(feature = "stereo-test")]
mod fixture {
    use super::matrices;
    use glam::Mat4;
    use std::cell::Cell;
    use wgpu::{util::DeviceExt, *};
    use xr_runtime::{Frame, Gpu};

    // Gallery's longitude/latitude mapping in OpenXR coordinates, packed
    // side-by-side. Clamp to texel centres to avoid filtering across the seam.
    const SHADER: &str = r#"
struct Vertex {
    @builtin(position) clip: vec4f,
    @location(0) ray: vec3f,
    @location(1) @interpolate(flat) eye: u32,
}
@group(0) @binding(0) var<uniform> anchor_from_clip: mat4x4f;
@group(0) @binding(1) var stereo: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@vertex fn vs(@builtin(vertex_index) i: u32, @builtin(instance_index) eye: u32) -> Vertex {
    let xy = array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3))[i];
    let ray = (anchor_from_clip * vec4f(xy, 1, 1)).xyz;
    return Vertex(vec4f(xy, 0, 1), ray, eye);
}
@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    if v.ray.z >= 0.0 { return vec4f(0, 0, 0, 1); }
    let longitude = atan2(v.ray.x, -v.ray.z);
    let latitude = atan2(-v.ray.y, length(v.ray.xz));
    let uv = vec2f(0.5) + vec2f(longitude, latitude) / 3.14159265;
    let half_pixel = vec2f(1.0, 0.5) / vec2f(textureDimensions(stereo));
    let local = clamp(uv, half_pixel, vec2f(1) - half_pixel);
    let packed = vec2f((local.x + f32(v.eye)) * 0.5, local.y);
    return textureSampleLevel(stereo, linear_sampler, packed, 0.0);
}
"#;

    pub struct Test {
        pipeline: RenderPipeline,
        eyes: [(Buffer, BindGroup); 2],
        count: Cell<u64>,
    }

    impl Test {
        pub fn new(gpu: &Gpu) -> Self {
            let dev = gpu.device;
            let shader = dev.create_shader_module(ShaderModuleDescriptor {
                label: Some("VR180 stereo fixture"),
                source: ShaderSource::Wgsl(SHADER.into()),
            });
            let pipeline = dev.create_render_pipeline(&RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(gpu.format.into())],
                }),
                multiview_mask: None,
                cache: None,
            });
            let pic = image::load_from_memory(include_bytes!("stereo.png"))
                .expect("Stereo fixture")
                .into_rgba8();
            let tex = dev
                .create_texture_with_data(
                    gpu.queue,
                    &TextureDescriptor {
                        label: Some("L teal / R orange"),
                        size: Extent3d {
                            width: pic.width(),
                            height: pic.height(),
                            depth_or_array_layers: 1,
                        },
                        dimension: TextureDimension::D2,
                        format: TextureFormat::Rgba8UnormSrgb,
                        mip_level_count: 1,
                        sample_count: 1,
                        usage: TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    },
                    Default::default(),
                    &pic,
                )
                .create_view(&Default::default());
            let sampler = dev.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            });
            let eyes = std::array::from_fn(|_| {
                let buffer = dev.create_buffer(&BufferDescriptor {
                    label: None,
                    size: 64,
                    usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = dev.create_bind_group(&BindGroupDescriptor {
                    label: None,
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[
                        BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        },
                        BindGroupEntry {
                            binding: 1,
                            resource: BindingResource::TextureView(&tex),
                        },
                        BindGroupEntry {
                            binding: 2,
                            resource: BindingResource::Sampler(&sampler),
                        },
                    ],
                });
                (buffer, group)
            });
            Self {
                pipeline,
                eyes,
                count: Cell::new(0),
            }
        }

        pub fn draw(&self, frame: &mut Frame, anchor: Mat4) {
            let count = self.count.get();
            self.count.set(count + 1);
            for (i, matrix) in matrices(&frame.views, anchor, true).iter().enumerate() {
                let (buffer, group) = &self.eyes[i];
                if count.is_multiple_of(180) {
                    log::info!(
                        "VR180 static eye={i} source={} predicted={:?} pose={:?} fov={:?} center_ray={:?}",
                        ["L-teal", "R-orange"][i],
                        frame.predicted_display_time,
                        frame.views[i].pose,
                        frame.views[i].fov,
                        Mat4::from_cols_array(matrix)
                            .project_point3(glam::Vec3::Z)
                            .normalize()
                    );
                }
                frame
                    .gpu
                    .queue
                    .write_buffer(buffer, 0, bytemuck::bytes_of(matrix));
                let mut pass = frame.begin_eye(i, Color::BLACK);
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, i as u32..i as u32 + 1);
            }
        }
    }
}
