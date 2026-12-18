//! 网格与模型表：语义长度校验、属性去交错与 VAO/VBO 上传。
//!
//! 素材来自 assets/diamond/models（Telegram 官方烘焙数据），由 render 在初始化时从
//! 运行时资源目录读取（见 src/assets.rs）；表语义长度不对时立刻报错，而不是静默渲染
//! 一坨错误几何。

use glow::HasContext;

use super::{FRAME_COUNT, FRAME_FLOATS};

// ─────────────────────────── 模型表素材 ───────────────────────────

pub(super) struct Mesh {
    pub(super) vao: glow::VertexArray,
    pub(super) buffers: Vec<glow::Buffer>,
    pub(super) count: i32,
}

pub(super) fn load_floats(bytes: &[u8], name: &str) -> Result<Vec<f32>, String> {
    if bytes.len() % 4 != 0 {
        return Err(format!(
            "diamond {name}: 长度 {} 不是 float32 对齐",
            bytes.len()
        ));
    }
    let mut out = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks_exact(4) {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(out)
}

/// 各表语义长度校验：拿错数据时立刻报错，而不是静默渲染一坨错误几何。
pub(super) fn validate_tables(
    frames: &[f32],
    planes: &[f32],
    anchors: &[f32],
    widths: &[f32],
    facet_projection: &[f32],
    camera: &[f32],
    vertices: &[f32],
    main: &[f32],
    small: &[f32],
) -> Result<(), String> {
    if anchors.len() != 64 || widths.len() != 91 || facet_projection.len() != 4 || camera.len() != 3
    {
        return Err("unexpected diamond camera data".to_owned());
    }
    if frames.len() != FRAME_COUNT * FRAME_FLOATS || planes.len() != 17 * 4 {
        return Err("unexpected diamond animation data".to_owned());
    }
    if vertices.len() % 12 != 0 || main.len() % 8 != 0 || small.len() % 8 != 0 {
        return Err("unexpected diamond mesh data".to_owned());
    }
    Ok(())
}

/// 把交错的顶点数据按属性拆成 3 个 vec4 数组（deinterleave）。
pub(super) fn deinterleave(mesh: &[f32], attributes: usize, count: usize) -> Vec<Vec<f32>> {
    let mut out: Vec<Vec<f32>> = (0..attributes).map(|_| vec![0.0f32; count * 4]).collect();
    for v in 0..count {
        for a in 0..attributes {
            for c in 0..4 {
                out[a][v * 4 + c] = mesh[(v * attributes + a) * 4 + c];
            }
        }
    }
    out
}

pub(super) unsafe fn create_mesh(gl: &glow::Context, arrays: &[Vec<f32>]) -> Result<Mesh, String> {
    let vao = gl
        .create_vertex_array()
        .map_err(|e| format!("diamond: createVertexArray: {e}"))?;
    gl.bind_vertex_array(Some(vao));
    let mut buffers = Vec::with_capacity(arrays.len());
    for (index, data) in arrays.iter().enumerate() {
        let buffer = gl
            .create_buffer()
            .map_err(|e| format!("diamond: createBuffer: {e}"))?;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
        let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 4);
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(index as u32);
        gl.vertex_attrib_pointer_f32(index as u32, 4, glow::FLOAT, false, 0, 0);
        buffers.push(buffer);
    }
    gl.bind_vertex_array(None);
    gl.bind_buffer(glow::ARRAY_BUFFER, None);
    let count = arrays.first().map(|a| (a.len() / 4) as i32).unwrap_or(0);
    Ok(Mesh {
        vao,
        buffers,
        count,
    })
}
