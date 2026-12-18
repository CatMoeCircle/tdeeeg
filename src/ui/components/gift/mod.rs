//! 资料页礼物：普通 / NFT 升级礼物卡片、礼物列表宫格、礼物详情弹窗
//! （112px 宫格卡片、NFT 渐变背景 + 编号丝带；详情行模型）。
//!
//! NFT 的「背景」不是位图：backdrop.colors 的四色画边缘底色 + 200×200 居中径向
//! 光晕，图案层用 symbol.sticker 按棋盘格平铺；「横幅」是右上角 58×58 的
//! clip-path 对角丝带（linear-gradient(center→edge) + 旋转 45° 的 #编号）。
//! 所有尺寸按上述规格自绘，不引额外素材。
//!
//! 模块按职责拆分，对外路径为 `crate::ui::components::gift`：
//! `types` 详情行模型与格式化 / `card` 礼物卡与贴纸、纹理绘制 /
//! `list` 礼物宫格与收藏夹胶囊 / `detail` 礼物详情弹窗。

mod card;
mod detail;
mod list;
mod types;

pub use card::{card, hidden_marker, paint_sticker, CELL};
pub use detail::detail_dialog;
pub use list::grid;
