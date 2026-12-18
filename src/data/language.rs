//! 语言页动作（纯数据）。

/// 语言页动作：刷新 TDLib 列表 / 应用某个语言包。
#[derive(Clone, Debug)]
pub enum LanguageAction {
    Refresh,
    Apply {
        pack_id: String,
        native_name: String,
    },
}
