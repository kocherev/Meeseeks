//! Rune owns presentation. Render each coat once per pose, then composite moving lids
//! at the element's position without re-running the volume or strand passes.
use crate::{
    Face, PALETTE, dye,
    gpu::{self, RGBA},
    mesh::Mesh,
    model::Outline,
    motion::Mode,
    paint,
    tuft::{self, Tuft},
    volume,
};
use rune::{
    Compositor, Frame,
    wgpu::{
        self as w,
        BindingResource::{Sampler as Samp, TextureView as Tex},
        BufferUsages as Usage,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    Fluffy,
    Flat,
    Glass,
}

impl Finish {
    pub const ALL: [Self; 3] = [Self::Fluffy, Self::Flat, Self::Glass];

    pub fn name(self) -> &'static str {
        match self {
            Self::Fluffy => "Fluffy",
            Self::Flat => "Flat",
            Self::Glass => "Glass",
        }
    }
}

pub struct Portrait {
    pub face: Face,
    pub finish: Finish,
    pub color: usize,
}

pub struct Renderer<S> {
    art: Option<Art>,
    portrait: fn(&S, [f32; 4]) -> Option<Portrait>,
}

impl<S> Renderer<S> {
    pub fn new(portrait: fn(&S, [f32; 4]) -> Option<Portrait>) -> Self {
        Self {
            art: None,
            portrait,
        }
    }
}
struct Art {
    format: w::TextureFormat,
    glass: w::RenderPipeline,
    shell: w::RenderPipeline,
    strand: w::RenderPipeline,
    face: w::RenderPipeline,
    linear: w::Sampler,
    brush: w::Sampler,
    surfaces: [Surface; 3],
    roots: w::Buffer,

    root_count: u32,
    field: [w::TextureView; 2],
    pile: w::TextureView,
    eyes: w::TextureView,
    crest: w::TextureView,
    slices: crate::slices::Slices,
    tuft: Tuft,
    anchors: [f32; 2],
    slots: Vec<Slot>,
}

struct Surface {
    vertices: w::Buffer,
    indices: w::Buffer,
    count: u32,
}
enum Material {
    Glass(w::BindGroup),
    Fluffy {
        shell: w::BindGroup,
        strand: w::BindGroup,
        ramp: w::Texture,
    },
}
struct Slot {
    uniform: w::Buffer,
    composite: w::BindGroup,
    coat: Option<Coat>,
    work: crate::expression::Working,
}

struct Coat {
    pixels: u32,
    pose: Option<([i32; 2], usize)>,
    detail_direction: Option<[i32; 2]>,
    texture: w::TextureView,
    msaa: Option<(w::TextureView, w::TextureView)>,
    detail: w::Texture,
    material: Material,
}

impl Art {
    fn new(d: &w::Device, q: &w::Queue, format: w::TextureFormat) -> Self {
        let body = Outline::new();
        let mesh = Mesh::new(&body);
        let field = [(48, 18), (104, 36)].map(|(n, z)| {
            let t = gpu::texture(d, [n, n, z], w::TextureFormat::R16Float, 1, 1);
            gpu::upload(q, &t, 0, &volume::bake(&body, n as usize, z as usize));
            t.create_view(&Default::default())
        });
        let sampler = |mode| {
            d.create_sampler(&w::SamplerDescriptor {
                address_mode_u: mode,
                address_mode_v: mode,
                address_mode_w: mode,
                min_filter: w::FilterMode::Linear,
                mag_filter: w::FilterMode::Linear,
                mipmap_filter: w::MipmapFilterMode::Linear,
                ..Default::default()
            })
        };
        let fur = include_str!("fluffy.wgsl");
        Self {
            format,
            glass: gpu::pipeline(d, include_str!("glass.wgsl"), "fullscreen", "glass", RGBA),
            shell: gpu::pipeline(d, fur, "shell", "fluffy", RGBA),
            strand: gpu::pipeline(d, fur, "strand", "fluffy", RGBA),
            face: gpu::pipeline(d, include_str!("face.wgsl"), "portrait", "face", format),
            linear: sampler(w::AddressMode::ClampToEdge),
            brush: sampler(w::AddressMode::Repeat),
            surfaces: mesh.surfaces.map(|s| Surface {
                vertices: gpu::buffer(d, Usage::VERTEX, &s.vertices),
                indices: gpu::buffer(d, Usage::INDEX, &s.indices),
                count: s.indices.len() as u32,
            }),
            roots: gpu::buffer(d, Usage::VERTEX, &mesh.roots),

            root_count: mesh.roots.len() as u32,
            field,
            pile: gpu::pile(d, q),
            eyes: gpu::image(d, q, paint::eyes()),
            crest: gpu::image(d, q, paint::crest()),
            slices: crate::slices::Slices::new(&body),
            tuft: Tuft::new(&body),
            anchors: [
                body.height(53.65, 70.91) as f32,
                body.height(50., 26.5) as f32,
            ],
            slots: Vec::new(),
        }
    }
    fn coat(&self, d: &w::Device, uniform: &w::Buffer, pixels: u32, fur: bool, scale: f32) -> Coat {
        let target = |format, samples| {
            gpu::texture(d, [pixels, pixels, 1], format, samples, 1)
                .create_view(&Default::default())
        };
        let coat = target(RGBA, 1);
        let msaa = fur.then(|| (target(RGBA, 4), target(gpu::DEPTH, 4)));
        let detail = gpu::texture(
            d,
            if fur {
                [tuft::WIDTH as u32, tuft::HEIGHT as u32, 1]
            } else {
                [pixels, pixels, 1]
            },
            if fur { RGBA } else { w::TextureFormat::R8Unorm },
            1,
            1,
        );
        let material = if fur {
            let ramp = gpu::texture(d, [96, 1, 1], RGBA, 1, 1);
            let view = ramp.create_view(&Default::default());
            let resources = [
                uniform.as_entire_binding(),
                Tex(&self.pile),
                Samp(&self.brush),
                Tex(&view),
                Samp(&self.linear),
            ];
            Material::Fluffy {
                shell: gpu::bind(d, &self.shell, &resources),
                strand: gpu::bind(d, &self.strand, &resources),
                ramp,
            }
        } else {
            let field = &self.field[usize::from(scale >= 1.4)];
            Material::Glass(gpu::bind(
                d,
                &self.glass,
                &[uniform.as_entire_binding(), Tex(field), Samp(&self.linear)],
            ))
        };
        Coat {
            pixels,
            pose: None,
            detail_direction: None,
            texture: coat,
            msaa,
            detail,
            material,
        }
    }

    fn slot(&self, d: &w::Device, body: Option<(u32, bool)>, scale: f32) -> Slot {
        let uniform = gpu::buffer(d, Usage::UNIFORM | Usage::COPY_DST, &[[0f32; 4]; 11]);
        let coat = body.map(|(pixels, fur)| self.coat(d, &uniform, pixels, fur, scale));
        let detail = coat
            .as_ref()
            .map(|c| c.detail.create_view(&Default::default()));
        // Overlay-only slots never sample the coat or detail. Reuse an existing
        // binding for those inputs instead of allocating a render target per tile.
        let composite = gpu::bind(
            d,
            &self.face,
            &[
                uniform.as_entire_binding(),
                Tex(coat.as_ref().map_or(&self.eyes, |c| &c.texture)),
                Samp(&self.linear),
                Tex(detail.as_ref().unwrap_or(&self.eyes)),
                Tex(&self.eyes),
                Tex(&self.crest),
            ],
        );
        Slot {
            uniform,
            composite,
            coat,
            work: Default::default(),
        }
    }

    fn prepare<S>(
        &mut self,
        f: &mut Frame<'_, S>,
        slot_id: usize,
        rect: [f32; 4],
        width: f32,
        portrait: &Portrait,
    ) {
        let (d, q) = (f.device, f.queue);
        let [x, y, w, h] = rect;
        let model = &portrait.face;
        let fur = portrait.finish == Finish::Fluffy;
        let flat = portrait.finish == Finish::Flat;
        let color = portrait.color;
        let scale = w.min(width * 2.).clamp(96., 768.).round() / 100.;
        let pixels = (126. * scale).ceil().min(1024.) as u32;
        let body = model.placement.is_none().then_some((pixels, fur));
        if slot_id == self.slots.len() {
            self.slots.push(self.slot(d, body, scale));
        } else if self.slots[slot_id]
            .coat
            .as_ref()
            .map(|c| (c.pixels, c.msaa.is_some()))
            != body
        {
            self.slots[slot_id] = self.slot(d, body, scale);
        }
        let slot = &mut self.slots[slot_id];
        let [yaw, pitch] = model.angle;
        let view = [yaw.sin(), yaw.cos(), pitch.sin(), pitch.cos()];
        let mut e = model.eyes(width);
        let sweep = slot
            .work
            .sweep(model.mode == Mode::Work && !f.rt.reduced_motion, f.rt.t);
        if sweep > 0. {
            // Follow the ribbon with the eyes. Keep the expensive coat at its resting angle.
            e.origin[0] -= 1.65 * (sweep * std::f32::consts::TAU).sin();
            e.origin[1] += 0.85 * (sweep * std::f32::consts::PI).sin();
        }
        let rgb = if color == 5 && !flat {
            if fur { [0, 154, 252] } else { [0, 102, 255] }
        } else {
            let [_, r, g, b] = u32::from_str_radix(&PALETTE[color].1[1..], 16)
                .unwrap()
                .to_be_bytes();
            [r, g, b]
        };
        let [r, g, b] = rgb.map(|v| v as f32 / 255.);
        let detail = (scale / 2.56).min(1.);
        let shells = (5. * detail).ceil().max(2.);
        let passes = (8. * detail.sqrt()).ceil().max(2.);
        let [l, r_lid] = &model.lids;
        let (vw, vh) = (f.size.0 as f32, f.size.1 as f32);
        let data = [
            view,
            [r, g, b, f32::from(color == 5)],
            [pixels as f32, shells, 8. / passes, f32::from(detail <= 0.5)],
            [x / vw, y / vh, w / vw, h / vh],
            [e.pivot[0], e.pivot[1], e.roll.sin(), e.roll.cos()],
            [e.origin[0], e.origin[1], e.spacing, e.shear],
            [e.rx, e.ry, l.value, r_lid.value],
            [
                f32::from(l.wink),
                f32::from(r_lid.wink),
                f32::from(fur),
                f32::from(model.mode == Mode::Think),
            ],
            [100. / w, f32::from(f.srgb_blend()), f32::from(flat), sweep],
            [
                self.anchors[0],
                self.anchors[1],
                model.mode as u8 as f32,
                model.placement.map_or(0., |p| p[2]),
            ],
            model.mode.mouth(),
        ];
        q.write_buffer(&slot.uniform, 0, bytemuck::cast_slice(&data));
        let Some(slot) = &mut slot.coat else {
            return;
        };
        // Studio reuses the coat for turns below its 1/430-radian sampling grid.
        let direction = model.angle.map(|v| (v * 430.).round() as i32);
        if slot.detail_direction != Some(direction) {
            if fur {
                gpu::upload(q, &slot.detail, 0, &self.tuft.paint(view));
            } else {
                let mask = self.slices.mask(view, pixels);
                gpu::upload(q, &slot.detail, 0, mask.data());
            }
            slot.detail_direction = Some(direction);
        }
        // Flat and Glass share the silhouette. Only Glass needs the shaded coat.
        if flat || slot.pose == Some((direction, color)) {
            return;
        }
        let dirty_color = slot.pose.is_none_or(|(_, old)| old != color);
        slot.pose = Some((direction, color));
        let mut pass = f.encoder.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("Avatar coat"),
            color_attachments: &[Some(w::RenderPassColorAttachment {
                view: slot.msaa.as_ref().map_or(&slot.texture, |m| &m.0),
                depth_slice: None,
                resolve_target: fur.then_some(&slot.texture),
                ops: w::Operations {
                    load: w::LoadOp::Clear(w::Color::TRANSPARENT),
                    store: if fur {
                        w::StoreOp::Discard
                    } else {
                        w::StoreOp::Store
                    },
                },
            })],
            depth_stencil_attachment: slot.msaa.as_ref().map(|m| {
                w::RenderPassDepthStencilAttachment {
                    view: &m.1,
                    depth_ops: Some(w::Operations {
                        load: w::LoadOp::Clear(1.),
                        store: w::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }
            }),
            ..Default::default()
        });
        match &slot.material {
            Material::Fluffy {
                shell,
                strand,
                ramp,
            } => {
                if dirty_color {
                    gpu::upload(q, ramp, 0, &dye::ramp(rgb));
                }
                pass.set_pipeline(&self.shell);
                pass.set_bind_group(0, shell, &[]);
                let surface = &self.surfaces[usize::from(scale > 1.2) + usize::from(scale > 3.4)];
                pass.set_vertex_buffer(0, surface.vertices.slice(..));
                pass.set_index_buffer(surface.indices.slice(..), w::IndexFormat::Uint32);
                let layers = shells as u32 + u32::from(scale > 2.56);
                pass.draw_indexed(0..surface.count, 0, 0..layers);
                pass.set_pipeline(&self.strand);
                pass.set_bind_group(0, strand, &[]);
                pass.set_vertex_buffer(0, self.roots.slice(..));
                let count = (0..passes as u32)
                    .map(|p| (self.root_count - p).div_ceil(8))
                    .sum();
                pass.draw(0..8, 0..count);
            }
            Material::Glass(bind) => {
                pass.set_pipeline(&self.glass);
                pass.set_bind_group(0, bind, &[]);
                pass.draw(0..3, 0..1);
            }
        }
    }
}

impl<S: 'static> Compositor<S> for Renderer<S> {
    fn release_gpu(&mut self) {
        self.art = None;
    }
    fn render(&mut self, f: &mut Frame<'_, S>) {
        // A transition can put two instances of one portrait on screen at once.
        // The instance index links each draw to its own uniform in this frame.
        let visible: Vec<_> = f
            .effect_slots()
            .filter_map(|slot| {
                let portrait = (self.portrait)(&f.rt.state, slot.data)?;
                Some((slot.index, slot.rect, portrait, slot.rect[2] / slot.scale))
            })
            .collect();
        if visible.is_empty() {
            if let Some(art) = &mut self.art {
                art.slots.clear();
            }
            f.draw_ui();
            return;
        }
        if self.art.as_ref().is_none_or(|a| a.format != f.format) {
            self.art = Some(Art::new(f.device, f.queue, f.format));
        }
        let art = self.art.as_mut().unwrap();
        art.slots.truncate(visible.len());
        for (i, (_, rect, portrait, width)) in visible.iter().enumerate() {
            art.prepare(f, i, *rect, *width, portrait);
        }
        let clear = f.rt.clear_color();
        f.ui.prepare(
            f.device,
            f.queue,
            &mut f.rt.text.atlas,
            &f.rt.instances,
            f.size,
        );
        f.ui.draw_with(f.encoder, f.target, clear, &mut |pass, site| {
            let Ok(i) = visible.binary_search_by_key(&site.index, |v| v.0) else {
                return;
            };
            let slot = &art.slots[i];
            // Rune composites transitions in a smaller target with its own origin.
            if site.in_layer {
                let [x, y, w, h] = site.instance.rect;
                let [vw, vh] = site.size.map(|v| v as f32);
                let rect = [
                    (x - site.origin[0]) / vw,
                    (y - site.origin[1]) / vh,
                    w / vw,
                    h / vh,
                ];
                f.queue
                    .write_buffer(&slot.uniform, 3 * 16, bytemuck::cast_slice(&rect));
            }
            pass.set_pipeline(&art.face);
            pass.set_bind_group(0, &slot.composite, &[]);
            pass.draw(0..6, 0..1);
        });
    }
}
