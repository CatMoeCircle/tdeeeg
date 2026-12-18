//! 社区弹窗的契约数据：详情 / 设置弹窗的数据、本地状态与产出动作。

use std::path::PathBuf;

use eframe::egui;

use crate::store::models::AvatarPhoto;

// ── 契约数据类型（与 app/community.rs 的对接面，字段名/可见性固定）──────────

/// 社区对话列表的一行（详情弹窗 / 设置弹窗共用）。
pub struct CommunityChatRowData {
    pub chat_id: i64,
    pub title: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    pub preview: String,
    pub time: String,
    pub type_label: String,
    pub hidden: bool,
    pub joined: bool,
}

/// 社区详情弹窗的数据。
pub struct CommunityDetailData {
    pub community_id: i64,
    pub name: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    pub is_admin: bool,
    pub loading: bool,
    pub rows: Vec<CommunityChatRowData>,
}

/// 社区详情弹窗的本地状态。
#[derive(Default)]
pub struct CommunityDetailState {
    pub open: bool,
    pub settings_open: bool,
}

/// 详情弹窗产出的动作。
pub enum CommunityDetailAction {
    /// 点击了社区对话行：打开该会话。
    OpenChat(i64),
    /// 点击了右上角设置钮（仅管理员）：打开社区设置弹窗。
    OpenSettings,
    /// 关闭详情（X / 点遮罩 / Esc）。
    Close,
}

/// 社区设置弹窗的数据。
pub struct CommunitySettingsData {
    pub community_id: i64,
    pub name: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    pub is_owner: bool,
    pub can_edit_chat_list: bool,
    pub administrator_count: i32,
    pub add_chat_request_count: i32,
    pub banned_count: i32,
    pub rows: Vec<CommunityChatRowData>,
    pub loading_chats: bool,
    pub saving: bool,
    pub photo_preview: Option<egui::TextureHandle>,
}

/// 社区设置弹窗的本地状态（草稿：名称 / 谁可添加聊天 / 已选头像 / 删除确认）。
#[derive(Default)]
pub struct CommunitySettingsState {
    pub open: bool,
    pub edit_name: String,
    pub who_add_all_members: bool,
    pub picked_photo: Option<PathBuf>,
    pub confirm_delete: bool,
    pub error: Option<String>,
}

/// 设置弹窗产出的动作。
pub enum CommunitySettingsAction {
    /// 点击了社区对话行：打开该会话。
    OpenChat(i64),
    /// 点击「更改头像」：由调用方弹文件选择框，选好后写 state.picked_photo。
    PickPhoto,
    /// 点击「保存」：调用方按 state 里的草稿算 diff 后发请求。
    Save,
    /// 删除确认弹窗里点了红色「删除」：调用方发 deleteCommunity。
    Delete,
    /// 关闭设置（返回 / 点遮罩 / Esc）。
    Close,
}
