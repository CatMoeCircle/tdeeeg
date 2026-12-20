//! demo 构建的社区弹窗示例数据与调试钩子（TD_COMMUNITY_DEMO）。

use std::cell::RefCell;
use std::sync::OnceLock;

use eframe::egui::{self, Pos2, Ui};

use super::detail::detail_dialog;
use super::settings::settings_dialog;
use super::types::{
    CommunityChatRowData, CommunityDetailAction, CommunityDetailData, CommunityDetailState,
    CommunitySettingsAction, CommunitySettingsData, CommunitySettingsState,
};

// ── demo 构建：示例数据 + 调试钩子（TD_COMMUNITY_DEMO）────────
//
// 打开方式（demo 构建）：给 app 渲染循环加一行
//     #[cfg(feature = "demo")]
//     crate::ui::overlays::community_dialogs::demo_ui(ui);
// 然后 TD_COMMUNITY_DEMO=detail|settings|both cargo demo 启动即弹窗：
// - detail（默认值之一）：只开社区详情；
// - settings / both：详情 + 设置弹窗同时打开（设置在最上层），可直接截设置页；
// - 不设置该环境变量时 demo_ui 什么都不画。

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Detail,
    Settings,
    Both,
}

/// 调试钩子：TD_COMMUNITY_DEMO=detail|settings|both（未设置 = 关闭）。
fn mode() -> Option<Mode> {
    static MODE: OnceLock<Option<Mode>> = OnceLock::new();
    *MODE.get_or_init(|| {
        let Ok(value) = std::env::var("TD_COMMUNITY_DEMO") else {
            return None;
        };
        match value.trim() {
            "detail" | "1" => Some(Mode::Detail),
            "settings" => Some(Mode::Settings),
            "both" => Some(Mode::Both),
            _ => None,
        }
    })
}

fn demo_rows() -> Vec<CommunityChatRowData> {
    vec![
        CommunityChatRowData {
            chat_id: 1001,
            title: "产品讨论".to_owned(),
            accent: 5,
            photo: None,
            preview: "这版社区弹窗的间距已经对齐了，大家看看".to_owned(),
            time: "14:32".to_owned(),
            type_label: crate::i18n::tr_owned("FilterGroups"),
            hidden: false,
            joined: true,
        },
        CommunityChatRowData {
            chat_id: 1002,
            title: "更新日志".to_owned(),
            accent: 2,
            photo: None,
            preview: "tdeeeg 0.9.0 更新内容一览".to_owned(),
            time: "12:08".to_owned(),
            type_label: crate::i18n::tr_owned("FilterChannels"),
            hidden: false,
            joined: true,
        },
        CommunityChatRowData {
            chat_id: 1003,
            title: "设计资源".to_owned(),
            accent: 4,
            photo: None,
            preview: "新的图标包和字体规范已上传".to_owned(),
            time: "ShortYesterday".to_owned(),
            type_label: crate::i18n::tr_owned("FilterGroups"),
            hidden: false,
            joined: true,
        },
        CommunityChatRowData {
            chat_id: 1004,
            title: "公告频道".to_owned(),
            accent: 1,
            photo: None,
            preview: "社区规则 2.0 生效".to_owned(),
            time: "own.legacy.monday_792c34e7".to_owned(),
            type_label: crate::i18n::tr_owned("FilterChannels"),
            hidden: false,
            joined: false,
        },
        CommunityChatRowData {
            chat_id: 1005,
            title: "闲聊群".to_owned(),
            accent: 3,
            photo: None,
            preview: "今晚有语音房".to_owned(),
            time: "own.legacy.monday_792c34e7".to_owned(),
            type_label: crate::i18n::tr_owned("FilterGroups"),
            hidden: false,
            joined: false,
        },
        CommunityChatRowData {
            chat_id: 1006,
            title: "管理员频道".to_owned(),
            accent: 0,
            photo: None,
            preview: String::new(),
            time: String::new(),
            type_label: crate::i18n::tr_owned("FilterChannels"),
            hidden: true,
            joined: false,
        },
    ]
}

fn demo_detail() -> CommunityDetailData {
    CommunityDetailData {
        community_id: 9001,
        name: "tdeeeg 社区".to_owned(),
        accent: 5,
        photo: None,
        is_admin: true,
        loading: false,
        rows: demo_rows(),
    }
}

fn demo_settings() -> CommunitySettingsData {
    CommunitySettingsData {
        community_id: 9001,
        name: "tdeeeg 社区".to_owned(),
        accent: 5,
        photo: None,
        is_owner: true,
        can_edit_chat_list: false,
        administrator_count: 3,
        add_chat_request_count: 12,
        banned_count: 2,
        rows: demo_rows(),
        loading_chats: false,
        saving: false,
        photo_preview: None,
    }
}

/// demo 弹窗的完整状态：示例数据 + 两个弹窗的本地状态。
pub struct DemoCommunity {
    detail: CommunityDetailData,
    detail_state: CommunityDetailState,
    settings: CommunitySettingsData,
    settings_state: CommunitySettingsState,
}

impl DemoCommunity {
    pub fn new() -> Self {
        let mode = mode().unwrap_or(Mode::Detail);
        let detail = demo_detail();
        let settings = demo_settings();
        let mut settings_state = CommunitySettingsState::default();
        settings_state.edit_name = settings.name.clone();
        settings_state.who_add_all_members = settings.can_edit_chat_list;
        let settings_open = matches!(mode, Mode::Settings | Mode::Both);
        settings_state.open = settings_open;
        Self {
            detail,
            detail_state: CommunityDetailState {
                open: true,
                settings_open,
            },
            settings,
            settings_state,
        }
    }

    /// 渲染两个弹窗并处理动作（demo 只打日志 / 关窗，不发请求）。
    pub fn show(&mut self, ui: &mut Ui) {
        let detail_actions = detail_dialog(ui, &self.detail, &mut self.detail_state);
        for action in detail_actions {
            match action {
                CommunityDetailAction::OpenSettings => {
                    self.settings_state.open = true;
                    self.settings_state.edit_name = self.detail.name.clone();
                    self.settings_state.who_add_all_members = self.settings.can_edit_chat_list;
                    self.detail_state.settings_open = true;
                }
                CommunityDetailAction::OpenChat(chat_id) => {
                    eprintln!("[community-demo] 打开会话 {chat_id}");
                    self.detail_state.open = false;
                    self.detail_state.settings_open = false;
                    self.settings_state.open = false;
                }
                CommunityDetailAction::Close => {
                    self.detail_state.open = false;
                    self.detail_state.settings_open = false;
                    self.settings_state.open = false;
                }
            }
        }
        // 设置开关由详情决定：详情被关掉时设置也一起关。
        if !self.detail_state.open {
            self.settings_state.open = false;
        }
        if !self.settings_state.open {
            return;
        }
        let settings_actions = settings_dialog(ui, &self.settings, &mut self.settings_state);
        for action in settings_actions {
            match action {
                CommunitySettingsAction::OpenChat(chat_id) => {
                    eprintln!("[community-demo] 设置页打开会话 {chat_id}");
                    self.settings_state.open = false;
                    self.detail_state.settings_open = false;
                }
                CommunitySettingsAction::PickPhoto => {
                    eprintln!("[community-demo] 请求选头像（demo 不弹文件框）");
                }
                CommunitySettingsAction::Save => {
                    // 模拟保存成功：草稿写回数据、清掉已选头像。
                    if self.settings_state.picked_photo.take().is_some() {
                        eprintln!("[community-demo] 保存头像");
                    }
                    let name = self.settings_state.edit_name.trim().to_owned();
                    if !name.is_empty() {
                        self.settings.name = name;
                    }
                    self.settings.can_edit_chat_list = self.settings_state.who_add_all_members;
                    eprintln!("[community-demo] Save");
                }
                CommunitySettingsAction::Delete => {
                    eprintln!("[community-demo] Delete community");
                    self.settings_state.open = false;
                    self.detail_state.open = false;
                    self.detail_state.settings_open = false;
                }
                CommunitySettingsAction::Close => {
                    self.settings_state.open = false;
                    self.detail_state.settings_open = false;
                }
            }
        }
    }
}

impl Default for DemoCommunity {
    fn default() -> Self {
        Self::new()
    }
}

/// app 层只需在 demo 渲染循环里加一行 community_dialogs::demo_ui(ui)。
pub fn demo_ui(ui: &mut Ui) {
    if mode().is_none() {
        return;
    }
    thread_local! {
        static DEMO: RefCell<Option<DemoCommunity>> = const { RefCell::new(None) };
    }
    DEMO.with(|slot| {
        let mut slot = slot.borrow_mut();
        let demo = slot.get_or_insert_with(DemoCommunity::new);
        let ctx = ui.ctx().clone();
        egui::Area::new(egui::Id::unique("community_dialogs_demo"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::ZERO)
            .show(&ctx, |ui| {
                ui.set_min_size(ctx.viewport_rect().size());
                demo.show(ui);
            });
    });
}
