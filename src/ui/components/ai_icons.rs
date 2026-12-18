//! AI 供应商品牌图标：直接渲染原图（`assets/ai/*.svg` 取自各平台自己）。
//!
//! 用成熟稳定的 `resvg`（linebender/resvg，Apache-2.0/MIT）解析 + 光栅化 SVG，
//! 72x72 贴图按 key 缓存在 egui 临时数据里。这里不再手写 path 解析/填充/渐变代码。

use eframe::egui::{self, Color32, Pos2, Rect, TextureHandle, TextureOptions, Ui};

/// 一个供应商图标：
pub struct IconDef {
    pub key: &'static str,
    /// SVG 的运行时资源 key（如 assets/ai/openai.svg），见 src/assets.rs。
    svg_key: &'static str,
}

impl IconDef {
    /// 供应商 SVG 源码（首次渲染时读盘，之后走进程内缓存）。
    fn svg(&self) -> &'static str {
        crate::assets::text(self.svg_key)
    }
}

pub static ICONS: &[IconDef] = &[
    IconDef {
        key: "deepseek",
        svg_key: "assets/ai/deepseek.svg",
    },
    IconDef {
        key: "openai",
        svg_key: "assets/ai/openai.svg",
    },
    IconDef {
        key: "claude",
        svg_key: "assets/ai/claude.svg",
    },
    IconDef {
        key: "gemini",
        svg_key: "assets/ai/gemini.svg",
    },
    IconDef {
        key: "glm",
        svg_key: "assets/ai/glm.svg",
    },
    IconDef {
        key: "kimi",
        svg_key: "assets/ai/kimi.svg",
    },
    IconDef {
        key: "minimax",
        svg_key: "assets/ai/minimax.svg",
    },
    IconDef {
        key: "mimo",
        svg_key: "assets/ai/mimo.svg",
    },
    IconDef {
        key: "hunyuan",
        svg_key: "assets/ai/hunyuan.svg",
    },
    IconDef {
        key: "qwen",
        svg_key: "assets/ai/qwen.svg",
    },
];

/// 贴图边长（显示尺寸 24~36pt，1.5x DPI 下 72px 足够清晰）。
const TEX_SIZE: u32 = 72;

/// 降级用：1×1 全透明图像，贴到哪都看不见，但让失败路径也有合法返回值。
fn transparent_image() -> egui::ColorImage {
    egui::ColorImage::from_rgba_premultiplied([1, 1], &[0, 0, 0, 0])
}

/// 全部图标（顺序 = AI_ICONS）。
pub fn all() -> &'static [IconDef] {
    ICONS
}

/// 在 `rect` 里画一个供应商图标；key 为空或未知时什么都不画（调用方回退到首字母头像）。
pub fn paint(ui: &Ui, key: &str, rect: Rect) {
    if key.is_empty() || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let Some(def) = ICONS.iter().find(|i| i.key == key) else {
        return;
    };
    let id = ui.scope_id().with(("ai_provider_icon_tex", key));
    let cached = ui.ctx().data_mut(|d| d.get_temp::<TextureHandle>(id));
    let tex = match cached {
        Some(tex) => tex,
        None => {
            // 降级：内置资源解不开时缓存一张 1×1 透明贴图 —— 图标画不出来（调用方本就会
            // 回退首字母头像），不 panic、也不再每帧重试刷日志。
            let image = match rasterize(def) {
                Some(image) => image,
                None => transparent_image(),
            };
            let tex =
                ui.ctx()
                    .load_texture(format!("ai-provider-{key}"), image, TextureOptions::LINEAR);
            ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
            tex
        }
    };
    ui.painter().image(
        tex.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 用 resvg 把 SVG 光栅化成 72x72 premultiplied RGBA。
fn rasterize(def: &IconDef) -> Option<egui::ColorImage> {
    // 降级：内置 SVG 解析失败返回 None，调用方跳过这个供应商图标（不 panic）。
    let tree = match resvg::usvg::Tree::from_data(
        def.svg().as_bytes(),
        &resvg::usvg::Options::default(),
    ) {
        Ok(tree) => tree,
        Err(error) => {
            eprintln!("[ai-icons] 供应商 SVG 解析失败，跳过 {}：{error}", def.key);
            return None;
        }
    };
    let size = tree.size();
    let side = size.width().max(size.height()).max(1.0);
    let scale = TEX_SIZE as f32 / side;
    // 降级：贴图分配失败（内存不足）返回 None，调用方跳过这个供应商图标。
    let mut pixmap = match resvg::tiny_skia::Pixmap::new(TEX_SIZE, TEX_SIZE) {
        Some(pixmap) => pixmap,
        None => {
            eprintln!("[ai-icons] 供应商图标贴图分配失败，跳过 {}", def.key);
            return None;
        }
    };
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(egui::ColorImage::from_rgba_premultiplied(
        [TEX_SIZE as usize, TEX_SIZE as usize],
        pixmap.data(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个供应商图标都能解析并渲染出内容，key 不重复。
    #[test]
    fn icons_render_with_ink() {
        for def in ICONS {
            // 测试代码允许 expect（H12 例外三）：内置资源解不开就是测试失败。
            let image = rasterize(def).expect("供应商图标应能光栅化");
            let inked = image.pixels().iter().filter(|p| p.a() > 0).count();
            assert!(inked > 1000, "{}: 渲染结果为空（{}）", def.key, inked);
        }
        for (i, a) in ICONS.iter().enumerate() {
            for b in &ICONS[i + 1..] {
                assert_ne!(a.key, b.key);
            }
        }
    }
}
