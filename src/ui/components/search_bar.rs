//! 对话列表顶部搜索栏：
//!
//! 几何 / 动画照 Tailwind class 与 CSS 关键帧换算（px 当 pt）：
//! - 行：外层 `px-1 pt-1 pb-1` 由左栏 Frame 承担，这里只占「输入条 36 + 下 4」= 40；
//! - 返回按钮槽位 `.search-back-slot`：`w-9`（36）随搜索态从 0 撑开，
//!   `width/margin` 0.28s `cubic-bezier(.4,0,.2,1)`、透明度 0.22s；
//!   收起时 `margin-right: -0.5rem`（-8）抵消父级 `gap-2`；
//! - 槽位里的圆形按钮：`w-9 h-9` 玻璃面 + `ArrowLeft w-4.5`（18），
//!   展开时 `search-back-pop` 0.32s 从 `scale(.7)` / alpha 0 弹到 1；
//! - 输入胶囊：`rounded-full` 玻璃面；soft 是 `pl-8 pr-8 py-2`，其它 `pl-7 pr-8 py-1.5`；
//! - 右端 `+`：`w-6 h-6`、`right-1`，搜索态隐藏。

use eframe::egui::{self, Pos2, Rect, Sense, Ui, Vec2};

use crate::settings::FolderStyle;
use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 输入胶囊高度：输入行 36。
pub const BAR_H: f32 = 36.0;
/// 整行占位高度：36 + `pb-1`(4)。
pub const ROW_H: f32 = BAR_H + 4.0;
/// 返回按钮 / 槽位宽度：`w-9` = 36。
const BACK: f32 = 36.0;
/// 父级 `gap-2` = 8。
const GAP: f32 = 8.0;

/// CSS `cubic-bezier(0.4, 0, 0.2, 1)`（Material standard easing）。
pub fn ease_standard(t: f32) -> f32 {
    cubic_bezier(0.4, 0.0, 0.2, 1.0, t)
}

/// 三次贝塞尔缓动：给定 x 求 y（与 CSS cubic-bezier 完全一致）。
pub fn cubic_bezier(p1x: f32, p1y: f32, p2x: f32, p2y: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let cx = 3.0 * p1x;
    let bx = 3.0 * (p2x - p1x) - cx;
    let ax = 1.0 - cx - bx;
    let cy = 3.0 * p1y;
    let by = 3.0 * (p2y - p1y) - cy;
    let ay = 1.0 - cy - by;
    let sample_x = |u: f32| ((ax * u + bx) * u + cx) * u;
    let sample_dx = |u: f32| (3.0 * ax * u + 2.0 * bx) * u + cx;
    let mut u = t;
    for _ in 0..8 {
        let x = sample_x(u) - t;
        if x.abs() < 1e-5 {
            return ((ay * u + by) * u + cy) * u;
        }
        let d = sample_dx(u);
        if d.abs() < 1e-6 {
            break;
        }
        u -= x / d;
    }
    // Newton 不收敛时二分兜底（保证任何参数都返回稳定进度）。
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    let mut u = t.clamp(0.0, 1.0);
    for _ in 0..24 {
        let x = sample_x(u);
        if (x - t).abs() < 1e-5 {
            break;
        }
        if x < t {
            lo = u;
        } else {
            hi = u;
        }
        u = (lo + hi) * 0.5;
    }
    ((ay * u + by) * u + cy) * u
}

/// 搜索态切换的过渡状态（槽位撑开 + 返回按钮弹出）。
#[derive(Debug)]
pub struct Anim {
    /// 槽位宽度进度 0..1（0 = 收起，1 = 展开）
    pub slot: f32,
    /// 槽位内容透明度 0..1
    pub opacity: f32,
    /// 返回按钮缩放 0.7..1
    pub scale: f32,
    /// 调试冻结进度（TD_SEARCH_ANIM，截图验收动画中段；None = 正常播放）
    pub freeze: Option<f32>,
    target: bool,
    started: f64,
    from: (f32, f32, f32),
    animating: bool,
}

impl Default for Anim {
    fn default() -> Self {
        Self {
            slot: 0.0,
            opacity: 0.0,
            scale: 0.7,
            freeze: None,
            target: false,
            started: 0.0,
            from: (0.0, 0.0, 0.7),
            animating: false,
        }
    }
}

impl Anim {
    /// 每帧推进过渡；动画期间主动请求重绘（egui 静态界面不会自己出帧）。
    pub fn update(&mut self, ctx: &egui::Context, searching: bool) {
        if let Some(progress) = self.freeze {
            // 调试钩子：把「槽位撑开 + 按钮弹出」冻结在指定进度。
            self.slot = progress;
            self.opacity = progress;
            self.scale = 0.7 + 0.3 * progress;
            return;
        }
        let now = ctx.input(|i| i.time);
        if searching != self.target {
            self.from = (self.slot, self.opacity, self.scale);
            self.target = searching;
            self.started = now;
            self.animating = true;
        }
        if !self.animating {
            return;
        }
        let elapsed = (now - self.started).max(0.0) as f32;
        let t_slot = (elapsed / 0.28).clamp(0.0, 1.0);
        let t_op = (elapsed / 0.22).clamp(0.0, 1.0);
        let t_pop = (elapsed / 0.32).clamp(0.0, 1.0);
        if self.target {
            self.slot = self.from.0 + (1.0 - self.from.0) * ease_standard(t_slot);
            self.opacity = self.from.1 + (1.0 - self.from.1) * ease_standard(t_op);
            self.scale = self.from.2 + (1.0 - self.from.2) * ease_standard(t_pop);
        } else {
            // 收起：槽位从当前进度退回 0；按钮不缩放（只在展开时跑 pop）。
            self.slot = self.from.0 * (1.0 - ease_standard(t_slot));
            self.opacity = self.from.1 * (1.0 - ease_standard(t_op));
            self.scale = 1.0;
        }
        if elapsed >= 0.32 {
            self.animating = false;
            if self.target {
                self.slot = 1.0;
                self.opacity = 1.0;
                self.scale = 1.0;
            } else {
                self.slot = 0.0;
                self.opacity = 0.0;
                self.scale = 0.7;
            }
        } else {
            ctx.request_repaint();
        }
    }

    /// 槽位当前宽度（过渡的就是它）。
    fn slot_width(&self) -> f32 {
        BACK * self.slot
    }

    /// 收起时 `margin-right: -0.5rem`，抵消父级 gap。
    fn slot_margin(&self) -> f32 {
        -GAP * (1.0 - self.slot)
    }
}

/// 搜索栏交互结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// 点击（或聚焦）输入框：进入搜索态。
    Enter,
    /// 点返回按钮 / 按 Esc：退出搜索态。
    Exit,
    /// 点右端 `+`：新建会话菜单。
    NewChat,
}

/// 顶部搜索框（顶部搜索栏）。
///
/// `focus` 在进入搜索态的那一帧置 true，本函数消费后清零（对应
/// `nextTick(() => searchInputEl.focus())`）。
pub fn bar(
    ui: &mut Ui,
    query: &mut String,
    searching: bool,
    anim: &mut Anim,
    style: FolderStyle,
    focus: &mut bool,
) -> Action {
    anim.update(ui.ctx(), searching);
    let mut action = Action::None;
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::hover());
    let bar = Rect::from_min_size(row.min, Vec2::new(width, BAR_H));

    // ── 返回按钮槽位────────────────────────────
    let slot_w = anim.slot_width();
    let slot_rect = Rect::from_min_size(bar.min, Vec2::new(slot_w, BAR_H));
    let back_rect = Rect::from_center_size(
        Pos2::new(bar.left() + BACK * 0.5, bar.center().y),
        Vec2::splat(BACK),
    );
    if anim.opacity > 0.002 {
        let back = ui.interact(
            back_rect,
            ui.scope_id().with("search_back"),
            if anim.slot > 0.6 {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let live = anim.slot > 0.6;
        let hovered = live && back.hovered();
        // 槽位没收满时按钮会被切掉右侧（槽位 overflow:hidden），收满后放开。
        let clip = if anim.slot < 0.999 {
            slot_rect.intersect(ui.clip_rect())
        } else {
            ui.clip_rect()
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar));
        child.set_clip_rect(clip);
        let alpha = anim.opacity.clamp(0.0, 1.0);
        let scale = anim.scale.clamp(0.7, 1.0);
        let size = BACK * scale;
        let circle = Rect::from_center_size(back_rect.center(), Vec2::splat(size));
        let radius = size * 0.5;
        let fill = if hovered {
            theme::glass_surface_active()
        } else {
            theme::glass_surface()
        };
        // 玻璃面 + 投影都按 alpha 走，否则淡入时是一块硬边。
        if alpha >= 0.999 {
            crate::ui::components::widgets::top_bar_shadow(&child, circle, radius);
        }
        let fill = theme::blend(theme::glass_surface(), fill, alpha);
        child
            .painter()
            .circle_filled(back_rect.center(), radius, fill);
        if hovered {
            child.painter().circle_filled(
                back_rect.center(),
                radius,
                theme::hover_bg().gamma_multiply(alpha),
            );
        }
        let icon = Rect::from_center_size(back_rect.center(), Vec2::splat(18.0 * scale));
        icons::paint(
            &child,
            Icon::ArrowLeft,
            icon,
            theme::text_muted().gamma_multiply(alpha),
        );
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if back.clicked() {
            action = Action::Exit;
        }
    }

    // ── 输入胶囊（flex-1，跳过槽位与 gap）───────────────────────────────
    let input_left = bar.left() + slot_w + anim.slot_margin() + GAP;
    let input_rect = Rect::from_min_max(
        Pos2::new(input_left, bar.top()),
        Pos2::new(bar.right(), bar.bottom()),
    );
    let radius = BAR_H * 0.5;
    crate::ui::components::widgets::top_bar_shadow(ui, input_rect, radius);
    ui.painter()
        .rect_filled(input_rect, radius, theme::glass_surface());
    ui.painter().rect_stroke(
        input_rect,
        radius,
        egui::Stroke::new(1.0, theme::list_selected_border()),
        egui::StrokeKind::Inside,
    );

    // 搜索图标：`left-2.5`(10) + `w-3.5`(14)。
    let icon_rect = Rect::from_center_size(
        Pos2::new(input_rect.left() + 10.0 + 7.0, input_rect.center().y),
        Vec2::splat(14.0),
    );
    icons::paint(ui, Icon::Search, icon_rect, theme::text_faint());

    // 输入区：soft `pl-8 pr-8`(32/32)，其它 `pl-7 pr-8`(28/32)；文字 text-xs(12)。
    let (pad_left, pad_right) = if style == FolderStyle::Soft {
        (32.0, 32.0)
    } else {
        (28.0, 32.0)
    };
    let edit_rect = Rect::from_min_max(
        Pos2::new(input_rect.left() + pad_left, input_rect.top() + 2.0),
        Pos2::new(input_rect.right() - pad_right, input_rect.bottom() - 2.0),
    );

    if searching {
        // `@keydown.esc="exitSearchMode"`：搜索态按 Esc 直接退出。
        // 必须在 TextEdit 之前取走事件：egui 的 TextEdit 会把 Esc 当成「放弃焦点」吃掉。
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            action = Action::Exit;
        }
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(edit_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let edit = child.add(
            egui::TextEdit::singleline(query)
                .id_salt("chat_search_input")
                .frame(egui::Frame::NONE)
                .hint_text(
                    egui::RichText::new(crate::i18n::tr_owned("Search")).color(theme::text_faint()),
                )
                .font(egui::FontId::proportional(12.0))
                .desired_width(edit_rect.width()),
        );
        if *focus {
            edit.request_focus();
            *focus = false;
        }
        // 有焦点时 Cmd+K 重新聚焦输入框（保持原行为）。
        if edit.has_focus() && child.input(|i| i.modifiers.command && i.key_pressed(egui::Key::K)) {
            edit.request_focus();
        }
    } else {
        // readonly 态：整条胶囊可点，点了才进入搜索态。
        let capsule = ui.interact(
            input_rect,
            ui.scope_id().with("search_capsule"),
            Sense::click(),
        );
        if capsule.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if capsule.clicked() {
            action = Action::Enter;
        }
        let text_pos = Pos2::new(edit_rect.left(), input_rect.center().y - 8.0);
        crate::ui::components::widgets::text(ui, text_pos, "Search", 12.0, theme::text_faint());
        if !query.is_empty() {
            // 退出搜索态时 会清空 query；这里只兜底旧值（例如账户投影恢复的草稿）。
            query.clear();
        }
    }

    // ── 右端新建按钮─────────────────
    if !searching {
        let size = 24.0;
        let rect = Rect::from_center_size(
            Pos2::new(input_rect.right() - 4.0 - size * 0.5, input_rect.center().y),
            Vec2::splat(size),
        );
        let resp = ui.interact(rect, ui.scope_id().with("chat_search_new"), Sense::click());
        if resp.hovered() {
            ui.painter()
                .circle_filled(rect.center(), size * 0.5, theme::hover_bg());
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        icons::paint(ui, Icon::Plus, rect.shrink(4.0), theme::text_muted());
        if resp.clicked() {
            action = Action::NewChat;
        }
    }

    action
}

/// 独立筛选搜索框：视觉复用对话列表搜索栏，但始终可直接输入、不带新建会话按钮。
/// 有内容时右端显示清除按钮，返回本帧文本是否变化。
pub fn filter_field(
    ui: &mut Ui,
    query: &mut String,
    style: FolderStyle,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
) -> bool {
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::hover());
    let bar = Rect::from_min_size(row.min, Vec2::new(width, BAR_H));
    let radius = BAR_H * 0.5;
    crate::ui::components::widgets::top_bar_shadow(ui, bar, radius);
    ui.painter()
        .rect_filled(bar, radius, theme::glass_surface());
    ui.painter().rect_stroke(
        bar,
        radius,
        egui::Stroke::new(1.0, theme::list_selected_border()),
        egui::StrokeKind::Inside,
    );

    icons::paint(
        ui,
        Icon::Search,
        Rect::from_center_size(
            Pos2::new(bar.left() + 17.0, bar.center().y),
            Vec2::splat(14.0),
        ),
        theme::text_faint(),
    );
    let clear_size = 24.0;
    let clear_rect = Rect::from_center_size(
        Pos2::new(
            bar.right() - 4.0 - clear_size * 0.5,
            bar.center().y,
        ),
        Vec2::splat(clear_size),
    );
    let has_query = !query.is_empty();
    let clear_resp = has_query.then(|| {
        ui.interact(
            clear_rect,
            ui.scope_id().with("filter_search_clear"),
            Sense::click(),
        )
    });
    if clear_resp.as_ref().is_some_and(|response| response.hovered()) {
        ui.painter()
            .circle_filled(clear_rect.center(), clear_size * 0.5, theme::hover_bg());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if has_query {
        icons::paint(
            ui,
            Icon::Close,
            clear_rect.shrink(4.0),
            theme::text_muted(),
        );
    }

    let (pad_left, pad_right) = if style == FolderStyle::Soft {
        (32.0, 32.0)
    } else {
        (28.0, 32.0)
    };
    let edit_rect = Rect::from_min_max(
        Pos2::new(bar.left() + pad_left, bar.top() + 2.0),
        Pos2::new(bar.right() - pad_right, bar.bottom() - 2.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let edit_response = child.add(
        egui::TextEdit::singleline(query)
            .id_salt(id_salt)
            .frame(egui::Frame::NONE)
            .hint_text(
                egui::RichText::new(crate::i18n::tr_owned("Search"))
                    .color(theme::text_faint()),
            )
            .font(egui::FontId::proportional(12.0))
            .desired_width(edit_rect.width()),
    );
    let mut changed = edit_response.changed();
    if clear_resp.is_some_and(|response| response.clicked()) {
        query.clear();
        edit_response.request_focus();
        changed = true;
    }
    if has_query
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        query.clear();
        changed = true;
    }
    changed
}
