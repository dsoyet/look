use super::*;
use base64::Engine;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3, Vec4};
use wgpu::{self as w, util::DeviceExt};
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
}
struct Mesh {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    node: usize,
    pic: Option<Pic>,
    color: [f32; 4],
    material: [f32; 4],
}
impl Mesh {
    fn normals(&mut self) {
        for tri in self.indices.as_chunks::<3>().0 {
            let p = |i: usize| Vec3::from(self.vertices[tri[i] as usize].pos);
            let normal = (p(1) - p(0)).cross(p(2) - p(0));
            for &i in tri {
                let n = &mut self.vertices[i as usize].normal;
                *n = (normal + Vec3::from(*n)).into()
            }
        }
        for v in &mut self.vertices {
            v.normal = Vec3::from(v.normal).normalize_or_zero().into()
        }
    }
}
#[derive(Clone, Default)]
struct Node {
    parent: Option<usize>,
    p: Vec3,
    q: Quat,
    s: Vec3,
}
struct Track {
    node: usize,
    kind: u8,
    t: Vec<f32>,
    values: Vec<Vec4>,
    step: bool,
}
#[derive(Default)]
pub struct Model {
    meshes: Vec<Mesh>,
    nodes: Vec<Node>,
    tracks: Vec<Track>,
    duration: f32,
    center: Vec3,
    radius: f32,
}
fn world(nodes: &[Node], mut idx: usize) -> Mat4 {
    let mut m = Mat4::IDENTITY;
    for _ in 0..nodes.len() {
        let n = &nodes[idx];
        m = Mat4::from_scale_rotation_translation(n.s, n.q, n.p) * m;
        if let Some(i) = n.parent {
            idx = i
        } else {
            break;
        }
    }
    m
}
fn uri(dir: &Path, s: &str) -> Result<Vec<u8>> {
    if s.starts_with("data:") {
        return Ok(base64::engine::general_purpose::STANDARD
            .decode(s.split_once(',').context("Bad data URI")?.1)?);
    }
    limited(File::open(local(dir, s)?)?, 512 << 20)
}
pub fn load(path: &Path) -> Result<Model> {
    let dir = path.parent().context("No directory")?;
    let mut m = Model::default();
    if ext(path) == "obj" {
        let (models, materials) = tobj::load_obj_buf(
            &mut BufReader::new(File::open(path)?),
            &tobj::LoadOptions {
                single_index: true,
                triangulate: true,
                ignore_lines: true,
                ignore_points: true,
            },
            |file| {
                let p = local(dir, &file.to_string_lossy())
                    .map_err(|_| tobj::LoadError::OpenFileFailed)?;
                tobj::load_mtl_buf(&mut BufReader::new(
                    File::open(p).map_err(|_| tobj::LoadError::OpenFileFailed)?,
                ))
            },
        )?;
        let materials = materials.unwrap_or_default();
        m.nodes.push(Node {
            s: Vec3::ONE,
            ..Default::default()
        });
        for model in models {
            let obj = model.mesh;
            let mat = obj.material_id.and_then(|i| materials.get(i));
            let vertices = obj
                .positions
                .as_chunks::<3>()
                .0
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let uv = obj.texcoords.get(i * 2..i * 2 + 2).unwrap_or(&[0., 0.]);
                    Vertex {
                        pos: *p,
                        normal: obj
                            .normals
                            .get(i * 3..i * 3 + 3)
                            .unwrap_or(&[0.; 3])
                            .try_into()
                            .unwrap(),
                        uv: [uv[0], 1. - uv[1]],
                    }
                })
                .collect();
            let [r, g, b] = mat.and_then(|a| a.diffuse).unwrap_or([0.85; 3]);
            let pic = mat
                .and_then(|a| a.diffuse_texture.as_ref())
                .and_then(|s| picture::decode(&uri(dir, s).ok()?, "").ok());
            let mut mesh = Mesh {
                vertices,
                indices: obj.indices,
                node: 0,
                pic,
                color: [r, g, b, mat.and_then(|a| a.dissolve).unwrap_or(1.)],
                material: [0., 0.7, 0., 0.],
            };
            if obj.normals.is_empty() {
                mesh.normals()
            }
            m.meshes.push(mesh);
        }
    } else {
        let mut gl = gltf::Gltf::open(path)?;
        let mut blob = gl.blob.take();
        let mut buffers = vec![];
        for b in gl.buffers() {
            let bytes = match b.source() {
                gltf::buffer::Source::Bin => blob.take().context("Missing buffer")?,
                gltf::buffer::Source::Uri(s) => uri(dir, s)?,
            };
            ensure!(bytes.len() >= b.length(), "Short buffer");
            buffers.push(bytes)
        }
        let mut images = vec![];
        for im in gl.images() {
            images.push(match im.source() {
                gltf::image::Source::Uri { uri: s, .. } => {
                    uri(dir, s).ok().and_then(|b| picture::decode(&b, "").ok())
                }
                gltf::image::Source::View { view, .. } => picture::decode(
                    &buffers[view.buffer().index()][view.offset()..view.offset() + view.length()],
                    "",
                )
                .ok(),
            })
        }
        for n in gl.nodes() {
            let (p, q, s) = n.transform().decomposed();
            m.nodes.push(Node {
                parent: None,
                p: p.into(),
                q: Quat::from_array(q),
                s: s.into(),
            });
        }
        let mut todo: Vec<_> = gl
            .default_scene()
            .or_else(|| gl.scenes().next())
            .context("No scene")?
            .nodes()
            .collect();
        let mut seen = vec![false; m.nodes.len()];
        while let Some(n) = todo.pop() {
            if std::mem::replace(&mut seen[n.index()], true) {
                continue;
            }
            for c in n.children() {
                m.nodes[c.index()].parent = Some(n.index());
                todo.push(c)
            }
            let Some(mesh) = n.mesh() else { continue };
            for p in mesh.primitives() {
                if p.mode() != gltf::mesh::Mode::Triangles {
                    continue;
                }
                let r = p.reader(|b| Some(&buffers[b.index()]));
                let mat = p.material();
                let pbr = mat.pbr_metallic_roughness();
                let tex = pbr.base_color_texture();
                let pic = tex
                    .as_ref()
                    .and_then(|t| images[t.texture().source().index()].clone());
                let mut uv = r
                    .read_tex_coords(tex.map_or(0, |t| t.tex_coord()))
                    .map(|t| t.into_f32());
                let mut normals = r.read_normals();
                let vertices: Vec<_> = r
                    .read_positions()
                    .context("Missing positions")?
                    .map(|pos| Vertex {
                        pos,
                        normal: normals.as_mut().and_then(|n| n.next()).unwrap_or_default(),
                        uv: uv.as_mut().and_then(|t| t.next()).unwrap_or_default(),
                    })
                    .collect();
                let indices = r
                    .read_indices()
                    .map(|i| i.into_u32().collect())
                    .unwrap_or_else(|| (0..vertices.len() as u32).collect());
                let mut mesh = Mesh {
                    vertices,
                    indices,
                    node: n.index(),
                    pic,
                    color: pbr.base_color_factor(),
                    material: [
                        pbr.metallic_factor(),
                        pbr.roughness_factor(),
                        if mat.alpha_mode() == gltf::material::AlphaMode::Mask {
                            mat.alpha_cutoff().unwrap_or(0.5)
                        } else {
                            0.
                        },
                        (mat.alpha_mode() == gltf::material::AlphaMode::Opaque) as u8 as f32,
                    ],
                };
                if normals.is_none() {
                    mesh.normals()
                }
                m.meshes.push(mesh)
            }
        }
        if let Some(anim) = gl.animations().next() {
            use gltf::animation::{Interpolation, util::ReadOutputs::*};
            for c in anim.channels() {
                let r = c.reader(|b| Some(&buffers[b.index()]));
                let t: Vec<_> = r.read_inputs().context("Bad track")?.collect();
                let (kind, values): (u8, Vec<Vec4>) = match r.read_outputs().context("Bad track")? {
                    Translations(v) => (0, v.map(|p| Vec3::from(p).extend(0.)).collect()),
                    Rotations(v) => (1, v.into_f32().map(Vec4::from).collect()),
                    Scales(v) => (2, v.map(|p| Vec3::from(p).extend(0.)).collect()),
                    _ => continue,
                };
                let mode = c.sampler().interpolation();
                let values = if mode == Interpolation::CubicSpline {
                    values.into_iter().skip(1).step_by(3).collect()
                } else {
                    values
                };
                if t.len() != values.len() || t.is_empty() {
                    continue;
                }
                m.duration = m.duration.max(*t.last().unwrap());
                m.tracks.push(Track {
                    node: c.target().node().index(),
                    kind,
                    t,
                    values,
                    step: mode == Interpolation::Step,
                })
            }
        }
    }
    m.meshes
        .retain(|a| !a.vertices.is_empty() && !a.indices.is_empty());
    ensure!(!m.meshes.is_empty(), "No triangles");
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = -lo;
    for mesh in &m.meshes {
        ensure!(
            mesh.vertices.len() <= 8_000_000 && mesh.indices.len() <= 64_000_000,
            "Mesh too large"
        );
        let transform = world(&m.nodes, mesh.node);
        for vertex in &mesh.vertices {
            let p = transform.transform_point3(vertex.pos.into());
            lo = lo.min(p);
            hi = hi.max(p);
        }
    }
    m.center = (lo + hi) * 0.5;
    m.radius = ((hi - lo).length() * 0.5).max(0.00001);
    ensure!(
        m.center.is_finite() && m.radius.is_finite(),
        "Invalid bounds"
    );
    Ok(m)
}
struct Draw {
    vb: w::Buffer,
    ib: w::Buffer,
    count: u32,
    uniform: w::Buffer,
    group: w::BindGroup,
    node: usize,
    color: [f32; 4],
    material: [f32; 4],
}
pub struct Renderer {
    pipeline: w::RenderPipeline,
    draws: Vec<Draw>,
    model: Model,
    center: Vec3,
    radius: f32,
    start: Instant,
    depth: Option<(u32, u32, w::TextureView)>,
}
impl Renderer {
    pub fn new(g: &gpu::Gpu, mut model: Model) -> Self {
        let d = &g.device;
        let pipeline = g
            .model_pipeline
            .get_or_init(|| {
                gpu::pipeline(
                    d,
                    include_str!("model.wgsl"),
                    w::VertexBufferLayout {
                        array_stride: 32,
                        step_mode: w::VertexStepMode::Vertex,
                        attributes: &w::vertex_attr_array![0=>Float32x3,1=>Float32x3,2=>Float32x2],
                    },
                    true,
                )
            })
            .clone();
        let sampler = d.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            address_mode_u: w::AddressMode::Repeat,
            address_mode_v: w::AddressMode::Repeat,
            ..Default::default()
        });
        let mut draws = vec![];
        for mesh in model.meshes.drain(..) {
            let buffer = |contents: &[u8], usage| {
                d.create_buffer_init(&w::util::BufferInitDescriptor {
                    label: None,
                    usage,
                    contents,
                })
            };
            trace!(
                "mesh bytes={}",
                mesh.vertices.len() * 32 + mesh.indices.len() * 4
            );
            let vb = buffer(
                bytemuck::cast_slice(&mesh.vertices),
                w::BufferUsages::VERTEX,
            );
            let ib = buffer(bytemuck::cast_slice(&mesh.indices), w::BufferUsages::INDEX);
            let uniform = buffer(
                &[0; 240],
                w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
            );
            let pic = mesh
                .pic
                .unwrap_or_else(|| Arc::new(RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))));
            let max = d.limits().max_texture_dimension_2d;
            let pic = if pic.width().max(pic.height()) > max {
                Arc::new(image::imageops::thumbnail(&*pic, max, max))
            } else {
                pic
            };
            let t = gpu::texture(g, &pic, 0, 0, pic.width(), pic.height());
            let group = d.create_bind_group(&w::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    w::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    w::BindGroupEntry {
                        binding: 1,
                        resource: w::BindingResource::TextureView(&t),
                    },
                    w::BindGroupEntry {
                        binding: 2,
                        resource: w::BindingResource::Sampler(&sampler),
                    },
                ],
            });
            draws.push(Draw {
                vb,
                ib,
                count: mesh.indices.len() as _,
                uniform,
                group,
                node: mesh.node,
                color: mesh.color,
                material: mesh.material,
            })
        }
        draws.sort_by_key(|d| d.material[3] == 0.);
        Self {
            pipeline,
            draws,
            center: model.center,
            radius: model.radius,
            model,
            start: Instant::now(),
            depth: None,
        }
    }
    pub fn animated(&self) -> bool {
        self.model.duration > 0.
    }
    pub fn draw(
        &mut self,
        g: &gpu::Gpu,
        enc: &mut w::CommandEncoder,
        target: &w::TextureView,
        v: View,
    ) {
        let mut nodes = self.model.nodes.clone();
        if self.animated() {
            let time = self.start.elapsed().as_secs_f32() % self.model.duration;
            for a in &self.model.tracks {
                let n = &mut nodes[a.node];
                let i = a.t.partition_point(|t| *t <= time).saturating_sub(1);
                let k = (i + 1).min(a.t.len() - 1);
                let u = if a.step || k == i {
                    0.
                } else {
                    ((time - a.t[i]) / (a.t[k] - a.t[i])).clamp(0., 1.)
                };
                let (p, q) = (a.values[i], a.values[k]);
                match a.kind {
                    0 => n.p = p.lerp(q, u).truncate(),
                    1 => {
                        n.q =
                            Quat::from_array(p.to_array()).slerp(Quat::from_array(q.to_array()), u)
                    }
                    _ => n.s = p.lerp(q, u).truncate(),
                }
            }
        }
        let (width, height) = (v.w as u32, v.h as u32);
        if self
            .depth
            .as_ref()
            .is_none_or(|(w, h, _)| (*w, *h) != (width, height))
        {
            let depth = g
                .device
                .create_texture(&w::TextureDescriptor {
                    label: None,
                    size: w::Extent3d {
                        width: v.w as _,
                        height: v.h as _,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: w::TextureDimension::D2,
                    format: w::TextureFormat::Depth32Float,
                    usage: w::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&Default::default());
            self.depth = Some((width, height, depth));
        }
        let depth = &self.depth.as_ref().unwrap().2;
        let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
            color_attachments: &[Some(gpu::attachment(target))],
            depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(w::Operations {
                    load: w::LoadOp::Clear(1.),
                    store: w::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        let aspect = v.w / v.h;
        let fov = 0.78f32;
        let dist = self.radius * 1.08 / ((fov / 2.).tan() * aspect.min(1.)).atan().sin();
        let rot = Quat::from_rotation_y(-v.angles[0]) * Quat::from_rotation_x(-v.angles[1]);
        let eye = self.center + rot * Vec3::Z * dist;
        let vp = Mat4::from_translation(Vec3::new(-2. * v.x / v.w, 2. * v.y as f32 / v.h, 0.))
            * Mat4::perspective_rh(
                2. * ((fov / 2.).tan() / v.z).atan(),
                aspect,
                self.radius * 0.001,
                dist + self.radius * 100.,
            )
            * Mat4::look_at_rh(eye, self.center, Vec3::Y);
        for d in &self.draws {
            let m = world(&nodes, d.node);
            let mut data = [0f32; 60];
            data[..16].copy_from_slice(&vp.to_cols_array());
            data[16..32].copy_from_slice(&m.to_cols_array());
            data[32..48].copy_from_slice(&m.inverse().transpose().to_cols_array());
            data[48..52].copy_from_slice(&eye.extend(1.).to_array());
            data[52..56].copy_from_slice(&d.color);
            data[56..].copy_from_slice(&d.material);
            g.queue
                .write_buffer(&d.uniform, 0, bytemuck::cast_slice(&data));
            pass.set_bind_group(0, &d.group, &[]);
            pass.set_vertex_buffer(0, d.vb.slice(..));
            pass.set_index_buffer(d.ib.slice(..), w::IndexFormat::Uint32);
            pass.draw_indexed(0..d.count, 0, 0..1)
        }
    }
}
