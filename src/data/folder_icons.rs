//! 文件夹图标：TDLib `chatFolderIcon.name` 与 Telegram 符号字体
//! （`assets/fonts/telegram.ttf`）字形的映射。
//!
//! 这里只画描边字形，选中态靠颜色而不是实心化。
//! 表顺序就是 `FolderEntry.icon` / `FolderDraft.icon` 的下标；未知名称回退 0（Custom）。

/// 一个文件夹图标：TDLib 图标名 + Telegram 符号字体里的字形码点。
pub struct FolderIconDef {
    /// TDLib `chatFolderIcon.name`（`editChatFolder` 原样回传）。
    pub name: &'static str,
    /// `telegram.ttf`（家族 `telegram-symbols`）里的字形码点。
    pub glyph: u32,
}

/// 可选图标（顺序 = 编辑页图标浮层顺序 = 下标）。
pub const FOLDER_ICONS: &[FolderIconDef] = &[
    FolderIconDef {
        name: "Custom",
        glyph: 0xE962,
    },
    FolderIconDef {
        name: "All",
        glyph: 0xE954,
    },
    FolderIconDef {
        name: "Unread",
        glyph: 0xE9C1,
    },
    FolderIconDef {
        name: "Unmuted",
        glyph: 0xE958,
    },
    FolderIconDef {
        name: "Bots",
        glyph: 0xE95A,
    },
    FolderIconDef {
        name: "Channels",
        glyph: 0xE95C,
    },
    FolderIconDef {
        name: "Groups",
        glyph: 0xE95E,
    },
    FolderIconDef {
        name: "Private",
        glyph: 0xE960,
    },
    FolderIconDef {
        name: "Cat",
        glyph: 0xE933,
    },
    FolderIconDef {
        name: "Crown",
        glyph: 0xE935,
    },
    FolderIconDef {
        name: "Favorite",
        glyph: 0xE937,
    },
    FolderIconDef {
        name: "Flower",
        glyph: 0xE939,
    },
    FolderIconDef {
        name: "Game",
        glyph: 0xE93B,
    },
    FolderIconDef {
        name: "Home",
        glyph: 0xE940,
    },
    FolderIconDef {
        name: "Love",
        glyph: 0xE942,
    },
    FolderIconDef {
        name: "Mask",
        glyph: 0xE945,
    },
    FolderIconDef {
        name: "Party",
        glyph: 0xE948,
    },
    FolderIconDef {
        name: "Sport",
        glyph: 0xE94A,
    },
    FolderIconDef {
        name: "Study",
        glyph: 0xE94C,
    },
    FolderIconDef {
        name: "Trade",
        glyph: 0xE94E,
    },
    FolderIconDef {
        name: "Travel",
        glyph: 0xE950,
    },
    FolderIconDef {
        name: "Work",
        glyph: 0xE952,
    },
    FolderIconDef {
        name: "Book",
        glyph: 0xE9CD,
    },
    FolderIconDef {
        name: "Money",
        glyph: 0xE9CB,
    },
    FolderIconDef {
        name: "Light",
        glyph: 0xE9C9,
    },
    FolderIconDef {
        name: "Like",
        glyph: 0xE9C7,
    },
    FolderIconDef {
        name: "Note",
        glyph: 0xE9C5,
    },
    FolderIconDef {
        name: "Palette",
        glyph: 0xE9C3,
    },
    FolderIconDef {
        name: "Airplane",
        glyph: 0xE9D1,
    },
];

/// 默认图标（Custom，下标 0）。
fn default_def() -> &'static FolderIconDef {
    &FOLDER_ICONS[0]
}

/// 下标 → TDLib 图标名（越界回退 Custom）。
pub fn name(index: usize) -> &'static str {
    FOLDER_ICONS.get(index).unwrap_or_else(default_def).name
}

/// TDLib 图标名 → 下标（未知回退 0 = Custom）。
pub fn index(name: &str) -> usize {
    FOLDER_ICONS
        .iter()
        .position(|icon| icon.name == name)
        .unwrap_or(0)
}

/// 下标 → 字形码点（越界回退 Custom）。
pub fn glyph(index: usize) -> u32 {
    FOLDER_ICONS.get(index).unwrap_or_else(default_def).glyph
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_and_index_round_trip() {
        for (expected, icon) in FOLDER_ICONS.iter().enumerate() {
            assert_eq!(index(icon.name), expected, "{:?} 下标漂移", icon.name);
            assert_eq!(name(expected), icon.name);
            assert_eq!(glyph(expected), icon.glyph);
        }
    }

    #[test]
    fn unknown_values_fall_back_to_custom() {
        assert_eq!(index("NotAnIcon"), 0);
        assert_eq!(name(FOLDER_ICONS.len() + 5), "Custom");
        // 每个字形都在私有使用区（符号字体只往这里放图标）。
        assert!(FOLDER_ICONS
            .iter()
            .all(|icon| (0xE000..=0xF8FF).contains(&icon.glyph)));
    }
}
