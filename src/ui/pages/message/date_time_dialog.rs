//! 插入日期弹窗
//!
//! 内容区就是通用日历组件（`ui::components::date_picker`）；本文件只负责弹窗外壳、
//! 按钮条与「确认 / 取消」结果，不重复实现日期换算与网格绘制。
//!
//! 弹窗用 `ModalSpec` 的窄版：宽度贴着日历、左右内边距收到 12，并关掉标题栏 / 底栏的分隔线
//! ——日历本身就是一整块内容，画了线反而把它切成三截。

use std::cell::RefCell;

use eframe::egui::{self, Ui};

use crate::i18n;
use crate::ui::components::date_picker::{self, DatePickerState};
use crate::ui::components::settings_kit::{self, ModalChoice, ModalSpec};

/// 日期选择草稿：直接持有组件状态，弹窗每帧把它交给 `date_picker::show`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateTimeDraft {
    pub picker: DatePickerState,
}

impl Default for DateTimeDraft {
    fn default() -> Self {
        Self::new(now_unix())
    }
}

impl DateTimeDraft {
    /// 默认「现在 + 10 分钟」
    pub fn new(now: i64) -> Self {
        Self {
            picker: DatePickerState::from_timestamp(now.saturating_add(600)),
        }
    }

    pub fn unix_time(&self) -> Option<i64> {
        self.picker.to_timestamp()
    }
}

/// 日期选择结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateTimeAction {
    /// 选中的时间点 + 是否带时间（关掉「包含时间」时实体只显示日期）。
    Picked {
        unix_time: i64,
        has_time: bool,
    },
    Cancelled,
}

/// 弹窗（每帧调用；`open` 由 App 持有）。返回 Some(action) 表示本帧产生的交互。
pub fn panel(ctx: &egui::Context, draft: &mut DateTimeDraft, _now: i64) -> Option<DateTimeAction> {
    let mut result = None;
    // modal_dialog 的 content / footer 是两个 FnOnce，都要读写状态；用 RefCell 共享，
    // 最后由外层写回（与 schedule_dialog 同构）。
    let cell = RefCell::new(std::mem::take(draft));
    // 标题要先落成局部变量：ModalSpec 借用它，临时值活不过这一句（E0716）。
    let title = i18n::tr("RelativeDateAddDate", "添加日期");
    let spec = ModalSpec::new("composer-insert-date", &title, 304.0)
        .content_pad(12.0)
        .dividers(false);
    let outcome = settings_kit::modal_dialog_spec(
        ctx,
        spec,
        |ui: &mut Ui| {
            let mut state = cell.borrow_mut();
            date_picker::show(ui, &mut state.picker);
        },
        // 底部只留「确认」：取消就是点右上角的关闭（或点遮罩），不再单独放按钮。
        Some(|ui: &mut Ui| -> ModalChoice {
            let state = cell.borrow();
            if settings_kit::button(ui, &i18n::tr("OK", "确定"), true) {
                if let Some(at) = state.unix_time() {
                    result = Some(DateTimeAction::Picked {
                        unix_time: at,
                        has_time: state.picker.has_time,
                    });
                    return ModalChoice::Primary;
                }
            }
            ModalChoice::None
        }),
    );
    *draft = cell.into_inner();
    if outcome.closed && result.is_none() {
        result = Some(DateTimeAction::Cancelled);
    }
    result
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::calendar;

    #[test]
    fn draft_defaults_to_ten_minutes_ahead() {
        let draft = DateTimeDraft::new(1_800_000_000);
        assert_eq!(draft.unix_time(), Some(1_800_000_600));
    }

    #[test]
    fn draft_timestamp_matches_local_fields() {
        let draft = DateTimeDraft::default();
        let at = draft.unix_time().expect("默认时间合法");
        let (year, month, day, _, _) = calendar::local_parts(at);
        assert_eq!(draft.picker.year, year);
        assert_eq!(draft.picker.month, month);
        assert_eq!(draft.picker.day as i32, day);
    }
}
