//! P0 投票创建表单。只修改草稿并输出 P0Action::CreatePoll。
//!
//! - 问题 / 描述 / 每个选项 / 答案解析的输入框右侧都有 emoji 按钮，点开复用
//!   `crate::ui::overlays::emoji_picker`。本弹窗的四个字段都是纯文本，所以宿主用
//!   `Host::Folder`（`allows_custom() == false`，面板里不出现自定义 emoji 分组）；
//!   万一收到自定义 emoji 的选中动作也明确忽略，见 `apply_emoji` 的调用点注释。
//! - 问题 255 / 描述 1024 / 选项 100 / 解析 200 的字数计数右对齐、11pt、text-faint。
//! - 「仅订阅者」「允许的国家」是频道专属：只有弹窗绑定的
//!   会话是频道时才渲染；非频道会把这两项清零，保证发出去的动作不带它们。
//! - 选项排序用上移 / 下移按钮（vue-draggable 拖拽手柄）。egui 侧给的是等价的
//!   可操作控件：第一行不画上移、最后一行不画下移，不存在「拖了没反应」的假交互。
//!
//! 浮层叠放：`settings_kit::modal_dialog` 与 emoji 面板 / 国家多选都建 `Order::Foreground`
//! 的 Area，egui 在同一 Order 内按创建顺序叠放（memory 层的 order 只按 (order, wants_to_be_on_top)
//! 排序，同 Order 内保持插入顺序）。因此两个子浮层都必须在 `modal_dialog` **返回之后**再画：
//! 既不会被弹窗卡片裁剪，也不会被遮罩盖住。
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use eframe::egui::{self, FontId, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::data::icons::Icon;
use crate::data::poll_media::{menu_actions, PollMedia, PollMediaMenuAction, PollMediaTarget};
use crate::store::models::{ChatItem, ChatKind};
use crate::theme;
use crate::ui::components::settings_kit::{self, ModalChoice, ModalOutcome};
use crate::ui::components::{icons, widgets};
use crate::ui::overlays::emoji_picker::{self, Host, PickerOptions, PickerState};
use crate::ui::overlays::p0::{P0Action, P0Data, PollMediaPick, PollPreviewKind};
use crate::ui::pages::message::poll_media_thumb;

pub const MAX_OPTIONS: usize = 10;
pub const QUESTION_LIMIT: usize = 255;
pub const DESCRIPTION_LIMIT: usize = 1024;
pub const OPTION_LIMIT: usize = 100;
pub const SOLUTION_LIMIT: usize = 200;
/// DEFAULT_MAX_COUNTRIES：允许的国家最多选 50 个。
pub const MAX_COUNTRIES: usize = 50;

/// 投票草稿。
///
/// 不再派生 Eq：媒体里的经纬度是 f64（PollMedia::Location），只满足 PartialEq。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PollDraft {
    pub question: String,
    pub description: String,
    pub options: Vec<String>,
    /// 简介附带的媒体：图片 / 视频 / 音乐 / 位置。
    pub media: Option<PollMedia>,
    /// 每个选项附带的媒体：图片 / 视频 / 贴纸 / 位置 / 链接。
    /// 与 options 同步增删，长度始终相等。
    pub option_media: Vec<Option<PollMedia>>,
    pub anonymous: bool,
    pub multiple: bool,
    pub quiz: bool,
    pub allow_adding: bool,
    pub allow_revoting: bool,
    pub shuffle: bool,
    pub duration: i32,
    pub hide_results: bool,
    pub solution: String,
    pub correct_option: Option<usize>,
    /// 频道专属：只有关注满 24 小时的订阅者才能投票（TDLib members_only）。
    pub members_only: bool,
    /// 频道专属：只允许这些 ISO 3166-1 alpha-2 国家 / 地区的用户投票
    /// （TDLib country_codes，空 = 不限制）。
    pub country_codes: Vec<String>,
}

impl PollDraft {
    pub fn new() -> Self {
        Self {
            options: vec![String::new(), String::new()],
            option_media: vec![None, None],
            multiple: true,
            allow_adding: true,
            allow_revoting: true,
            shuffle: true,
            ..Default::default()
        }
    }

    pub fn validation_error(&self) -> Option<&'static str> {
        if self.question.trim().is_empty() || self.question.chars().count() > QUESTION_LIMIT {
            return Some("own.message.nter_a_poll_question_836b79e8");
        }
        if self.description.chars().count() > DESCRIPTION_LIMIT {
            return Some("own.message.escription_is_too_long_5fe0d1b9");
        }
        if self.options.len() < 2 || self.options.len() > MAX_OPTIONS {
            return Some("own.message.poll_needs_2_to_10_options_1faf3baa");
        }
        if self
            .options
            .iter()
            .any(|option| option.trim().is_empty() || option.chars().count() > OPTION_LIMIT)
        {
            return Some("own.message.ill_in_every_poll_option_be3cbed8");
        }
        let mut seen = HashSet::new();
        if self
            .options
            .iter()
            .any(|option| !seen.insert(option.trim().to_string()))
        {
            return Some("own.message.oll_options_can_t_be_duplicated_767bbe77");
        }
        if self.duration < 0 {
            return Some("own.message.oll_duration_can_t_be_negative_1bb46a78");
        }
        if self.country_codes.len() > MAX_COUNTRIES {
            return Some("own.message.ou_can_select_up_to_50_countries_086f1580");
        }
        if self.quiz {
            if self
                .correct_option
                .is_none_or(|index| index >= self.options.len())
            {
                return Some("own.message.elect_the_correct_answer_64702652");
            }
            if self.solution.trim().is_empty() || self.solution.chars().count() > SOLUTION_LIMIT {
                return Some("own.message.uiz_mode_requires_an_explanation_3052d090");
            }
        }
        None
    }

    pub fn normalized(mut self) -> Self {
        self.question = self.question.trim().to_string();
        self.description = self.description.trim().to_string();
        self.options = self
            .options
            .iter()
            .map(|option| option.trim().to_string())
            .collect();
        self.solution = self.solution.trim().to_string();
        self.country_codes = normalize_country_codes(&self.country_codes);
        // 媒体与选项一一对应：长度对不齐时补齐 / 截断，避免发送时下标越界。
        self.option_media.resize(self.options.len(), None);
        if self.media.is_some()
            && !self
                .media
                .as_ref()
                .is_some_and(PollMedia::allowed_for_description)
        {
            self.media = None;
        }
        for (index, media) in self.option_media.iter_mut().enumerate() {
            let _ = index;
            if media
                .as_ref()
                .is_some_and(|media| !media.allowed_for_option())
            {
                *media = None;
            }
        }
        if self.quiz {
            // 测验模式由 TDLib 的 correct_option_ids 表达，本身是单选且不能追加选项。
            self.multiple = false;
            self.allow_adding = false;
        } else {
            self.solution.clear();
            self.correct_option = None;
        }
        if self.duration == 0 {
            self.hide_results = false;
        }
        self
    }

    pub fn add_option(&mut self) -> bool {
        if self.options.len() < MAX_OPTIONS {
            self.options.push(String::new());
            // option_media 与 options 同步增长，长度始终相等。
            self.option_media.push(None);
            true
        } else {
            false
        }
    }

    pub fn remove_option(&mut self, index: usize) -> bool {
        if self.options.len() <= 2 || index >= self.options.len() {
            return false;
        }
        self.options.remove(index);
        if index < self.option_media.len() {
            self.option_media.remove(index);
        }
        if self.correct_option == Some(index) {
            self.correct_option = None;
        } else if let Some(correct) = self.correct_option {
            if correct > index {
                self.correct_option = Some(correct - 1);
            }
        }
        true
    }

    /// 上移 / 下移一个选项（用 vue-draggable 拖拽手柄，这里给等价的可点击控件）。
    ///
    /// delta 只能是 -1 / +1；越界或 index 非法时返回 false。调用方据此决定是否画按钮：
    /// 第一行不画上移、最后一行不画下移，避免出现点了没反应的假按钮（V2）。
    pub fn move_option(&mut self, index: usize, delta: isize) -> bool {
        let len = self.options.len();
        if index >= len || delta == 0 {
            return false;
        }
        let target = index as isize + delta;
        if target < 0 || target as usize >= len {
            return false;
        }
        let target = target as usize;
        self.options.swap(index, target);
        // 媒体跟着选项一起换位，否则上移一行时图片会留在原地。
        if index < self.option_media.len() && target < self.option_media.len() {
            self.option_media.swap(index, target);
        }
        // 正确答案跟着选项走，否则排序后「勾中的那一行」会静默换人。
        if let Some(correct) = self.correct_option {
            self.correct_option = Some(match correct {
                c if c == index => target,
                c if c == target => index,
                c => c,
            });
        }
        true
    }

    /// 某个目标当前的媒体（None = 没挂）。
    pub fn media_for(&self, target: PollMediaTarget) -> Option<&PollMedia> {
        match target {
            PollMediaTarget::Description => self.media.as_ref(),
            PollMediaTarget::Option(index) => self.option_media.get(index).and_then(Option::as_ref),
        }
    }

    /// 设置 / 清除某个目标的媒体。非法组合（如描述挂链接）直接忽略并返回 false。
    pub fn set_media(&mut self, target: PollMediaTarget, media: Option<PollMedia>) -> bool {
        if let Some(media) = &media {
            let allowed = match target {
                PollMediaTarget::Description => media.allowed_for_description(),
                PollMediaTarget::Option(_) => media.allowed_for_option(),
            };
            if !allowed {
                return false;
            }
        }
        match target {
            PollMediaTarget::Description => self.media = media,
            PollMediaTarget::Option(index) => {
                if index >= self.options.len() {
                    return false;
                }
                self.option_media.resize(self.options.len(), None);
                self.option_media[index] = media;
            }
        }
        true
    }

    pub fn duration_label(&self) -> String {
        let (key, fallback, count) = match self.duration {
            3600 => ("Hours", "{0} 小时", 1),
            10800 => ("Hours", "{0} 小时", 3),
            28800 => ("Hours", "{0} 小时", 8),
            86400 => ("Days", "{0} 天", 1),
            259200 => ("Days", "{0} 天", 3),
            _ => return crate::i18n::tr_owned("own.message.ever_292eea58"),
        };
        crate::i18n::tr_plural(key, fallback, i64::from(count))
    }

    pub fn cycle_duration(&mut self) {
        self.duration = match self.duration {
            0 => 3600,
            3600 => 10800,
            10800 => 28800,
            28800 => 86400,
            86400 => 259200,
            _ => 0,
        };
        if self.duration == 0 {
            self.hide_results = false;
        }
    }

    /// 提交动作（纯函数）：目标会话是弹窗打开时绑定的 chat_id。
    ///
    /// 提交只使用弹窗打开时绑定的 chat_id；草稿非法 / 无会话时不产生动作。
    /// 频道两项随草稿整体带走（CreatePoll 携带整个 PollDraft）。
    pub fn send_action(&self, chat_id: i64) -> Option<P0Action> {
        if chat_id == 0 || self.validation_error().is_some() {
            return None;
        }
        Some(P0Action::CreatePoll {
            chat_id,
            draft: self.clone().normalized(),
        })
    }
}

// ── 纯函数：emoji 插入 / 国家代码 / 频道判定 ──────────────────────────

/// emoji 面板的动作目标字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollEmojiField {
    Question,
    Description,
    Option(usize),
    Solution,
}

impl PollEmojiField {
    fn limit(self) -> usize {
        match self {
            Self::Question => QUESTION_LIMIT,
            Self::Description => DESCRIPTION_LIMIT,
            Self::Option(_) => OPTION_LIMIT,
            Self::Solution => SOLUTION_LIMIT,
        }
    }
}

fn field_mut(draft: &mut PollDraft, field: PollEmojiField) -> Option<&mut String> {
    match field {
        PollEmojiField::Question => Some(&mut draft.question),
        PollEmojiField::Description => Some(&mut draft.description),
        PollEmojiField::Option(index) => draft.options.get_mut(index),
        PollEmojiField::Solution => Some(&mut draft.solution),
    }
}

/// 把 emoji 插到光标处，并按字段字数上限收口；返回 (新文本, 新光标字符下标)。
///
/// - caret 是本帧从 TextEdit 状态读到的字符区间 (start, end)；有选区时替换选中部分；
/// - 读不到光标（这一帧没画到该字段 / 输入框从未获得焦点）时**追加到末尾**，
/// 与 PollRichInput.insertAtCaret 的 focused === false 分支一致，避免插到开头；
/// - 剩余空位不够放整个 emoji 时不插入（emoji 常是「基字符 + 肤色 / ZWJ」多字符，
///   截断会拆出半个 grapheme），光标保持原位。
pub fn insert_emoji_at(
    text: &str,
    caret: Option<(usize, usize)>,
    emoji: &str,
    limit: usize,
) -> (String, usize) {
    let total = text.chars().count();
    let (start, end) = match caret {
        Some((start, end)) => {
            let start = start.min(total);
            (start, end.clamp(start, total))
        }
        None => (total, total),
    };
    let room = limit.saturating_sub(total - (end - start));
    let insert_len = emoji.chars().count();
    if insert_len == 0 || insert_len > room {
        return (text.to_string(), start);
    }
    let prefix: String = text.chars().take(start).collect();
    let suffix: String = text.chars().skip(end).collect();
    (format!("{prefix}{emoji}{suffix}"), start + insert_len)
}

/// 会话是不是频道。
///
/// 「仅订阅者 / 允许的国家」只对频道显示；判定只看数据层的 ChatKind::Channel
/// （由 store 从 TDLib chatTypeSupergroup.is_channel 映射），不做近似推断。
pub fn poll_channel_scope(chats: &[&ChatItem], chat_id: i64) -> bool {
    chat_id != 0
        && chats
            .iter()
            .any(|chat| chat.id == chat_id && chat.kind == ChatKind::Channel)
}

/// ISO 3166-1 alpha-2 规范化：大写、去空白、丢掉非两位字母项、去重、截到上限。
pub fn normalize_country_codes(codes: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for code in codes {
        let code = code.trim().to_ascii_uppercase();
        if code.chars().count() != 2 || !code.chars().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if out.contains(&code) {
            continue;
        }
        out.push(code);
        if out.len() >= MAX_COUNTRIES {
            break;
        }
    }
    out
}

/// 国家搜索：空查询全命中；否则匹配两位代码或中文名（大小写不敏感）。
pub fn country_matches(query: &str, code: &str, name: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    code.to_ascii_lowercase().contains(&query) || name.to_lowercase().contains(&query)
}

/// 内置常用国家表（ISO 3166-1 alpha-2 + 中文名），按代码排序便于查找。
///
/// 不走 TDLib `getCountries` 拿全量国家与本地化名称：P0Data 里没有国家表，按「不联网、
/// 不外扩全局状态」的要求退化成本地常用国家列表，先完成「限制投票国家」的最小闭环。
/// 要接全量数据时把它换成业务层传入的列表即可。
pub const COUNTRY_PRESETS: &[(&str, &str)] = &[
    ("AE", "own.message.nited_arab_emirates_90d79063"),
    ("AF", "own.message.fghanistan_a3ee9166"),
    ("AL", "own.message.lbania_7c3776de"),
    ("AM", "own.message.rmenia_b4d00111"),
    ("AO", "own.message.ngola_aa578589"),
    ("AR", "own.message.rgentina_c3b039f0"),
    ("AT", "own.message.ustria_3d183f71"),
    ("AU", "own.message.ustralia_d07c1765"),
    ("AZ", "own.message.zerbaijan_b8065368"),
    ("BA", "own.message.osnia_and_herzegovina_b3abe584"),
    ("BD", "own.message.angladesh_fde3280b"),
    ("BE", "own.message.elgium_bd0de3fc"),
    ("BG", "own.message.ulgaria_0110c5df"),
    ("BH", "own.message.ahrain_a9101ff3"),
    ("BO", "own.message.olivia_46ffaaff"),
    ("BR", "own.message.razil_d661381e"),
    ("BY", "own.message.elarus_7da38302"),
    ("CA", "own.message.anada_d8a2b457"),
    ("CH", "own.message.witzerland_757106f1"),
    ("CI", "own.message.ote_d_ivoire_8bab2edc"),
    ("CL", "own.message.hile_917c5fbd"),
    ("CM", "own.message.ameroon_78359e9e"),
    ("CN", "own.message.hina_101806f5"),
    ("CO", "own.message.olombia_34d84443"),
    ("CZ", "own.message.zech_republic_3c342080"),
    ("DE", "own.message.ermany_503a462f"),
    ("DK", "own.message.enmark_478d8934"),
    ("DZ", "own.message.lgeria_79befff6"),
    ("EC", "own.message.cuador_f4ced5b0"),
    ("EE", "own.message.stonia_70b85acc"),
    ("EG", "own.message.gypt_4a9524a5"),
    ("ES", "own.message.pain_b332b9e3"),
    ("ET", "own.message.thiopia_edefe3f5"),
    ("FI", "own.message.inland_845e27b6"),
    ("FR", "own.message.rance_d4ac6048"),
    ("GB", "own.message.nited_kingdom_ec90e84c"),
    ("GE", "own.message.eorgia_69991ebb"),
    ("GH", "own.message.hana_c3830ab3"),
    ("GR", "own.message.reece_a7284acc"),
    ("HK", "own.message.ong_kong_8ee05be6"),
    ("HR", "own.message.roatia_36c835eb"),
    ("HU", "own.message.ungary_d08d254c"),
    ("ID", "own.message.ndonesia_f8db3892"),
    ("IE", "own.message.reland_0d651b0a"),
    ("IL", "own.message.srael_8c9d1eac"),
    ("IN", "own.message.ndia_4866e189"),
    ("IQ", "own.message.raq_c28a6772"),
    ("IR", "own.message.ran_a62d3d72"),
    ("IS", "own.message.celand_933f735c"),
    ("IT", "own.message.taly_bb2c6ade"),
    ("JO", "own.message.ordan_b2f993d7"),
    ("JP", "own.message.apan_44da6bbc"),
    ("KE", "own.message.enya_bcfe4a16"),
    ("KG", "own.message.yrgyzstan_f22fec2c"),
    ("KH", "own.message.ambodia_835be395"),
    ("KR", "own.message.outh_korea_56ca73c9"),
    ("KW", "own.message.uwait_bc745a55"),
    ("KZ", "own.message.azakhstan_a92429f5"),
    ("LA", "own.message.aos_1e531759"),
    ("LB", "own.message.ebanon_1f383add"),
    ("LK", "own.message.ri_lanka_873b2a7d"),
    ("LT", "own.message.ithuania_6be06f9b"),
    ("LU", "own.message.uxembourg_2ee6ed97"),
    ("LV", "own.message.atvia_92aae2a3"),
    ("LY", "own.message.ibya_8b665d05"),
    ("MA", "own.message.orocco_1b6c4d34"),
    ("MD", "own.message.oldova_df279454"),
    ("ME", "own.message.ontenegro_c81cb193"),
    ("MK", "own.message.orth_macedonia_e72a937d"),
    ("MM", "own.message.yanmar_e0e6d37a"),
    ("MN", "own.message.ongolia_96f8b4b0"),
    ("MO", "own.message.acau_4abd415c"),
    ("MX", "own.message.exico_c48a80cc"),
    ("MY", "own.message.alaysia_5a8479a1"),
    ("MZ", "own.message.ozambique_43898f90"),
    ("NG", "own.message.igeria_5378ff53"),
    ("NL", "own.message.etherlands_9969b6e7"),
    ("NO", "own.message.orway_c4ec67ec"),
    ("NP", "own.message.epal_5ff58075"),
    ("NZ", "own.message.ew_zealand_1e960cae"),
    ("OM", "own.message.man_8c69b5bb"),
    ("PE", "own.message.eru_e34f5a01"),
    ("PH", "own.message.hilippines_4014d8b5"),
    ("PK", "own.message.akistan_326207e6"),
    ("PL", "own.message.oland_87fd853b"),
    ("PT", "own.message.ortugal_40d0fd09"),
    ("PY", "own.message.araguay_7838c4a1"),
    ("QA", "own.message.atar_4ca6fea8"),
    ("RO", "own.message.omania_23475f50"),
    ("RS", "own.message.erbia_d75766f7"),
    ("RU", "own.message.ussia_5bdcf826"),
    ("SA", "own.message.audi_arabia_88359829"),
    ("SD", "own.message.udan_96c499d7"),
    ("SE", "own.message.weden_8e03384d"),
    ("SG", "own.message.ingapore_feada698"),
    ("SI", "own.message.lovenia_64a8ba69"),
    ("SK", "own.message.lovakia_e68014fc"),
    ("SN", "own.message.enegal_4d3ad39b"),
    ("SY", "own.message.yria_6038c86d"),
    ("TH", "own.message.hailand_ccc78906"),
    ("TJ", "own.message.ajikistan_d3e276ed"),
    ("TM", "own.message.urkmenistan_d6b5ae4f"),
    ("TN", "own.message.unisia_ef81a2f5"),
    ("TR", "own.message.urkey_0fa1d347"),
    ("TW", "own.message.aiwan_20f30ffb"),
    ("TZ", "own.message.anzania_9518972b"),
    ("UA", "own.message.kraine_16e2eda5"),
    ("UG", "own.message.ganda_9712a8cf"),
    ("US", "own.message.nited_states_2d109355"),
    ("UY", "own.message.ruguay_96000f38"),
    ("UZ", "own.message.zbekistan_596b95e4"),
    ("VE", "own.message.enezuela_e7e27c67"),
    ("VN", "own.message.ietnam_13d4f703"),
    ("ZA", "own.message.outh_africa_e890feb7"),
    ("ZW", "own.message.imbabwe_0a259a53"),
];

/// 语言包 key（均已确认出现在
/// assets/lang/unigram-en.json 里），查不到时用自有中文兜底；不猜 key（§7.2）。
fn tr(key: &str, own: &str) -> String {
    crate::i18n::tr(key, own)
}

// ── 绘制基元 ────────────────────────────────────────────────────────

fn truncate_chars(value: &mut String, limit: usize) {
    if value.chars().count() > limit {
        *value = value.chars().take(limit).collect();
    }
}

fn label(ui: &mut Ui, text: &str) {
    let height = 18.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    // 文字按行高中线对齐：直接画在 rect.min 会让 12pt 字顶在行顶、与下方输入框的间距
    // 看起来比 （mb-1）大一截，一行行叠下来就成了「歪」。
    let height = ui
        .painter()
        .layout_no_wrap(
            text.to_string(),
            FontId::proportional(12.0),
            theme::text_muted(),
        )
        .size()
        .y;
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.center().y - height * 0.5),
        text,
        12.0,
        theme::text_muted(),
    );
}

/// 右对齐的字数计数。
///
/// right_x 是计数要对齐的右边界：问题 / 描述 / 解析取输入框右边，选项取该行输入框的
/// 右边，避免数字跑到「移除」按钮下面。
fn counter(ui: &mut Ui, right_x: f32, used: usize, limit: usize) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    let text = format!("{used}/{limit}");
    let width = crate::ui::components::emoji::measure_text(ui, &text, 11.0);
    // 右边界夹到本行右缘之内：right_x 可能来自上一个 frame 的 rect，行宽变化后
    // 会越界，数字就会跑到卡片外面。
    let right = right_x.min(rect.right());
    widgets::text(
        ui,
        Pos2::new((right - width).max(rect.left()), rect.center().y - 6.0),
        &text,
        11.0,
        theme::text_faint(),
    );
}

/// 行内静态文字：先量宽再占位，之后画的按钮才不会压到文字上。
///
/// 直接 widgets::text(ui, ui.cursor().min, ..) 只画不占位，横向布局里后续控件会
/// 从同一处开始排，「投票时长 / 允许的国家」这些行就叠成一团。
fn inline_label(ui: &mut Ui, text: &str, size: f32, color: egui::Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(size), color);
    let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
    widgets::text(ui, rect.min, text, size, color);
}

fn hint(ui: &mut Ui, text: &str, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 17.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.center().y - 6.0),
        text,
        11.0,
        color,
    );
}

/// 输入框框体左右内边距（Frame inner_margin 的左右各 10pt）。
///
/// [FieldSpec::width] 是**含这层内边距**的总宽：调用方按「总宽」做行内位移预算
/// （选项行 = 输入框 + 上移 + 下移 + 移除），框内文字宽度再由它减去 2 * 本常量。
const FIELD_PAD_X: f32 = 10.0;

/// 选项行内「上移 / 下移」按钮直径（与 reorder_button 的 24pt 热区一致）。
const REORDER_BTN: f32 = 24.0;
/// 选项行内测验「正确答案」按钮直径。
const CORRECT_BTN: f32 = 24.0;
/// 选项行内各控件之间的水平间距（与 ui.spacing 的 8pt 一致）。
const ROW_GAP: f32 = 8.0;
/// 输入框右内侧 emoji / 媒体按钮的方形边长。
const BUTTON_SLOT: f32 = 28.0;

/// 输入框规格（参数较多，收成结构体，避免一长串位置参数）。
struct FieldSpec<'a> {
    id: &'a str,
    placeholder: &'a str,
    multiline: bool,
    limit: usize,
    /// 总宽（含框体内边距）；0 = 占满可用宽度。
    width: f32,
    /// 右侧是否留 emoji 按钮位（问题 / 描述 / 每个选项 / 解析都有）。
    emoji: bool,
    /// 右侧是否放方形媒体格子（描述与选项有，问题与解析没有）。
    media: bool,
    /// 该字段当前挂的媒体；None = 空格子（点击开菜单）。
    current_media: Option<PollMedia>,
}

struct FieldReply {
    text_id: egui::Id,
    /// 输入框外框（计数按它的右边界对齐）。
    rect: Rect,
    /// emoji 按钮位置（作为表情面板的锚点）。
    emoji_rect: Rect,
    emoji_clicked: bool,
    /// 方形媒体格子（菜单锚点 / 预览点击区）；不支持媒体时是空矩形。
    thumb_rect: Rect,
    thumb_action: poll_media_thumb::PollThumbAction,
}

fn field(ui: &mut Ui, value: &mut String, spec: FieldSpec<'_>) -> FieldReply {
    let media = spec.current_media.clone();
    // width 是**框体总宽**（调用方的行内位移预算按它算）。Frame 自己还会加左右各
    // FIELD_PAD_X，所以框内只给 width - 2*FIELD_PAD_X；不扣这一层的话每个输入框会比
    // 预算宽 20pt，选项行会一路把卡片撑宽、两行之间还会横向错位。
    let width = if spec.width > 0.0 {
        spec.width
    } else {
        ui.available_width()
    };
    let inner_width = (width - FIELD_PAD_X * 2.0).max(60.0);
    // 按钮叠在输入框右内侧（.poll-rich-trailing 绝对定位在输入框）
    // 文字右侧留出位置，避免打字打到按钮底下。描述 / 选项同时有 emoji 与媒体两个按钮。
    let button_span = BUTTON_SLOT * u8::from(spec.emoji) as f32
        + if spec.media {
            poll_media_thumb::INLINE_SIDE
        } else {
            0.0
        };
    let trailing = if button_span > 0.0 {
        button_span + 6.0
    } else {
        0.0
    };
    let mut text_id = egui::Id::NULL;
    let frame = egui::Frame::new()
        .fill(theme::composer_surface())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(Margin::symmetric(FIELD_PAD_X as i8, 8))
        .show(ui, |ui| {
            ui.set_width(inner_width);
            let mut edit = if spec.multiline {
                egui::TextEdit::multiline(value)
            } else {
                egui::TextEdit::singleline(value)
            }
            .id_salt(spec.id)
            .hint_text(crate::i18n::tr_owned(spec.placeholder))
            .font(FontId::proportional(14.0))
            .text_color(theme::text_primary())
            .desired_width((inner_width - trailing).max(48.0));
            if spec.multiline {
                edit = edit.desired_rows(3);
            }
            let response = ui.add(edit);
            text_id = response.id;
            if response.changed() {
                truncate_chars(value, spec.limit);
            }
        });
    let rect = frame.response.rect;
    // 从右往左排：**方形媒体格子在最右**，emoji 在它左边。
    let mut right = rect.right() - 6.0;
    let mut thumb_rect = Rect::NOTHING;
    let mut thumb_action = poll_media_thumb::PollThumbAction::None;
    if spec.media {
        let top = rect.center().y - poll_media_thumb::INLINE_SIDE * 0.5;
        thumb_rect = Rect::from_min_size(
            Pos2::new(right - poll_media_thumb::INLINE_SIDE, top),
            Vec2::splat(poll_media_thumb::INLINE_SIDE),
        );
        let texture = media.as_ref().and_then(|media| match media {
            PollMedia::Photo { path, .. } | PollMedia::Video { path, .. } => {
                let (texture, _) = crate::ui::pages::message::media_cache::viewer_texture_local(
                    ui.ctx(),
                    path.as_path(),
                );
                texture
            }
            _ => None,
        });
        thumb_action =
            poll_media_thumb::show_at(ui, thumb_rect, media.as_ref(), texture.as_ref(), spec.id);
        right -= poll_media_thumb::INLINE_SIDE;
    }
    let mut emoji_rect = thumb_rect;
    let mut emoji_clicked = false;
    if spec.emoji {
        emoji_rect = Rect::from_min_size(
            Pos2::new(right - BUTTON_SLOT, rect.top() + 6.0),
            Vec2::splat(BUTTON_SLOT),
        );
        emoji_clicked = field_button(ui, emoji_rect, spec.id, "poll-emoji-btn", Icon::Smile);
    }
    FieldReply {
        text_id,
        rect,
        emoji_rect,
        emoji_clicked,
        thumb_rect,
        thumb_action,
    }
}

/// 截图夹具：`TD_POLL_MEDIA_DEMO=1` 时给草稿填满各类媒体，方便一次看全所有缩略图。
///
/// 只在 demo 构建里生效（AGENTS.md §4 / H3：调试钩子不进入正式构建）。
#[cfg(feature = "demo")]
fn seed_demo_media(draft: &mut PollDraft) {
    if std::env::var_os("TD_POLL_MEDIA_DEMO").is_none() {
        return;
    }
    if draft.media.is_some() || !draft.question.is_empty() {
        return;
    }
    // 用仓库自带的图标当图片素材，避免依赖外部文件。
    let icon = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/app/icon-512.png");
    draft.question = "这次上新你最想要哪个？".to_string();
    draft.description = "投票截止到周日，欢迎补充选项".to_string();
    draft.media = Some(PollMedia::Photo {
        path: icon.clone(),
        width: 512,
        height: 512,
    });
    draft.options = vec![
        "带插图的方案".to_string(),
        "视频演示".to_string(),
        "带链接的说明".to_string(),
        "附近体验店".to_string(),
    ];
    draft.option_media = vec![
        Some(PollMedia::Sticker {
            file_id: 0,
            width: 512,
            height: 512,
            name: "🎉".to_string(),
        }),
        Some(PollMedia::Video {
            path: icon.clone(),
            width: 512,
            height: 512,
            duration: 12,
        }),
        Some(PollMedia::Link {
            url: "https://t.me/tdeeeg/2025".to_string(),
        }),
        Some(PollMedia::Location {
            latitude: 39.9042,
            longitude: 116.4074,
            title: "北京".to_string(),
            address: "东城区".to_string(),
        }),
    ];
}

#[cfg(not(feature = "demo"))]
fn seed_demo_media(_draft: &mut PollDraft) {}

/// 缩略图点开 → 交给 App 的预览动作；链接 / 位置 / 贴纸没有可打开的通道，返回 None。
fn preview_action(media: PollMedia) -> Option<P0Action> {
    let title = media.label();
    match media {
        PollMedia::Photo { path, .. } => Some(P0Action::PollPreviewMedia {
            path,
            kind: PollPreviewKind::Photo,
            title,
        }),
        PollMedia::Video { path, .. } => Some(P0Action::PollPreviewMedia {
            path,
            kind: PollPreviewKind::Video,
            title,
        }),
        PollMedia::Audio { path, .. } => Some(P0Action::PollPreviewMedia {
            path,
            kind: PollPreviewKind::Audio,
            title,
        }),
        // 贴纸要 TDLib file_id、位置要地图、链接只能看：都不开查看器。
        PollMedia::Sticker { .. } | PollMedia::Location { .. } | PollMedia::Link { .. } => None,
    }
}

/// 输入框右侧的小按钮（28pt 圆角热区，hover 出浅底 + 图标转为正文色）。
///
/// emoji 与媒体共用同一套外观，只是图标与 id 不同。
fn field_button(ui: &mut Ui, rect: Rect, field_id: &str, kind: &str, icon: Icon) -> bool {
    let response = ui.interact(rect, ui.scope_id().with((kind, field_id)), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, theme::list_hover());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        if response.hovered() {
            theme::text_primary()
        } else {
            theme::text_faint()
        },
    );
    response.clicked()
}

fn switch_line(ui: &mut Ui, title: &str, desc: &str, value: &mut bool) -> bool {
    settings_kit::switch_card(ui, title, desc, value, Vec2::new(40.0, 24.0))
}

fn correct_option(ui: &mut Ui, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let radius = if selected { 6 } else { 12 };
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(radius),
        if selected {
            theme::brand()
        } else {
            theme::composer_surface()
        },
    );
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(radius),
        Stroke::new(
            1.0,
            if selected {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
        egui::StrokeKind::Inside,
    );
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
            theme::on_brand(),
        );
    }
    response.clicked()
}

/// 选项行的上移 / 下移按钮。不可用的位置只占位、不画按钮（不留点了没反应的假交互）。
fn reorder_button(ui: &mut Ui, id: String, icon: Icon, enabled: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
    if !enabled {
        return false;
    }
    settings_kit::icon_button(ui, rect, &id, icon, theme::text_muted())
}

// ── 弹窗内状态（存 egui 临时数据，不新增全局状态）────────────────────

#[derive(Clone, Default)]
struct PollDialogState {
    /// 正打开的表情面板 + 它要写入的字段。
    emoji: Option<(PollEmojiField, PickerState)>,
    countries_open: bool,
    country_query: String,
    country_picked: Vec<String>,
    /// 媒体菜单：打开在哪个目标 + 用哪条输入框的按钮作锚点。
    media_menu: Option<(PollMediaTarget, Rect)>,
    /// 链接输入弹窗（只有选项能挂链接）。
    link_for: Option<PollMediaTarget>,
    link_text: String,
}

fn dialog_state_id() -> egui::Id {
    egui::Id::unique("p0-poll-dialog-state")
}

// ── 渲染 ────────────────────────────────────────────────────────────

pub fn render(
    ctx: &egui::Context,
    chat_id: i64,
    draft: &mut PollDraft,
    data: &P0Data<'_>,
    show_errors: &mut bool,
    // pending_media：App 选完的媒体（文件对话框）；本帧取走后由弹窗写进草稿。
    pending_media: &mut Option<(PollMediaTarget, PollMedia)>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    // 频道专属两项的显示条件。
    let is_channel = poll_channel_scope(data.chats, chat_id);
    // 调试钩子：一次性把各类媒体塞进草稿，用于截图核对缩略图外观。
    // 只在 demo 构建里编译，正式构建里这个函数体是空操作（见下）。
    seed_demo_media(draft);
    let draft_cell = RefCell::new(std::mem::take(draft));
    let actions_out = RefCell::new(Vec::new());
    let show_errors_cell = Cell::new(*show_errors);
    // 本帧画出来的 TextEdit id：emoji 选中后要按 id 读光标、再写回光标。
    let field_ids: RefCell<Vec<(PollEmojiField, egui::Id)>> = RefCell::new(Vec::new());
    let open_emoji: Cell<Option<(PollEmojiField, Rect)>> = Cell::new(None);
    let open_media: Cell<Option<(PollMediaTarget, Rect)>> = Cell::new(None);
    let remove_media: Cell<Option<PollMediaTarget>> = Cell::new(None);
    // 本帧点了缩略图：媒体 + 它的目标（目标只用来判断能不能打开，不影响动作内容）。
    let preview: Cell<Option<(PollMedia, PollMediaTarget)>> = Cell::new(None);
    let open_countries = Cell::new(false);
    let mut state = ctx
        .data(|memory| memory.get_temp::<PollDialogState>(dialog_state_id()))
        .unwrap_or_default();

    // App 选完的媒体：本帧取走写进草稿（放在渲染前，等本帧预览就能画出来）。
    if let Some((target, media)) = pending_media.take() {
        draft_cell.borrow_mut().set_media(target, Some(media));
    }

    // 非频道一律清零：动作里不会带出频道专属字段。
    if !is_channel {
        let mut current = draft_cell.borrow_mut();
        current.members_only = false;
        current.country_codes.clear();
    }

    // 子浮层开着时，Esc 只关子浮层：先把它消费掉，弹窗本身这一帧就看不到 Esc。
    if state.emoji.is_some()
        || state.countries_open
        || state.media_menu.is_some()
        || state.link_for.is_some()
    {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            state.emoji = None;
            state.countries_open = false;
            state.media_menu = None;
            state.link_for = None;
        }
    }

    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-poll-dialog",
        &tr("NewPoll", "创建投票"),
        512.0,
        |ui: &mut Ui| {
            let mut draft = draft_cell.borrow_mut();
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 12.0);

            label(&mut *ui, &tr("Question", "Question"));
            let question = field(
                &mut *ui,
                &mut draft.question,
                FieldSpec {
                    id: "poll-question",
                    placeholder: &tr("QuestionHint", "输入问题"),
                    multiline: false,
                    limit: QUESTION_LIMIT,
                    width: -1.0,
                    emoji: true,
                    // 问题不支持附媒体。
                    media: false,
                    current_media: None,
                },
            );
            field_ids
                .borrow_mut()
                .push((PollEmojiField::Question, question.text_id));
            if question.emoji_clicked {
                open_emoji.set(Some((PollEmojiField::Question, question.emoji_rect)));
            }
            counter(
                &mut *ui,
                question.rect.right(),
                draft.question.chars().count(),
                QUESTION_LIMIT,
            );

            label(&mut *ui, &tr("QuestionDescriptionHint", "描述（可选）"));
            // 先取出媒体快照：field() 里要 &mut draft.description，同时还要读 draft.media。
            let description_media = draft.media.clone();
            let description = field(
                &mut *ui,
                &mut draft.description,
                FieldSpec {
                    id: "poll-description",
                    placeholder: &tr("QuestionDescriptionHint", "输入描述（可选）"),
                    multiline: true,
                    limit: DESCRIPTION_LIMIT,
                    width: -1.0,
                    emoji: true,
                    // 简介可带图片 / 视频 / 音乐 / 位置，只能挂一个。
                    media: true,
                    current_media: description_media,
                },
            );
            field_ids
                .borrow_mut()
                .push((PollEmojiField::Description, description.text_id));
            if description.emoji_clicked {
                open_emoji.set(Some((PollEmojiField::Description, description.emoji_rect)));
            }
            match description.thumb_action {
                poll_media_thumb::PollThumbAction::OpenMenu => {
                    open_media.set(Some((PollMediaTarget::Description, description.thumb_rect)));
                }
                poll_media_thumb::PollThumbAction::Open => {
                    if let Some(media) = draft.media.clone() {
                        preview.set(Some((media, PollMediaTarget::Description)));
                    }
                }
                poll_media_thumb::PollThumbAction::Remove => {
                    remove_media.set(Some(PollMediaTarget::Description));
                }
                poll_media_thumb::PollThumbAction::None => {}
            }

            counter(
                &mut *ui,
                description.rect.right(),
                draft.description.chars().count(),
                DESCRIPTION_LIMIT,
            );

            label(&mut *ui, &tr("PollOptions", "PollOptions"));
            let option_count = draft.options.len();
            let quiz = draft.quiz;
            let mut remove_option = None;
            let mut moved_option = None;
            for index in 0..option_count {
                let mut field_rect = Rect::NOTHING;
                ui.horizontal(|ui: &mut Ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if quiz {
                        let selected = draft.correct_option == Some(index);
                        if correct_option(ui, selected) {
                            draft.correct_option = Some(index);
                        }
                    }
                    let quiz_w = if quiz { CORRECT_BTN + ROW_GAP } else { 0.0 };
                    // 行内固定项：正确项按钮（可选）+ 上移 + 下移 + 「移除」按钮 + 各自间距，
                    // 剩下的宽度全给输入框。移除按钮用同一把尺子量出来的真实宽度，不再写死 56：
                    // 写死会在中文「移除」时偏窄、在英文 Remove 时偏宽，行右侧就会挤出边界。
                    let remove_w = settings_kit::small_button_width(&crate::i18n::tr_owned("RemoveWallpaperAction"));
                    let width = (ui.available_width()
                        - quiz_w
                        - REORDER_BTN * 2.0
                        - remove_w
                        - ROW_GAP * 4.0)
                        .max(120.0);
                    let salt = format!("poll-option-{index}");
                    // 同简介：先快照媒体，避免与 &mut options[index] 的借用冲突。
                    let option_media_snapshot = draft.option_media.get(index).cloned().flatten();
                    let reply = field(
                        &mut *ui,
                        &mut draft.options[index],
                        FieldSpec {
                            id: &salt,
                            placeholder: &tr("OptionHint", "输入选项"),
                            multiline: false,
                            limit: OPTION_LIMIT,
                            width,
                            emoji: true,
                            // 选项可带图片 / 视频 / 贴纸 / 位置 / 链接，每个选项一个。
                            media: true,
                            current_media: option_media_snapshot.clone(),
                        },
                    );
                    field_rect = reply.rect;
                    field_ids
                        .borrow_mut()
                        .push((PollEmojiField::Option(index), reply.text_id));
                    if reply.emoji_clicked {
                        open_emoji.set(Some((PollEmojiField::Option(index), reply.emoji_rect)));
                    }
                    match reply.thumb_action {
                        poll_media_thumb::PollThumbAction::OpenMenu => {
                            open_media
                                .set(Some((PollMediaTarget::Option(index), reply.thumb_rect)));
                        }
                        poll_media_thumb::PollThumbAction::Open => {
                            if let Some(media) = draft.option_media.get(index).cloned().flatten() {
                                preview.set(Some((media, PollMediaTarget::Option(index))));
                            }
                        }
                        poll_media_thumb::PollThumbAction::Remove => {
                            remove_media.set(Some(PollMediaTarget::Option(index)));
                        }
                        poll_media_thumb::PollThumbAction::None => {}
                    }
                    // 排序：上移 / 下移（是拖拽手柄；这里给等价的可点控件
                    // 第一行不画上移、最后一行不画下移，不会出现点了没反应的按钮）。
                    if reorder_button(
                        &mut *ui,
                        format!("poll-option-up-{index}"),
                        Icon::ArrowUp,
                        index > 0,
                    ) {
                        moved_option = Some((index, -1));
                    }
                    if reorder_button(
                        &mut *ui,
                        format!("poll-option-down-{index}"),
                        Icon::ArrowDown,
                        index + 1 < option_count,
                    ) {
                        moved_option = Some((index, 1));
                    }
                    if settings_kit::small_button(&mut *ui, &crate::i18n::tr_owned("RemoveWallpaperAction"), false) {
                        remove_option = Some(index);
                    }
                });
                let used = draft
                    .options
                    .get(index)
                    .map(|option| option.chars().count())
                    .unwrap_or(0);
                counter(&mut *ui, field_rect.right(), used, OPTION_LIMIT);
            }
            if let Some(target) = remove_media.take() {
                draft.set_media(target, None);
            }
            if let Some(index) = remove_option {
                draft.remove_option(index);
            } else if let Some((index, delta)) = moved_option {
                draft.move_option(index, delta);
            }
            if draft.options.len() < MAX_OPTIONS {
                if settings_kit::small_button(&mut *ui, &tr("AddAnOption", "添加选项"), false) {
                    draft.add_option();
                }
            } else {
                hint(&mut *ui, "own.message.aximum_10_options_505ab4a7", theme::text_faint());
            }
            if quiz {
                hint(
                    &mut *ui,
                    &tr("PollV2SetCorrectAnswerInfo", "标记一个选项为正确答案"),
                    theme::text_faint(),
                );
            }

            label(&mut *ui, &tr("Settings", "Settings"));
            // 频道里投票是匿名的
            // 所以「匿名投票」这一行和「允许添加选项」一样，频道里不显示。
            if !is_channel {
                switch_line(
                    &mut *ui,
                    &tr("EditAdminSendAnonymously", "AnonymousPoll"),
                    &crate::i18n::tr_owned("own.message.on_t_show_who_voted_5371c89c"),
                    &mut draft.anonymous,
                );
            }
            if draft.quiz {
                settings_kit::switch_card_readonly(
                    &mut *ui,
                    &tr("PollV2AllowMultipleAnswers", "PollV2AllowMultipleAnswers"),
                    &tr("PollV2AllowMultipleAnswersInfo", "测验模式只能选择一个答案"),
                    false,
                    Vec2::new(40.0, 24.0),
                );
            } else {
                switch_line(
                    &mut *ui,
                    &tr("PollV2AllowMultipleAnswers", "PollV2AllowMultipleAnswers"),
                    &tr("PollV2AllowMultipleAnswersInfo", "每条消息可以选择多个选项"),
                    &mut draft.multiple,
                );
            }
            if !is_channel {
                if draft.quiz {
                    settings_kit::switch_card_readonly(
                        &mut *ui,
                        &tr("PollV2AllowAddingOptions", "PollV2AllowAddingOptions"),
                        &tr("PollV2AllowAddingOptionsInfo", "测验模式不能追加选项"),
                        false,
                        Vec2::new(40.0, 24.0),
                    );
                } else {
                    switch_line(
                        &mut *ui,
                        &tr("PollV2AllowAddingOptions", "PollV2AllowAddingOptions"),
                        &tr("PollV2AllowAddingOptionsInfo", "允许其他参与者补充选项"),
                        &mut draft.allow_adding,
                    );
                }
            }
            if !draft.quiz {
                switch_line(
                    &mut *ui,
                    &tr("PollV2AllowRevoting", "PollV2AllowRevoting"),
                    &tr("PollV2AllowRevotingInfo", "允许在投票结束前更改选择"),
                    &mut draft.allow_revoting,
                );
            }
            switch_line(
                &mut *ui,
                &tr("PollV2ShuffleOptions", "打乱选项"),
                &tr("PollV2ShuffleOptionsInfo", "向不同参与者展示不同选项顺序"),
                &mut draft.shuffle,
            );
            if switch_line(
                &mut *ui,
                &tr("PollQuiz", "测验模式"),
                &tr("QuizInfo", "设置正确答案与解析"),
                &mut draft.quiz,
            ) && draft.quiz
            {
                draft.multiple = false;
                draft.allow_adding = false;
                draft.allow_revoting = false;
            }

            // —— 频道专属——
            if is_channel {
                switch_line(
                    &mut *ui,
                    &tr("PollV2RestrictToSubscribers", "仅订阅者"),
                    &tr(
                        "PollV2RestrictToSubscribersInfo",
                        "只有加入 24 小时以上的订阅者可以投票",
                    ),
                    &mut draft.members_only,
                );
                let count = draft.country_codes.len();
                let summary = if count == 0 {
                    tr("SearchCountriesSelect", "SearchCountriesSelect")
                } else {
                    crate::i18n::tr_owned("own.message.countries_8974865f").replacen("{}", &count.to_string(), 1)
                };
                ui.horizontal(|ui: &mut Ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    inline_label(
                        ui,
                        &tr("PollV2AllowedCountries", "PollV2AllowedCountries"),
                        14.0,
                        theme::text_primary(),
                    );
                    if settings_kit::small_button(&mut *ui, &summary, false) {
                        open_countries.set(true);
                    }
                });
            }

            let duration_label = draft.duration_label();
            ui.horizontal(|ui: &mut Ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                inline_label(
                    ui,
                    &tr("PollV2PollDuration", "PollV2PollDuration"),
                    14.0,
                    theme::text_primary(),
                );
                if settings_kit::small_button(&mut *ui, &duration_label, false) {
                    draft.cycle_duration();
                }
            });
            if draft.duration != 0 {
                switch_line(
                    &mut *ui,
                    &tr("PollV2HideResults", "PollV2HideResults"),
                    &tr("PollV2HideResultsInfo", "投票结束前不显示结果"),
                    &mut draft.hide_results,
                );
            }

            if draft.quiz {
                label(&mut *ui, &tr("AddAnExplanation", "答案解析"));
                let solution = field(
                    &mut *ui,
                    &mut draft.solution,
                    FieldSpec {
                        id: "poll-solution",
                        placeholder: &tr("AddAnExplanation", "输入答案解析"),
                        multiline: true,
                        limit: SOLUTION_LIMIT,
                        width: -1.0,
                        emoji: true,
                        media: false,
                        current_media: None,
                    },
                );
                field_ids
                    .borrow_mut()
                    .push((PollEmojiField::Solution, solution.text_id));
                if solution.emoji_clicked {
                    open_emoji.set(Some((PollEmojiField::Solution, solution.emoji_rect)));
                }
                counter(
                    &mut *ui,
                    solution.rect.right(),
                    draft.solution.chars().count(),
                    SOLUTION_LIMIT,
                );
            }

            if show_errors_cell.get() {
                if let Some(error) = draft.validation_error() {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr_owned(error))
                            .size(12.0)
                            .color(theme::error()),
                    );
                } else if chat_id == 0 {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr_owned("own.message.elect_a_chat_first_059c9424"))
                            .size(12.0)
                            .color(theme::error()),
                    );
                }
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            let mut submitted = false;
            if settings_kit::button(&mut *ui, &tr("Create", "创建投票"), true) {
                show_errors_cell.set(true);
                let current = draft_cell.borrow();
                // 目标会话是弹窗打开时绑定的 chat_id（不再是实时的 data.selected_chat）。
                if let Some(action) = current.send_action(chat_id) {
                    actions_out.borrow_mut().push(action);
                    submitted = true;
                }
            }
            if submitted {
                ModalChoice::Close
            } else if settings_kit::button(&mut *ui, &crate::i18n::tr_owned("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );

    // —— 弹窗之后的浮层：emoji 面板 / 国家多选 ——
    // 两者都是 Order::Foreground 的 Area；egui 在同一 Order 内按创建顺序叠放，
    // 所以必须放在 modal_dialog 返回之后画，才不会被遮罩盖住、也不会被卡片裁剪。
    if let Some((field, anchor)) = open_emoji.get() {
        state.emoji = Some((field, PickerState::new(Host::Folder).with_anchor(anchor)));
        state.countries_open = false;
    }
    if open_countries.get() {
        state.country_picked = draft_cell.borrow().country_codes.clone();
        state.country_query.clear();
        state.countries_open = true;
        state.emoji = None;
    }
    if let Some((field, mut picker)) = state.emoji.take() {
        let mut keep_open = true;
        let picker_actions =
            emoji_picker::show_overlay(ctx, &mut picker, &PickerOptions::default());
        for action in picker_actions {
            match action {
                emoji_picker::Action::Select { value, .. } => match value.as_unicode() {
                    Some(text) => {
                        apply_emoji(
                            ctx,
                            &mut draft_cell.borrow_mut(),
                            &field_ids.borrow(),
                            field,
                            text,
                        );
                        keep_open = false;
                    }
                    // 自定义 emoji：本弹窗四个字段都是纯文本（用 PollRichInput 额外存
                    // 自定义 emoji 实体数组），没有实体通道，明确忽略而不是塞占位字符。
                    // Host::Folder 本身不画自定义 emoji 分组，这条只是兜底。
                    None => {}
                },
                emoji_picker::Action::Close => keep_open = false,
                // 分类 / 搜索 / 肤色 / 加载更多由 picker 自己或业务层处理：本弹窗用的是
                // 内置静态 emoji 目录，不需要回写宿主。
                _ => {}
            }
        }
        if keep_open {
            state.emoji = Some((field, picker));
        }
    }
    if state.countries_open {
        if country_dialog(ctx, &mut state, &mut draft_cell.borrow_mut()) {
            state.countries_open = false;
        }
    }

    // —— 媒体：按钮 → 菜单 → （本地文件 / 链接 / 位置）——
    if let Some((target, anchor)) = open_media.get() {
        state.media_menu = Some((target, anchor));
        state.emoji = None;
        state.countries_open = false;
    }
    if let Some((target, anchor)) = state.media_menu {
        match media_menu(ctx, target, anchor) {
            MediaMenuOutcome::KeepOpen => {}
            MediaMenuOutcome::Close => state.media_menu = None,
            MediaMenuOutcome::Pick(action) => {
                state.media_menu = None;
                match action {
                    PollMediaMenuAction::Gallery | PollMediaMenuAction::Audio => {
                        let kind = if action == PollMediaMenuAction::Audio {
                            PollMediaPick::Audio
                        } else {
                            PollMediaPick::Gallery
                        };
                        actions_out.borrow_mut().push(P0Action::PollPickMedia {
                            chat_id,
                            target,
                            kind,
                        });
                    }
                    PollMediaMenuAction::Location => {
                        // 位置直接取弹窗里当前坐标（与「发送位置」弹窗同一套经纬度来源）。
                        let coordinates = location_for_media();
                        draft_cell.borrow_mut().set_media(
                            target,
                            Some(PollMedia::Location {
                                latitude: coordinates.0,
                                longitude: coordinates.1,
                                title: String::new(),
                                address: String::new(),
                            }),
                        );
                    }
                    PollMediaMenuAction::Link => {
                        state.link_for = Some(target);
                        state.link_text.clear();
                    }
                    PollMediaMenuAction::Remove => {
                        draft_cell.borrow_mut().set_media(target, None);
                    }
                    PollMediaMenuAction::Sticker => {}
                }
            }
        }
    }
    // 缩略图点开：图片 / 视频走查看器，音乐走播放器（都交给 App，UI 层不开窗口）。
    if let Some((media, _target)) = preview.take() {
        if let Some(action) = preview_action(media) {
            actions_out.borrow_mut().push(action);
        }
    }
    if let Some(target) = state.link_for {
        match link_dialog(ctx, &state.link_text.clone()) {
            LinkDialogOutcome::KeepOpen(text) => state.link_text = text,
            LinkDialogOutcome::Close => state.link_for = None,
            LinkDialogOutcome::Submit(text) => {
                state.link_for = None;
                let url = text.trim().to_string();
                if !url.is_empty() {
                    draft_cell
                        .borrow_mut()
                        .set_media(target, Some(PollMedia::Link { url }));
                }
            }
        }
    }

    if outcome.closed {
        // 关掉弹窗就丢掉临时状态：下次打开不残留上一次的面板 / 勾选。
        ctx.data_mut(|memory| memory.remove::<PollDialogState>(dialog_state_id()));
    } else {
        let snapshot = state;
        ctx.data_mut(|memory| memory.insert_temp(dialog_state_id(), snapshot));
    }

    *draft = draft_cell.into_inner();
    *show_errors = show_errors_cell.get();
    actions.extend(actions_out.into_inner());
    outcome
}

/// 读某个输入框当前的光标字符区间（None = 这一帧没画到 / 从未获得焦点）。
///
/// egui 的 TextEdit 状态是字符下标（CCursor.index），不是 byte 下标；
/// insert_emoji_at 同样按字符计算，两者直接对齐。
fn caret_char_range(ctx: &egui::Context, id: egui::Id) -> Option<(usize, usize)> {
    let state = egui::TextEdit::load_state(ctx, id)?;
    let range = state.cursor.char_range()?;
    let chars = range.as_sorted_char_range();
    Some((chars.start.0, chars.end.0))
}

fn apply_emoji(
    ctx: &egui::Context,
    draft: &mut PollDraft,
    ids: &[(PollEmojiField, egui::Id)],
    field: PollEmojiField,
    emoji: &str,
) {
    let limit = field.limit();
    let text_id = ids
        .iter()
        .find(|(candidate, _)| *candidate == field)
        .map(|(_, id)| *id);
    let caret = text_id.and_then(|id| caret_char_range(ctx, id));
    let Some(target) = field_mut(draft, field) else {
        return;
    };
    let (next, caret_index) = insert_emoji_at(target, caret, emoji, limit);
    *target = next;
    let Some(id) = text_id else {
        return;
    };
    // 光标落到插入内容之后（insertAtCaret 同样把 selection 设到插入末尾）。
    if let Some(mut edit_state) = egui::TextEdit::load_state(ctx, id) {
        let range = egui::text::CCursorRange::one(egui::text::CCursor::new(caret_index));
        edit_state.cursor.set_char_range(Some(range));
        egui::TextEdit::store_state(ctx, id, edit_state);
    }
    ctx.memory_mut(|memory| memory.request_focus(id));
}

// ── 媒体菜单 / 链接弹窗 ──────────────────────────────────────────────

/// 媒体菜单的宿主（ContextMenu 里有 FnOnce 闭包，放 thread_local，与附件菜单一致）。
struct PollMediaMenuHost {
    menu: crate::ui::components::context_menu::ContextMenu,
    slot: Rc<RefCell<Option<PollMediaMenuAction>>>,
}

thread_local! {
    static MEDIA_MENU: RefCell<Option<PollMediaMenuHost>> = const { RefCell::new(None) };
}

enum MediaMenuOutcome {
    KeepOpen,
    Close,
    Pick(PollMediaMenuAction),
}

/// 媒体按钮旁边的菜单：复用通用 context_menu，样式与右键菜单一致。
fn media_menu(ctx: &egui::Context, target: PollMediaTarget, anchor: Rect) -> MediaMenuOutcome {
    use crate::ui::components::context_menu::{ContextMenu, Menu, MenuAnchor, MenuItem};

    if !MEDIA_MENU.with(|host| host.borrow().is_some()) {
        let slot: Rc<RefCell<Option<PollMediaMenuAction>>> = Rc::new(RefCell::new(None));
        let mut menu = Menu::new()
            .width(196.0)
            .header(crate::i18n::tr_owned("own.message.ttach_media_f540c84c"));
        for action in menu_actions(target) {
            let slot = Rc::clone(&slot);
            menu = menu.item(
                MenuItem::new(action.label(), move || {
                    *slot.borrow_mut() = Some(action);
                })
                .icon(action.icon()),
            );
        }
        let mut controller = ContextMenu::with_id(egui::Id::unique("p0-poll-media-menu"));
        controller.open(ctx, menu, MenuAnchor::element(anchor));
        MEDIA_MENU.with(|host| {
            *host.borrow_mut() = Some(PollMediaMenuHost {
                menu: controller,
                slot,
            });
        });
    }
    let closed = Cell::new(false);
    let picked = MEDIA_MENU.with(|host| {
        let mut host = host.borrow_mut();
        let Some(host) = host.as_mut() else {
            return None;
        };
        let _ = host.menu.show(ctx);
        if let Some(run) = host.menu.take_action() {
            run();
        }
        let action = host.slot.borrow_mut().take();
        if !host.menu.is_open() {
            // 菜单自己关掉了（点外部 / Esc / 选中项）：清宿主，下一帧按需重开。
            closed.set(true);
        }
        action
    });
    if closed.get() {
        MEDIA_MENU.with(|host| *host.borrow_mut() = None);
    }
    let still_open = MEDIA_MENU.with(|host| host.borrow().is_some());
    match picked {
        Some(action) => MediaMenuOutcome::Pick(action),
        None if still_open => MediaMenuOutcome::KeepOpen,
        None => MediaMenuOutcome::Close,
    }
}

enum LinkDialogOutcome {
    KeepOpen(String),
    Close,
    Submit(String),
}

/// 链接输入弹窗（只有选项能挂链接）。
fn link_dialog(ctx: &egui::Context, current: &str) -> LinkDialogOutcome {
    let text = RefCell::new(current.to_string());
    let submitted = Cell::new(false);
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-poll-link",
        &crate::i18n::tr_owned("StoryLinkAdd"),
        420.0,
        |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 10.0);
            settings_kit::text_row(
                &mut *ui,
                &crate::i18n::tr_owned("SetUrlPlaceholder"),
                "https://",
                &mut text.borrow_mut(),
            );
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &crate::i18n::tr_owned("OK"), true) {
                submitted.set(true);
            }
            if settings_kit::button(&mut *ui, &crate::i18n::tr_owned("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    let value = text.into_inner();
    if outcome.closed {
        if submitted.get() {
            LinkDialogOutcome::Submit(value)
        } else {
            LinkDialogOutcome::Close
        }
    } else {
        LinkDialogOutcome::KeepOpen(value)
    }
}

/// 媒体里「位置」用的坐标：与「发送位置」弹窗的默认值一致。
///
/// TDLib 生成层没有 getLocation，本客户端也还没接设备定位，所以这里用同一个默认坐标，
/// 不画一个点了没反应的「我的位置」按钮（V2）。
fn location_for_media() -> (f64, f64) {
    (39.9042, 116.4074)
}

// ── 国家多选 ────────────────────────────────────────────────────────

/// 国家多选弹窗（最小实现）。返回 true 表示应关闭。
fn country_dialog(ctx: &egui::Context, state: &mut PollDialogState, draft: &mut PollDraft) -> bool {
    let query = RefCell::new(std::mem::take(&mut state.country_query));
    let picked = RefCell::new(std::mem::take(&mut state.country_picked));
    let apply = Cell::new(false);
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-poll-countries",
        &tr("PollV2AllowedCountries", "PollV2AllowedCountries"),
        460.0,
        |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 8.0);
            settings_kit::text_row(
                &mut *ui,
                &tr("Search", "Search"),
                &tr("SearchCountriesSelect", "输入国家名称或代码"),
                &mut query.borrow_mut(),
            );
            let keyword = query.borrow().clone();
            crate::ui::components::touch_scroll::prepare(ui, "poll_dialog_country_scroll");
            crate::ui::components::touch_scroll::vertical("poll_dialog_country_scroll")
                .max_height(320.0)
                .auto_shrink([false, true])
                .show(&mut *ui, |ui: &mut Ui| {
                    let mut picked = picked.borrow_mut();
                    for (code, name) in COUNTRY_PRESETS {
                        if !country_matches(&keyword, code, name) {
                            continue;
                        }
                        let selected = picked.iter().any(|item| item == code);
                        if country_row(&mut *ui, code, name, selected) {
                            if selected {
                                picked.retain(|item| item != code);
                            } else if picked.len() < MAX_COUNTRIES {
                                picked.push((*code).to_string());
                            }
                        }
                    }
                });
            let count = picked.borrow().len();
            let (note, color) = if count >= MAX_COUNTRIES {
                (
                    crate::i18n::tr_owned("own.message.ou_can_select_up_to_countries_sele_b45a007a")
                        .replacen("{}", &MAX_COUNTRIES.to_string(), 1)
                        .replacen("{}", &count.to_string(), 1),
                    theme::error(),
                )
            } else {
                (
                    crate::i18n::tr_owned("own.message.selected_1f68958b")
                        .replacen("{}", &count.to_string(), 1)
                        .replacen("{}", &MAX_COUNTRIES.to_string(), 1),
                    theme::text_faint(),
                )
            };
            hint(&mut *ui, &note, color);
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            let mut closed = false;
            if settings_kit::button(&mut *ui, &tr("OK", "OK"), true) {
                apply.set(true);
                closed = true;
            }
            if settings_kit::button(&mut *ui, &crate::i18n::tr_owned("Cancel"), false) {
                closed = true;
            }
            if closed {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    state.country_query = query.into_inner();
    state.country_picked = picked.into_inner();
    if apply.get() {
        draft.country_codes = normalize_country_codes(&state.country_picked);
    }
    outcome.closed
}

/// 国家列表的一行（多选）：hover 圆角底色 + 品牌色勾选框 + 两位代码与名称。
fn country_row(ui: &mut Ui, code: &str, name: &str, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    let box_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0, rect.center().y),
        Vec2::splat(18.0),
    );
    ui.painter().rect_filled(
        box_rect,
        5.0,
        if selected {
            theme::brand()
        } else {
            theme::composer_surface()
        },
    );
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(box_rect.center(), Vec2::splat(12.0)),
            theme::on_brand(),
        );
    } else {
        ui.painter().rect_stroke(
            box_rect,
            5.0,
            Stroke::new(1.0, theme::divider()),
            egui::StrokeKind::Inside,
        );
    }
    widgets::text(
        ui,
        Pos2::new(box_rect.right() + 10.0, rect.center().y - 8.0),
        &format!("{code}  {name}"),
        13.0,
        theme::text_primary(),
    );
    response.clicked()
}
