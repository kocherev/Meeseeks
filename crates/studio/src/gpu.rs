use rune::wgpu::{self as w, util::DeviceExt};
pub const RGBA: w::TextureFormat = w::TextureFormat::Rgba8Unorm;
pub const DEPTH: w::TextureFormat = w::TextureFormat::Depth24Plus;

pub fn buffer<T: bytemuck::Pod>(d: &w::Device, usage: w::BufferUsages, data: &[T]) -> w::Buffer {
    d.create_buffer_init(&w::util::BufferInitDescriptor {
        label: None,
        usage,
        contents: bytemuck::cast_slice(data),
    })
}

pub fn texture(
    d: &w::Device,
    [width, height, depth]: [u32; 3],
    format: w::TextureFormat,
    samples: u32,
    mips: u32,
) -> w::Texture {
    let usage = if samples > 1 {
        w::TextureUsages::RENDER_ATTACHMENT
    } else {
        w::TextureUsages::TEXTURE_BINDING
            | w::TextureUsages::COPY_DST
            | if depth == 1 {
                w::TextureUsages::RENDER_ATTACHMENT
            } else {
                w::TextureUsages::empty()
            }
    };
    d.create_texture(&w::TextureDescriptor {
        label: None,
        size: w::Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
        mip_level_count: mips,
        sample_count: samples,
        dimension: if depth > 1 {
            w::TextureDimension::D3
        } else {
            w::TextureDimension::D2
        },
        format,
        usage,
        view_formats: &[],
    })
}
pub fn upload<T: bytemuck::Pod>(q: &w::Queue, t: &w::Texture, level: u32, data: &[T]) {
    let size = t.size().mip_level_size(level, t.dimension());
    let bytes = bytemuck::cast_slice(data);
    let stride = bytes.len() as u32 / size.height / size.depth_or_array_layers;
    q.write_texture(
        w::TexelCopyTextureInfo {
            mip_level: level,
            ..t.as_image_copy()
        },
        bytes,
        w::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(stride),
            rows_per_image: Some(size.height),
        },
        size,
    );
}
pub fn image(d: &w::Device, q: &w::Queue, pixmap: tiny_skia::Pixmap) -> w::TextureView {
    let t = texture(d, [pixmap.width(), pixmap.height(), 1], RGBA, 1, 1);
    upload(q, &t, 0, pixmap.data());
    t.create_view(&Default::default())
}
pub fn pile(d: &w::Device, q: &w::Queue) -> w::TextureView {
    let t = texture(d, [64; 3], w::TextureFormat::R8Unorm, 1, 7);
    let mut random = crate::model::Random(73021);
    let mut data: Vec<_> = (0..64 * 64 * 64)
        .map(|_| (256. * random.sample()) as u8)
        .collect();
    upload(q, &t, 0, &data);
    for level in 1..7 {
        let n = 64 >> level;
        let stride = 2 * n;
        let plane = stride * stride;
        for i in 0..n * n * n {
            let base = 2 * (i % n + (i / n % n) * stride + (i / n / n) * plane);
            let sum: u16 = [
                0,
                1,
                stride,
                stride + 1,
                plane,
                plane + 1,
                plane + stride,
                plane + stride + 1,
            ]
            .into_iter()
            .map(|j| data[base + j] as u16)
            .sum();
            data[i] = ((sum + 4) / 8) as u8;
        }
        data.truncate(n * n * n);
        upload(q, &t, level, &data);
    }
    t.create_view(&Default::default())
}
pub fn pipeline(
    d: &w::Device,
    source: &str,
    vertex: &str,
    fragment: &str,
    format: w::TextureFormat,
) -> w::RenderPipeline {
    let shader = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some(fragment),
        source: w::ShaderSource::Wgsl(format!("{}\n{source}", include_str!("common.wgsl")).into()),
    });
    let mesh = fragment == "fluffy";
    let strand = vertex == "strand";
    let layout = Some(w::VertexBufferLayout {
        array_stride: if strand { 32 } else { 24 },
        step_mode: if strand {
            w::VertexStepMode::Instance
        } else {
            w::VertexStepMode::Vertex
        },
        attributes: if strand {
            &w::vertex_attr_array![0=>Float32x3,1=>Float32x3,2=>Float32x2]
        } else {
            &w::vertex_attr_array![0=>Float32x3,1=>Float32x3]
        },
    });
    d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some(vertex),
        layout: None,
        vertex: w::VertexState {
            module: &shader,
            entry_point: Some(vertex),
            buffers: if mesh {
                std::slice::from_ref(&layout)
            } else {
                &[]
            },
            compilation_options: Default::default(),
        },
        primitive: w::PrimitiveState {
            topology: if strand {
                w::PrimitiveTopology::TriangleStrip
            } else {
                w::PrimitiveTopology::TriangleList
            },
            front_face: w::FrontFace::Cw,
            cull_mode: (mesh && !strand).then_some(w::Face::Back),
            ..Default::default()
        },
        depth_stencil: mesh.then_some(w::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(w::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: w::MultisampleState {
            count: if mesh { 4 } else { 1 },
            ..Default::default()
        },
        fragment: Some(w::FragmentState {
            module: &shader,
            entry_point: Some(fragment),
            targets: &[Some(w::ColorTargetState {
                format,
                blend: (fragment == "face").then_some(w::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: w::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}
pub fn bind(
    d: &w::Device,
    pipeline: &w::RenderPipeline,
    resources: &[w::BindingResource],
) -> w::BindGroup {
    let entries: Vec<_> = resources
        .iter()
        .enumerate()
        .map(|(i, r)| w::BindGroupEntry {
            binding: i as u32,
            resource: r.clone(),
        })
        .collect();
    d.create_bind_group(&w::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}
