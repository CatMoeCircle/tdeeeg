//! AI 输入框状态机：草稿/引用/附件、菜单状态、模型与思考档位、键盘命中、动画推进。

use super::config::AiInputConfig;
use super::menu::{parse_token, row_height, row_top};
use super::types::{
    AiInputAction, AiInputMenu, AiInputRow, AiInputRowIcon, PromptGroup, PromptModel, PromptSend,
    Token, TokenKind,
};
use super::{ease_in_out_quint, COMPOSER_OUTER_V, DEFAULT_COMPOSER_HEIGHT};
use eframe::egui::Id;
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

impl super::AiInputState {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            id: Id::unique("ai_input"),
            created_at: now,
            last_tick: now,
            chat_id: 0,
            groups: Vec::new(),
            group_sig: String::new(),
            text: String::new(),
            attachments: Vec::new(),
            quote: None,
            quote_sync: None,
            placeholder: crate::i18n::tr_owned("own.common.ask_anything"),
            explicit_menu: None,
            dismissed_token: false,
            menu_opened: None,
            active_key: String::new(),
            provider_idx: 0,
            model_idx: 0,
            effort_index: 0,
            default_effort: String::new(),
            effort_key: String::new(),
            effort_display: 0.0,
            busy: false,
            pressed: false,
            press: 1.0,
            morph: 0.0,
            morph_from: 0.0,
            morph_target: 0.0,
            morph_start: now,
            morph_dir: -1.0,
            glow_y: 0.0,
            glow_h: 0.0,
            glow_alpha: 0.0,
            target_y: 0.0,
            target_h: 0.0,
            max_alpha: 0.0,
            typing_energy: 0.0,
            sparks: Vec::new(),
            spark_due: 0.0,
            spark_rng: 0x9e37_79b9,
            spark_was_active: false,
            focus_requested: false,
            last_height: 0.0,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.on_text_changed();
    }

    pub fn add_attachment(&mut self, path: impl Into<String>) {
        let path = path.into();
        if !path.is_empty() && !self.attachments.contains(&path) {
            self.attachments.push(path);
        }
    }

    pub fn remove_attachment(&mut self, index: usize) {
        if index < self.attachments.len() {
            self.attachments.remove(index);
        }
    }

    pub fn quote(&self) -> Option<&str> {
        self.quote.as_deref()
    }

    pub fn can_send(&self) -> bool {
        !self.text.trim().is_empty() || !self.attachments.is_empty() || self.quote.is_some()
    }

    pub fn armed(&self) -> bool {
        self.busy || self.can_send()
    }

    /// 请求下一帧获得输入焦点（切回 AI 模式 / 发送失败恢复草稿后调用）。
    pub fn focus(&mut self) {
        self.focus_requested = true;
    }

    /// 业务层在绘制前预留滚动区用的高度估算：优先用上一帧实际值，首帧给安全默认值。
    pub fn height_hint(&self) -> f32 {
        if self.last_height > 0.0 {
            // 输入卡最高只有 MAX_TEXT_H + 工具栏 + 附件行；这里给一个上限，
            // 避免布局约束异常时把上一帧的临时高度带进下一帧，形成无限撑高。
            self.last_height.clamp(60.0, 300.0) + COMPOSER_OUTER_V
        } else {
            DEFAULT_COMPOSER_HEIGHT
        }
    }

    /// 把一次「没有后端可发」的发送内容原样放回输入框，避免用户的草稿被发送动作清掉。
    pub fn restore_payload(&mut self, payload: PromptSend) {
        if self.text.trim().is_empty() {
            self.text = payload.text;
        }
        for path in payload.attachments {
            self.add_attachment(path);
        }
        self.on_text_changed();
        self.focus_requested = true;
    }

    pub fn current(&self) -> Option<(&PromptGroup, &PromptModel)> {
        let group = self.groups.get(self.provider_idx)?;
        let model = group.models.get(self.model_idx)?;
        Some((group, model))
    }

    pub fn current_row_key(&self) -> String {
        if self.current().is_some() {
            format!("m:{}/{}", self.provider_idx, self.model_idx)
        } else {
            String::new()
        }
    }

    pub fn can_see_images(&self) -> bool {
        self.current()
            .map(|(_, model)| model.image)
            .unwrap_or(false)
    }

    pub fn can_think(&self) -> bool {
        !self.effort_labels().is_empty()
    }

    pub fn effort_label(&self) -> String {
        let labels = self.effort_labels();
        let index = self.effort_index.min(labels.len().saturating_sub(1));
        labels.get(index).cloned().unwrap_or_default()
    }

    pub fn effort_value(&self) -> String {
        self.effort_values()
            .get(self.effort_index)
            .cloned()
            .unwrap_or_default()
    }

    pub fn open_menu(&self) -> Option<AiInputMenu> {
        if let Some(menu) = self.explicit_menu {
            return Some(menu);
        }
        if !self.dismissed_token {
            if let Some(token) = parse_token(&self.text) {
                return Some(match token.kind {
                    TokenKind::At => AiInputMenu::Sources,
                    TokenKind::Slash => AiInputMenu::Command,
                });
            }
        }
        None
    }

    pub fn rows(&self) -> Vec<AiInputRow> {
        let Some(open) = self.open_menu() else {
            return Vec::new();
        };
        let query = self.query().to_lowercase();
        match open {
            AiInputMenu::Sources => {
                let name = crate::i18n::tr_owned("AttachPhoto");
                let desc =
                    crate::i18n::tr_owned("own.common.pick_from_this_device_and_send_to_the_ai");
                if !query.is_empty()
                    && !name.to_lowercase().contains(&query)
                    && !"files".contains(&query)
                {
                    return Vec::new();
                }
                vec![AiInputRow {
                    key: "s:files".to_owned(),
                    name,
                    desc,
                    header: false,
                    nested: false,
                    disabled: !self.can_see_images(),
                    attach: true,
                    icon: Some(AiInputRowIcon::Paperclip),
                    tag: None,
                }]
            }
            AiInputMenu::Command => {
                if !"summarize".starts_with(&query) {
                    return Vec::new();
                }
                vec![AiInputRow {
                    key: "c:summarize".to_owned(),
                    name: "/summarize".to_owned(),
                    desc: crate::i18n::tr_owned("own.common.digest_the_thread_so_far"),
                    header: false,
                    nested: false,
                    disabled: false,
                    attach: false,
                    icon: None,
                    tag: None,
                }]
            }
            AiInputMenu::Models => {
                let mut rows = Vec::new();
                for (group_index, group) in self.groups.iter().enumerate() {
                    rows.push(AiInputRow {
                        key: format!("g:{group_index}"),
                        name: group.name.clone(),
                        desc: String::new(),
                        header: true,
                        nested: false,
                        disabled: false,
                        attach: false,
                        icon: group.icon.map(AiInputRowIcon::Ai),
                        tag: Some(crate::i18n::tr_owned("own.overlays.models").replacen(
                            "{}",
                            &group.models.len().to_string(),
                            1,
                        )),
                    });
                    for (model_index, model) in group.models.iter().enumerate() {
                        rows.push(AiInputRow {
                            key: format!("m:{group_index}/{model_index}"),
                            name: model.name.clone(),
                            desc: String::new(),
                            header: false,
                            nested: true,
                            disabled: false,
                            attach: false,
                            icon: None,
                            tag: None,
                        });
                    }
                }
                rows
            }
            AiInputMenu::Effort => Vec::new(),
        }
    }

    /// 纯状态发送入口，便于业务层和测试复用：只要有内容就取出，运行中也可作为「插话」发送。
    /// 是否按停止处理由 UI 按 `busy && !can_send()` 决定。
    pub fn take_send_payload(&mut self) -> Option<PromptSend> {
        if !self.can_send() {
            return None;
        }
        let (provider, model) = self
            .current()
            .map(|(group, model)| (group.name.clone(), model.id.clone()))
            .unwrap_or_default();
        let head = self
            .text
            .trim()
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let payload = PromptSend {
            text: self.text.trim().to_owned(),
            attachments: self.attachments.clone(),
            provider,
            model,
            model_key: self.current_row_key(),
            effort_level: self.effort_label(),
            effort_value: self.effort_value(),
            command: (head == "/summarize").then(|| "summarize".to_owned()),
        };
        self.text.clear();
        self.attachments.clear();
        self.quote = None;
        self.close_menus();
        self.active_key.clear();
        self.focus_requested = true;
        Some(payload)
    }

    pub(super) fn sync(&mut self, config: &AiInputConfig) {
        let signature = groups_signature(&config.groups);
        let chat_changed = self.chat_id != config.chat_id;
        if chat_changed {
            self.chat_id = config.chat_id;
            self.text.clear();
            self.attachments.clear();
            self.quote = config.quote.clone();
            self.quote_sync = config.quote.clone();
            self.close_menus();
            self.dismissed_token = false;
            self.active_key.clear();
        } else if self.quote_sync.as_deref() != config.quote.as_deref() {
            self.quote_sync = config.quote.clone();
            self.quote = config.quote.clone();
        }

        if self.group_sig != signature {
            self.group_sig = signature;
            self.groups = config.groups.clone();
            self.provider_idx = config
                .selected_provider
                .min(self.groups.len().saturating_sub(1));
            self.model_idx = 0;
            self.effort_key.clear();
        } else {
            self.groups = config.groups.clone();
        }
        if self.provider_idx >= self.groups.len() {
            self.provider_idx = 0;
            self.model_idx = 0;
        }
        if let Some(group) = self.groups.get(self.provider_idx) {
            if self.model_idx >= group.models.len() {
                self.model_idx = 0;
            }
        }
        self.busy = config.busy;
        self.placeholder = config.placeholder.clone();
        self.default_effort = config.default_effort.clone().unwrap_or_default();
        self.reset_effort_default();
        // 只读预览（容器）：菜单永远不弹。放在 sync 里而不是 show 里
        // 这样纯状态单测也能钉住它。
        if config.preview {
            self.close_menus();
            self.dismissed_token = true;
        }
        if self.open_menu().is_some() && self.active_key.is_empty() {
            self.active_key = self.default_active_key();
        }
    }

    pub(super) fn on_text_changed(&mut self) {
        self.explicit_menu = None;
        self.menu_opened = None;
        self.dismissed_token = false;
        self.active_key = self.default_active_key();
        self.typing_energy = (self.typing_energy + 0.22).min(1.6);
    }

    pub(super) fn token(&self) -> Option<Token> {
        parse_token(&self.text)
    }

    pub(super) fn query(&self) -> String {
        if self.explicit_menu == Some(AiInputMenu::Sources) {
            String::new()
        } else {
            self.token().map(|token| token.query).unwrap_or_default()
        }
    }

    pub(super) fn effort_labels(&self) -> Vec<String> {
        let Some((_, model)) = self.current() else {
            return Vec::new();
        };
        if !model.thinks {
            return Vec::new();
        }
        let mut out = vec![
            crate::i18n::tr_owned("Close"),
            crate::i18n::tr_owned("Default"),
        ];
        if model.levels.is_empty() {
            out.extend(["low".to_owned(), "medium".to_owned(), "high".to_owned()]);
        } else {
            out.extend(model.levels.iter().cloned());
        }
        out
    }

    fn effort_values(&self) -> Vec<String> {
        let Some((_, model)) = self.current() else {
            return Vec::new();
        };
        if !model.thinks {
            return Vec::new();
        }
        let mut out = vec!["none".to_owned(), String::new()];
        if model.levels.is_empty() {
            out.extend(["low".to_owned(), "medium".to_owned(), "high".to_owned()]);
        } else {
            out.extend(model.values.iter().cloned());
        }
        out
    }

    pub(super) fn effort_maxed(&self) -> bool {
        let len = self.effort_labels().len();
        len > 1 && self.effort_index.min(len - 1) == len - 1
    }

    fn reset_effort_default(&mut self) {
        let Some((_, model)) = self.current() else {
            self.effort_index = 0;
            self.effort_display = 0.0;
            return;
        };
        let key = format!("{}/{}", self.provider_idx, model.id);
        if self.effort_key == key {
            return;
        }
        self.effort_key = key;
        let labels = self.effort_labels();
        if labels.is_empty() {
            self.effort_index = 0;
            self.effort_display = 0.0;
            return;
        }
        // 先看父组件指定的默认档，再看 medium，最后取正中间。
        let preferred = self.default_effort.trim();
        self.effort_index = labels
            .iter()
            .position(|label| !preferred.is_empty() && label.eq_ignore_ascii_case(preferred))
            .or_else(|| {
                labels
                    .iter()
                    .position(|label| label.eq_ignore_ascii_case("medium"))
            })
            .unwrap_or(labels.len() / 2);
        self.effort_display = self.effort_index as f32;
    }

    pub(super) fn set_effort(&mut self, index: usize) {
        let len = self.effort_labels().len();
        if len == 0 {
            return;
        }
        self.effort_index = index.min(len - 1);
    }

    pub(super) fn select_model(&mut self, provider: usize, model: usize) {
        if self
            .groups
            .get(provider)
            .and_then(|group| group.models.get(model))
            .is_none()
        {
            return;
        }
        self.provider_idx = provider;
        self.model_idx = model;
        self.effort_key.clear();
        self.reset_effort_default();
        self.close_menus();
        self.dismissed_token = self.token().is_some();
        self.active_key.clear();
        self.focus_requested = true;
    }

    pub(super) fn send_or_stop(&mut self) -> Vec<AiInputAction> {
        // 运行中但草稿为空 = 停止；有草稿 = 发送插话（当前 step 结束后插入）。
        if self.busy && !self.can_send() {
            return vec![AiInputAction::Stop];
        }
        match self.take_send_payload() {
            Some(payload) => vec![AiInputAction::Send(payload)],
            None if self.busy => vec![AiInputAction::Stop],
            None => Vec::new(),
        }
    }

    pub(super) fn update_glow_target(&mut self) {
        let Some(open) = self.open_menu() else {
            self.target_h = 0.0;
            return;
        };
        if open == AiInputMenu::Effort {
            self.target_h = 0.0;
            return;
        }
        let rows = self.rows();
        if let Some(index) = rows.iter().position(|row| row.key == self.active_key) {
            self.target_y = row_top(&rows, index);
            self.target_h = row_height(&rows[index]);
        } else {
            self.target_h = 0.0;
        }
    }

    pub(super) fn tick_animation(&mut self, now: Instant) {
        let dt = (now - self.last_tick).as_secs_f32().clamp(0.0, 0.05);
        self.last_tick = now;

        let glow_target_alpha = if self.open_menu().is_some() && self.target_h > 0.0 {
            1.0
        } else {
            0.0
        };
        if self.menu_opened.is_some() && self.glow_alpha < 0.01 {
            self.glow_y = self.target_y;
            self.glow_h = self.target_h;
        }
        let k = 1.0 - (-dt / 0.045).exp();
        self.glow_y += (self.target_y - self.glow_y) * k;
        self.glow_h += (self.target_h - self.glow_h) * k;
        self.glow_alpha += (glow_target_alpha - self.glow_alpha) * (1.0 - (-dt / 0.05).exp());

        let max_target = if self.effort_maxed() { 1.0 } else { 0.0 };
        self.max_alpha += (max_target - self.max_alpha) * (1.0 - (-dt / 0.11).exp());

        // 运行中且草稿为空才是停止键；一旦输入了插话内容，按钮变回发送箭头。
        let stop_mode = self.busy && !self.can_send();
        let morph_target = if stop_mode { 1.0 } else { 0.0 };
        if (morph_target - self.morph_target).abs() > f32::EPSILON {
            self.morph_from = self.morph;
            self.morph_target = morph_target;
            self.morph_start = now;
            self.morph_dir = if stop_mode { 1.0 } else { -1.0 };
        }
        let progress = (now - self.morph_start).as_secs_f32() / 0.24;
        self.morph = if progress < 1.0 {
            let eased = ease_in_out_quint(progress.clamp(0.0, 1.0));
            self.morph_from + (self.morph_target - self.morph_from) * eased
        } else {
            self.morph_target
        };

        let effort_target = self.effort_index as f32;
        if (self.effort_display - effort_target).abs() > 0.002 {
            self.effort_display +=
                (effort_target - self.effort_display) * (1.0 - (-dt / 0.05).exp());
        } else {
            self.effort_display = effort_target;
        }

        let press_target = if self.pressed { 0.96 } else { 1.0 };
        self.press += (press_target - self.press) * (1.0 - (-dt / 0.05).exp());
        self.typing_energy *= (-dt / 0.8).exp();

        // 粒子按帧推进位置：速度只乘在位移上，不乘在绝对时间上，
        // 这样打字能量变化时粒子不会整体跳位。
        let spark_active = self.effort_maxed() || self.typing_energy > 0.02;
        if spark_active && !self.spark_was_active {
            self.sparks.clear();
            self.spark_due = 0.0;
            let count = if self.effort_maxed() { 44 } else { 16 };
            for _ in 0..count {
                let mut spark = new_spark(&mut self.spark_rng);
                spark.age = spark_rand(&mut self.spark_rng) * spark.span;
                self.sparks.push(spark);
            }
        } else if spark_active {
            let speed = 1.0 + self.typing_energy * 4.0;
            let step = dt * speed;
            for spark in &mut self.sparks {
                spark.age += step;
            }
            self.sparks.retain(|spark| spark.age < spark.span);
            self.spark_due += dt;
            while self.spark_due > 0.09 {
                self.spark_due -= 0.09;
                if self.sparks.len() < 60 {
                    let spark = new_spark(&mut self.spark_rng);
                    self.sparks.push(spark);
                }
            }
        } else if !self.sparks.is_empty() {
            self.sparks.clear();
            self.spark_due = 0.0;
        }
        self.spark_was_active = spark_active;
    }

    pub(super) fn needs_repaint(&self, now: Instant) -> bool {
        let morph_active = (self.morph - self.morph_target).abs() > 0.002;
        let effort_active = (self.effort_display - self.effort_index as f32).abs() > 0.002;
        let press_active = (self.press - if self.pressed { 0.96 } else { 1.0 }).abs() > 0.002;
        let glow_active = (self.glow_y - self.target_y).abs() > 0.25
            || (self.glow_h - self.target_h).abs() > 0.25
            || (self.glow_alpha - if self.target_h > 0.0 { 1.0 } else { 0.0 }).abs() > 0.01;
        let max_active =
            (self.max_alpha - if self.effort_maxed() { 1.0 } else { 0.0 }).abs() > 0.004;
        let pop_active = self
            .menu_opened
            .is_some_and(|start| now - start < Duration::from_millis(180));
        morph_active
            || effort_active
            || press_active
            || glow_active
            || max_active
            || pop_active
            || self.effort_maxed()
            || self.typing_energy > 0.02
    }
}

/// 输入卡上的一粒漂浮光点；位置归一化到卡片宽高，跨帧按 age 推进。
#[derive(Debug, Clone)]
pub(super) struct AiSpark {
    pub(super) x: f32,
    pub(super) age: f32,
    pub(super) span: f32,
    pub(super) sway: f32,
    pub(super) phase: f32,
    pub(super) r: f32,
}

fn spark_rand(state: &mut u32) -> f32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    (x as f64 / u32::MAX as f64) as f32
}

fn new_spark(state: &mut u32) -> AiSpark {
    AiSpark {
        x: spark_rand(state),
        age: 0.0,
        span: 2.4 + spark_rand(state) * 2.4,
        sway: (spark_rand(state) - 0.5) * 10.0,
        phase: spark_rand(state) * TAU,
        r: 0.9 + spark_rand(state) * 1.1,
    }
}

/// AI 输入框的持久瞬时状态。可跨帧保留草稿、光标、菜单和动画。
///
/// `Clone` 只给「把状态存在 egui 临时存储里」的用法（设置页预览：
/// `data.remove_temp` 取出 → 画一帧 → `insert_temp` 放回）。
#[derive(Debug, Clone)]
pub struct AiInputState {
    pub(super) id: Id,
    pub(super) created_at: Instant,
    pub(super) last_tick: Instant,

    pub(super) chat_id: i64,
    pub(super) groups: Vec<PromptGroup>,
    pub(super) group_sig: String,
    pub(super) text: String,
    pub(super) attachments: Vec<String>,
    pub(super) quote: Option<String>,
    pub(super) quote_sync: Option<String>,
    pub(super) placeholder: String,

    pub(super) explicit_menu: Option<AiInputMenu>,
    pub(super) dismissed_token: bool,
    pub(super) menu_opened: Option<Instant>,
    pub(super) active_key: String,
    pub(super) provider_idx: usize,
    pub(super) model_idx: usize,
    pub(super) effort_index: usize,
    /// 初始档位名（config.default_effort，空 = medium）。
    pub(super) default_effort: String,
    pub(super) effort_key: String,
    pub(super) effort_display: f32,

    pub(super) busy: bool,
    pub(super) pressed: bool,
    pub(super) press: f32,
    pub(super) morph: f32,
    pub(super) morph_from: f32,
    pub(super) morph_target: f32,
    pub(super) morph_start: Instant,
    pub(super) morph_dir: f32,

    pub(super) glow_y: f32,
    pub(super) glow_h: f32,
    pub(super) glow_alpha: f32,
    pub(super) target_y: f32,
    pub(super) target_h: f32,
    pub(super) max_alpha: f32,
    pub(super) typing_energy: f32,
    pub(super) sparks: Vec<AiSpark>,
    pub(super) spark_due: f32,
    pub(super) spark_rng: u32,
    pub(super) spark_was_active: bool,
    pub(super) focus_requested: bool,
    /// 上一帧输入卡的实际高度（pt）；0 = 还没绘制过（业务层布局提示用）。
    pub(super) last_height: f32,
}

impl Default for AiInputState {
    fn default() -> Self {
        Self::new()
    }
}

fn groups_signature(groups: &[PromptGroup]) -> String {
    groups
        .iter()
        .map(|group| {
            let models = group
                .models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>()
                .join(",");
            format!("{}|{models}", group.name)
        })
        .collect::<Vec<_>>()
        .join(";")
}
