//! Gram 钱包卡片。
//!
//! - 缩略卡（资料页 84×51）：背景（同大卡的材质配色）+ 点阵 + 贴纸 + 余额 + 小尺寸 3D 钻石
//!   + 银色芯片 + 竖排地址，几何按 400×243 设计稿等比缩放；
//! - 大卡（400×243 设计稿，等比缩放）：18 层卡片厚度、极光、黑胶纹、镜面高光、边缘光、星点、
//!   余额 / 卡名 / 竖排地址、QR 银牌芯片、3D 钻石；
//! - 材质：蓝卡用固定材质常量；礼物卡按 OKLCH 拟合（以蓝卡明度 / 彩度为基准套礼物色相）
//!   推导侧面 / 极光 / 边缘光 / 高光 / 投影；
//! - 蓝色卡面底图：81 系数八阶二维切比雪夫光场（CPU 采样 + 4×4 Bayer
//!   抖动），按（像素宽, 像素高, 配色）缓存纹理，不在每帧重算逐像素；
//! - 3D 倾斜：指针拖拽 ±34°/±26°（死区 4pt），松手按 340ms cubic-bezier(0.2,0.8,0.2,1) 回零；
//!   卡面按 perspective 1200px / origin 50% 45% 透视投影，文字 / 芯片按投影锚点定位
//!   （egui 的 TextShape 不能做透视剪切，属可接受的近似）。
//!
//! - 卡面贴纸层：按 areaPosition 百分比定位（stickers 模块，
//!   贴纸文件没落盘时整枚不显示，落盘后按入场关键帧贴到卡面上；
//! - 符号点阵：背景礼物的 symbol 贴纸按六边形抖动点阵铺在卡面上（pattern 模块，
//! 颜色走 CardMaterial
//! - 法币估值（`≈ US$12.34`）：调用方按 `fiat_label` 传入文本（`CardData::fiat`），
//!   汇率未知时不画这一行。
//!
//! 模块按职责拆分，对外路径为 `crate::ui::components::wallet_card`：
//! `state` 公开数据模型与卡片材质（OKLCH 配色）/ `paint` 绘制原语（透视投影、圆角 Mesh、
//! 光场底图、卡面与文字排版）/ `decor` 卡面装饰层（极光、黑胶、镜面高光、星点、边缘光）/
//! `chip` QR 银牌芯片 / `cards` 大卡与缩略卡的合成 / `animation` 3D 倾斜交互与回零 /
//! `tests` 单测。

mod animation;
mod cards;
mod chip;
mod decor;
pub(crate) mod media;
mod paint;
mod pattern;
mod state;
mod stickers;

#[cfg(test)]
mod tests;

pub use animation::tilt_interaction;
pub use cards::{fiat_label, paint, paint_mini};
pub use state::{CardData, Palette, StickerPlacement, TiltState};
pub use stickers::sticker_rect;

// ── 设计稿常量─────────────────────────────

/// 卡片设计稿宽度（逻辑 pt）。
pub const DESIGN_WIDTH: f32 = 400.0;
/// 卡片设计稿高度（逻辑 pt）。
pub const DESIGN_HEIGHT: f32 = 243.0;
/// 卡片圆角（相对 400 宽设计稿的像素值，小尺寸按比例缩放）。
pub const DESIGN_RADIUS: f32 = 15.0;

/// 厚度层数：THICKNESS_LAYERS 18 层，每层 0.8px，约 14px 侧边。
const THICKNESS_LAYERS: usize = 18;
const THICKNESS_STEP: f32 = 0.8;
/// 透视距离 1200px（不随卡片宽度缩放）。
const PERSPECTIVE: f32 = 1200.0;
/// 拖拽死区（pt）：按下后移动不足这个距离只当点击，不让卡片歪一下。
const TILT_DEAD_ZONE: f32 = 4.0;
const TILT_MAX_X: f32 = 26.0;
const TILT_MAX_Y: f32 = 34.0;
/// 回零过渡 340ms cubic-bezier(0.2, 0.8, 0.2, 1)。
const TILT_SETTLE_SECONDS: f32 = 0.34;
/// 指针横向 / 纵向归一化系数（半个卡宽 / 高为最大拖拽量，再放大 1.35）。
const TILT_SENSITIVITY: f32 = 1.35;
const TILT_NORMALIZED_LIMIT: f32 = 0.6;
