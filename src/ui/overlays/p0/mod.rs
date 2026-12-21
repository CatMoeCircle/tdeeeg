//! p0：P0 聊天动作宿主（草稿状态 / 宿主分派 / 各类弹窗渲染）。
//!
//! 模块按职责拆分，对外路径为 `crate::ui::overlays::p0`：
//! 本文件只负责挂载子模块并按原路径重新导出公开条目，调用点无需改动。

mod common;
mod compose;
mod dialog;
mod forward;
mod host;
mod state;

pub use host::P0Ui;
pub use state::{
    ChecklistDraft, ContactPickerDraft, CreateDraft, DeleteActionGroup, DeleteAdmin,
    DeleteCommunity, DeleteDraft, DeleteRequest, DeleteSender, DeleteSenderKey, ForwardDraft,
    ForwardOptions, LocationDraft, NewChatDraft, P0Action, P0Data, P0Dialog, PollMediaPick,
    PollPreviewKind, ReportDraft, ReportReason,
};

pub use compose::map_rect;
