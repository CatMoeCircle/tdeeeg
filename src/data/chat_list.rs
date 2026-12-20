//! 会话列表分组标签的框架无关数据与构造逻辑。

use crate::data::icons::Icon;
use crate::data::text::{FolderKind, FolderSource};
use crate::store::models::{ChatItem, TdFolder};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FolderTab {
    pub name: String,
    pub icon: Icon,
    pub source: FolderSource,
}

impl FolderTab {
    pub fn matches(&self, item: &ChatItem) -> bool {
        self.source.matches(item)
    }
}

/// 主列表标签（真实模式下按 TDLib 的 main_chat_list_position 插入分组栏）。
pub fn main_tab() -> FolderTab {
    FolderTab {
        name: crate::i18n::tr("FilterAllChats", "FilterAllChats"),
        icon: Icon::Chat,
        source: FolderSource::Main,
    }
}

/// TDLib 聊天文件夹 → 分组标签（main_chat_list_position = 0 起，-1 = 最后）。
pub fn tabs_from_tdlib(folders: &[TdFolder], main_position: i32) -> Vec<FolderTab> {
    let main_pos = if main_position < 0 {
        folders.len()
    } else {
        (main_position as usize).min(folders.len())
    };
    let mut tabs = Vec::with_capacity(folders.len() + 1);
    for (index, folder) in folders.iter().enumerate() {
        if index == main_pos {
            tabs.push(main_tab());
        }
        tabs.push(FolderTab {
            name: folder.name.clone(),
            icon: folder_icon(&folder.icon_name),
            source: FolderSource::Folder(folder.id),
        });
    }
    if main_pos >= folders.len() {
        tabs.push(main_tab());
    }
    tabs
}

fn folder_icon(name: &str) -> Icon {
    match name {
        "All" | "Chats" => Icon::Chat,
        "Unread" => Icon::BellRing,
        "Bots" => Icon::Bot,
        "Contacts" => Icon::Contacts,
        "Groups" | "GroupsAndChannels" => Icon::Users,
        "Channels" => Icon::Megaphone,
        "NonContacts" => Icon::UserRound,
        "NewChats" => Icon::Plus,
        "Archived" => Icon::Archive,
        "Reminders" => Icon::Bell,
        "Crypto" => Icon::Globe,
        _ => Icon::Folder,
    }
}

/// 示例数据构建自带的演示文件夹 id：一个只包含官方频道的分组。
///
/// 仅 demo 构建使用（见 store::mock 的官方频道示例与 default_tabs）。
pub const DEMO_OFFICIAL_CHANNELS_FOLDER_ID: i32 = 11;

/// 示例数据构建的静态分组：全部 / 官方频道 / 私聊 / 群组 / 频道 / 机器人。
///
/// 「官方频道」是一个真正的聊天文件夹（FolderSource::Folder），按 folder_ids /
/// folder_positions 过滤与排序；其余标签沿用 demo 的静态分类。
pub fn default_tabs() -> Vec<FolderTab> {
    vec![
        main_tab(),
        FolderTab {
            name: crate::i18n::tr_owned("own.ui.official_channel"),
            icon: Icon::Megaphone,
            source: FolderSource::Folder(DEMO_OFFICIAL_CHANNELS_FOLDER_ID),
        },
        FolderTab {
            name: crate::i18n::tr_owned("AutodownloadPrivateChats"),
            icon: Icon::Contacts,
            source: FolderSource::Category(FolderKind::Private),
        },
        FolderTab {
            name: crate::i18n::tr_owned("FilterGroups"),
            icon: Icon::MessagesSquare,
            source: FolderSource::Category(FolderKind::Group),
        },
        FolderTab {
            name: crate::i18n::tr_owned("FilterChannels"),
            icon: Icon::Megaphone,
            source: FolderSource::Category(FolderKind::Channel),
        },
        FolderTab {
            name: crate::i18n::tr_owned("ChannelBots"),
            icon: Icon::Bot,
            source: FolderSource::Category(FolderKind::Bot),
        },
    ]
}
