//! 钱包 / Stars / Gram 收入 设置页（三个页面）。
//!
//! 由 `settings_wallet` 独占维护。
//! - 钱包页：页头（返回 / 刷新 / 更多下拉）、TON 钱包卡（地址 /
//!   余额 / 二维码芯片）、收款 / 转账、交易记录 / 收藏品 Tab（Tab 条只在有收藏品时出现）、
//!   助记词备份（二次确认 → 两步验证 → 词条）、云端备份状态、免手续费转账额度；
//!   收款 / 转账 / 交易详情 / 助记词都是弹窗（egui::Modal）；
//! - Stars 页：头部主视觉（星标 + 余额 + 更新于）、充值 / 交易明细 / 提现操作行、
//!   吸顶方向 Tabs（全部 / 收入 / 支出）+ 交易列表；充值与提现是 `egui::Modal` 弹窗；
//! - Gram 收入页：头部主视觉（钻石 + 未提现余额 + 总收益 / 美元估值 + 提现状态）、
//!   提现 / 刷新操作行、方向 Tabs + 交易列表、提现说明弹窗。
//!
//! 用 dialog / 下拉菜单 / 二次确认页承载的交互：钱包页与 Stars / Gram 收入页都按
//! 用 `egui::Modal` 弹窗；展开状态存在 `settings.wallet_extra`（见 `src/settings/wallet.rs`）。
//! 页面通过 SettingsCommand 提交刷新、分页、转账、助记词导出与 Stars 提现；数据由 App/TDLib 更新。
//!
//! 本模块按职责拆成子模块（mod.rs 只留模块声明与对外重导出）：
//! types 共享常量 / 格式化 / 弹窗骨架；page 钱包页；actions 收款 / 转账按钮；
//! transactions 交易流水行；star_detail 交易详情弹窗；gram Stars 与 Gram 收入页。

mod actions;
mod gram;
mod page;
mod star_detail;
mod transactions;
mod types;

pub use gram::{gram_revenue_page, stars_page};
pub use page::wallet_page;
