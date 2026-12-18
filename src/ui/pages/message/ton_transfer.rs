//! TON 钱包转账（\`messageTonWalletTransfer\`）消息：
//!
//! - 居中服务消息：动作文案胶囊 + 232×160 的 notice 卡面，卡内是 220×148 的转账卡；
//! - 卡面：八阶切比雪夫光场底图（跟随鼠标 ±8° 旋转）、右上角 48×48 斜切缎带、
//!   56pt 实时 3D 钻石（按住 2.2× 放大、可拖拽）、金额 / 名字 / 两行地址；
//! - 备注在卡面下方，加密备注只画剧透遮罩；
//! - 点卡面打开交易详情弹窗：金额 / 备注 / 对方 / 地址 / 手续费 / 日期。
//!
//! 金额、地址、日期、手续费按统一规则换算。

use std::cell::RefCell;

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextureHandle, Ui, Vec2,
};
use serde_json::Value;

use crate::i18n;
use crate::store::message::{MessageContent, MessageView, SendingState, ServiceMsg};
use crate::store::models::{int_at, AvatarPhoto};
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::diamond_view;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::toast;

/// 卡片本体 220×148、圆角 16。
const CARD_W: f32 = 220.0;
const CARD_H: f32 = 148.0;
const CARD_RADIUS: f32 = 16.0;
/// 钻石边长。
const STONE: f32 = 56.0;
/// 卡面相对 notice 底色的内缩。
const CARD_INSET: f32 = 6.0;
/// 外层 notice 卡面宽 / 高。
const SURFACE_W: f32 = CARD_W + CARD_INSET * 2.0;
/// 低于 0.01 Gram 时保留 4 位小数。
const TWO_DECIMAL_THRESHOLD: i128 = 10_000_000;
/// 卡片金额白色；名字 / 单位青色；地址深蓝。
const CARD_TEXT: Color32 = Color32::from_rgb(255, 255, 255);
const CARD_CYAN: Color32 = Color32::from_rgb(0x5d, 0xe3, 0xff);
const CARD_ADDRESS: Color32 = Color32::from_rgb(0x01, 0x45, 0xd0);
/// 缎带三种状态色。
const RIBBON_RECEIVED: Color32 = Color32::from_rgb(0x4b, 0xb9, 0xfe);
const RIBBON_SENT: Color32 = Color32::from_rgb(0x15, 0xbe, 0x00);
const RIBBON_FAILED: Color32 = Color32::from_rgb(0xf5, 0x59, 0x51);
/// 交易详情主按钮。
const DETAIL_BUTTON: Color32 = Color32::from_rgb(0x2e, 0x9c, 0xd3);

/// GiftSheet.RibbonDrawable.fillRibbonPath 的 48×48 原始路径。
const RIBBON_PATH: &str = "M46.83 24.5 L23.5 1.17 C22.75 .42 21.73 0 20.68 0 C19.62 0 2.73 .05 1.55 .05 C.36 .05 -.23 1.4885 .6 2.32 L45.72 47.44 C46.56 48.28 48 47.68 48 46.5 L48 27.32 C48 26.26 47.5 25.24 46.82 24.5 Z";

/// 转账卡底色系数：81 个浮点系数的八阶二维切比雪夫光场（原值）。
const CARD_COEFFICIENTS: [f32; 81] = [
    118.0459, -0.1993, -1.9499, -0.3581, -0.1884, 0.0752, -0.0598, -0.0315, 0.0823, 0.5941,
    22.9577, 0.2901, -3.9166, -0.1754, 0.3298, -0.0608, 0.0092, 0.0263, 7.0904, -0.7712, 5.2530,
    -0.6835, -1.6036, -0.0401, 0.1089, 0.0695, 0.0446, -1.0808, -4.8400, -0.7890, 4.5892, -0.0112,
    -1.7080, -0.1678, 0.7630, 0.0268, -4.1491, 1.4799, -0.4228, 0.1035, 1.8677, -0.3253, -0.8088,
    0.0105, 0.3258, 0.8774, 0.7157, 0.7613, -2.0285, -0.0873, 1.6007, -0.1436, -0.7490, -0.0764,
    1.6674, -0.6969, -0.8391, 0.2396, -0.8686, 0.1778, 0.8620, -0.2154, -0.4107, -0.9459, 0.0717,
    -0.2927, 1.0214, 0.4710, -1.0809, -0.0763, 1.4813, -0.0732, -1.1380, 0.7543, 1.4322, -0.2560,
    -0.0463, 0.1971, -0.4624, 0.1627, 0.8466,
];
const FIELD_MIDPOINT: f32 = 117.12;
const GREEN_OFFSET: f32 = 6.651125809;
const GREEN_SCALE: f32 = 0.825496426;
const RED_SLOPE: f32 = 0.488476;
const RED_OFFSET: f32 = -50.37209;
const BLUE_BASE: f32 = 250.0;
const BLUE_SPAN: f32 = 5.0;
const BAYER_4: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// 当前会话上下文：出账转账在私聊里要用会话标题 / 头像当对方（TDLib 不给收款人）。
#[derive(Clone, Default)]
pub struct ChatContext {
    pub title: String,
    pub private: bool,
    pub photo: Option<AvatarPhoto>,
    pub accent: u8,
}

/// App 每帧在消息列表前写入当前会话；转账卡 / 详情弹窗从这里取私聊对方。
pub fn set_chat_context(
    ui: &Ui,
    title: &str,
    private: bool,
    photo: Option<AvatarPhoto>,
    accent: u8,
) {
    ui.ctx().data_mut(|data| {
        data.insert_temp(
            egui::Id::unique("ton-transfer-chat-context"),
            ChatContext {
                title: title.to_owned(),
                private,
                photo,
                accent,
            },
        );
    });
}

fn chat_context(ui: &Ui) -> ChatContext {
    ui.ctx()
        .data(|data| data.get_temp::<ChatContext>(egui::Id::unique("ton-transfer-chat-context")))
        .unwrap_or_default()
}

/// 命中 TON 转账服务消息。
pub fn is_ton_transfer(msg: &MessageView) -> bool {
    matches!(
        &msg.content,
        MessageContent::Service(svc) if svc.kind == "messageTonWalletTransfer"
    )
}

/// 解析后的转账消息字段。
#[derive(Clone, Default)]
struct TonData {
    amount: i64,
    address: String,
    comment: String,
    encrypted: bool,
    transaction_id: String,
}

fn parse(data: &Value) -> TonData {
    TonData {
        amount: int_at(data, "/amount").unwrap_or(0),
        address: data
            .get("peer_address")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        comment: data
            .get("comment")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        encrypted: data
            .get("is_comment_encrypted")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        transaction_id: data
            .get("transaction_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Received,
    Sent,
    Failed,
}

impl Status {
    fn ribbon(self) -> Color32 {
        match self {
            Self::Received => RIBBON_RECEIVED,
            Self::Sent => RIBBON_SENT,
            Self::Failed => RIBBON_FAILED,
        }
    }

    fn tag_key(self) -> (&'static str, &'static str) {
        match self {
            Self::Received => ("WalletTransferStatusReceived", "received"),
            Self::Sent => ("WalletTransferStatusSent", "sent"),
            Self::Failed => ("WalletTransferStatusFailed", "failed"),
        }
    }
}

fn status_of(amount: i64, outgoing: bool, failed: bool) -> Status {
    if failed {
        Status::Failed
    } else if outgoing || amount < 0 {
        Status::Sent
    } else {
        Status::Received
    }
}

// ── 金额 / 地址格式化 ─────────

#[derive(Clone, Default)]
struct GramAmount {
    sign: String,
    whole: String,
    fraction: String,
}

impl GramAmount {
    fn number(&self) -> String {
        format!("{}{}", self.whole, self.fraction)
    }
}

fn format_gram_value(absolute: i128, max_decimals: u32) -> (String, String) {
    let factor = 10i128.pow(max_decimals);
    let scaled = (absolute * factor + 500_000_000) / 1_000_000_000;
    let whole = scaled / factor;
    let mut fraction = (scaled % factor).to_string();
    while fraction.len() < max_decimals as usize {
        fraction.insert(0, '0');
    }
    let fraction = fraction.trim_end_matches('0');
    let fraction = if fraction.is_empty() {
        String::new()
    } else {
        format!(".{fraction}")
    };
    (whole.to_string(), fraction)
}

fn format_gram_amount(amount: i64, force_outgoing: bool) -> GramAmount {
    let nano = amount as i128;
    let absolute = nano.abs();
    let decimals = if absolute < TWO_DECIMAL_THRESHOLD {
        4
    } else {
        2
    };
    let (whole, fraction) = format_gram_value(absolute, decimals);
    GramAmount {
        sign: if nano < 0 || force_outgoing {
            "\u{2013}".to_owned()
        } else {
            "+".to_owned()
        },
        whole,
        fraction,
    }
}

fn gram_number(amount: i64) -> String {
    let g = format_gram_amount(amount, false);
    g.number()
}

fn amount_with_unit(amount: i64) -> String {
    // 动作文案里的金额是「数字 + Grams」的复数模板（外币卡面才用全大写单位）。
    i18n::tr("Grams", "{0} Grams").replace("{0}", &gram_number(amount))
}

fn ticker() -> String {
    i18n::tr("GramCurrency", "GRAM")
}

/// 地址转大写、每 4 字符一组、从中间折成两行（卡片）。
fn format_gram_address(address: &str) -> String {
    let upper = address.trim().to_uppercase();
    if upper.is_empty() {
        return String::new();
    }
    let groups: Vec<String> = upper
        .chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|chunk| chunk.iter().collect())
        .collect();
    if groups.len() < 2 {
        return upper;
    }
    let line_break = groups.len() / 2;
    groups
        .iter()
        .enumerate()
        .map(|(index, group)| {
            if index == 0 {
                group.clone()
            } else if index == line_break {
                format!("\n{group}")
            } else {
                format!(" {group}")
            }
        })
        .collect()
}

/// 详情弹窗地址：4 字符一组、每行 4 组（16 字符）。
fn format_gram_address_lines(address: &str) -> String {
    let upper = address.trim().to_uppercase();
    if upper.is_empty() {
        return String::new();
    }
    let groups: Vec<String> = upper
        .chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|chunk| chunk.iter().collect())
        .collect();
    groups
        .chunks(4)
        .map(|line| line.join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_gram_fee(amount: i64) -> String {
    let absolute = (amount as i128).abs();
    let decimals = if absolute < TWO_DECIMAL_THRESHOLD {
        4
    } else {
        2
    };
    let (whole, fraction) = format_gram_value(absolute, decimals);
    format!("{whole}{fraction}")
}

/// Unix 秒 → \`YYYY/MM/DD HH:MM\`（Intl.DateTimeFormat 的常见输出）。
fn format_gram_date(timestamp: i64) -> String {
    if timestamp <= 0 {
        return String::new();
    }
    let secs = timestamp + 8 * 3600;
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}/{month:02}/{day:02} {:02}:{:02}",
        day_secs / 3600,
        (day_secs % 3600) / 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

// ── 绘制入口 ──────────────────────────────────────────────────

/// 服务消息分派入口：命中就绘制整条 TON 转账并返回 true。
pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::Service(svc) = &msg.content else {
        return false;
    };
    if svc.kind != "messageTonWalletTransfer" {
        return false;
    }
    draw_message(ui, msg, svc);
    true
}

fn draw_message(ui: &mut Ui, msg: &MessageView, svc: &ServiceMsg) {
    let data = parse(&svc.data);
    let ctx = chat_context(ui);
    let outgoing = msg.outgoing || data.amount < 0;
    let failed = msg.sending == SendingState::Failed;
    let status = status_of(data.amount, outgoing, failed);
    let peer = peer_raw_name(msg, &data, outgoing, &ctx);
    let shown_name = if peer.is_empty() {
        i18n::tr("WalletUnknownUser", "UNKNOWN USER")
    } else {
        peer.clone()
    };

    // 外层可用宽度不足 232 时整卡等比缩小。
    let available = ui.available_width().max(80.0);
    let scale = (available / SURFACE_W).clamp(0.55, 1.0);
    let surface_w = SURFACE_W * scale;
    let card_w = CARD_W * scale;
    let card_h = CARD_H * scale;
    let inset = CARD_INSET * scale;

    // 动作胶囊。
    let action = action_text(msg, &data, outgoing, peer.as_str());
    let action_font = FontId::proportional(12.0 * scale);
    let max_text_w = (surface_w - 24.0 * scale).max(40.0);
    let natural = ui
        .painter()
        .layout(
            action.clone(),
            action_font.clone(),
            theme::text_muted(),
            f32::INFINITY,
        )
        .size()
        .x;
    let text_w = natural.min(max_text_w);
    let galley = if natural <= max_text_w {
        ui.painter()
            .layout_no_wrap(action.clone(), action_font, theme::text_muted())
    } else {
        layout_job(
            ui,
            &action,
            action_font,
            theme::text_muted(),
            text_w,
            Align::Center,
        )
    };
    let pill_w = galley.size().x + 24.0 * scale;
    let pill_h = galley.size().y + 8.0 * scale;
    let (action_row, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), pill_h), Sense::hover());
    let pill = Rect::from_center_size(action_row.center(), Vec2::new(pill_w, pill_h));
    let painter = ui.painter();
    painter.rect_filled(pill, CornerRadius::same(255), theme::notice_surface());
    painter.galley(
        Pos2::new(
            pill.center().x - galley.size().x * 0.5,
            pill.center().y - galley.size().y * 0.5,
        ),
        galley,
        theme::text_muted(),
    );
    ui.add_space(4.0 * scale);

    // 外层 notice 卡面 + 卡片 + 备注。
    let has_comment = data.encrypted || !data.comment.trim().is_empty();
    let comment_galley = if has_comment {
        let text = if data.encrypted {
            i18n::tr("WalletEncryptedComment", "encrypted comment")
        } else {
            data.comment.trim().to_owned()
        };
        Some(layout_job(
            ui,
            &text,
            FontId::proportional(12.0 * scale),
            theme::text_muted(),
            (surface_w - 12.0 * scale).max(40.0),
            Align::Center,
        ))
    } else {
        None
    };
    let comment_h = comment_galley
        .as_ref()
        .map(|g| g.size().y + 6.0 * scale)
        .unwrap_or(0.0);
    let surface_h = card_h + inset * 2.0 + comment_h;
    let (surface_row, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), surface_h), Sense::hover());
    let surface = Rect::from_center_size(
        Pos2::new(surface_row.center().x, surface_row.top() + surface_h * 0.5),
        Vec2::new(surface_w, surface_h),
    );
    ui.painter()
        .rect_filled(surface, CornerRadius::same(16), theme::notice_surface());
    let card = Rect::from_min_size(
        Pos2::new(surface.left() + inset, surface.top() + inset),
        Vec2::new(card_w, card_h),
    );
    draw_card(
        ui,
        msg,
        &data,
        &ctx,
        status,
        outgoing,
        shown_name.as_str(),
        card,
        scale,
    );
    if let Some(galley) = comment_galley {
        let text_top = card.bottom() + 2.0 * scale;
        let pos = Pos2::new(
            surface.center().x - galley.size().x * 0.5,
            text_top + 2.0 * scale,
        );
        if data.encrypted {
            // 剧透：盖一块和气泡底色有对比的圆角遮罩（粒子遮罩）。
            let mask = Rect::from_min_size(
                Pos2::new(
                    surface.center().x - galley.size().x * 0.5 - 4.0,
                    pos.y - 1.0,
                ),
                galley.size() + Vec2::new(8.0, 2.0),
            );
            ui.painter().rect_filled(
                mask,
                CornerRadius::same(4),
                theme::blend(theme::card_bg(), theme::text_primary(), 0.16),
            );
        } else {
            ui.painter().galley(pos, galley, theme::text_muted());
        }
    }
}

fn action_text(msg: &MessageView, data: &TonData, outgoing: bool, peer: &str) -> String {
    let amount = amount_with_unit(data.amount);
    if outgoing {
        let template = i18n::tr("WalletActionSentGrams", "You sent un1 **{0}**");
        render_action_template(&template, peer, &amount)
    } else {
        let name = peer.trim();
        let name = if name.is_empty() {
            msg.sender.trim()
        } else {
            name
        };
        if name.is_empty() {
            let template = i18n::tr(
                "WalletActionReceivedGramsSomeone",
                "Someone sent you **{0}**",
            );
            template.replace("{0}", &amount).replace("**", "")
        } else {
            let template = i18n::tr("WalletActionReceivedGrams", "un1 sent you **{0}**");
            render_action_template(&template, name, &amount)
        }
    }
}

/// 没有名字时把 `un1` 整个去掉
/// 得到 出账群聊的「你发送了 {amount}」。
fn render_action_template(template: &str, name: &str, amount: &str) -> String {
    let text = template.replace("{0}", amount).replace("**", "");
    if name.trim().is_empty() {
        text.replace("un1 ", "").replace("un1", "")
    } else {
        text.replace("un1", name.trim())
    }
}

/// 出账时私聊用会话标题当对方；群聊 / 频道没有收款人姓名，返回空串。
fn peer_raw_name(msg: &MessageView, _data: &TonData, outgoing: bool, ctx: &ChatContext) -> String {
    if outgoing {
        if ctx.private {
            ctx.title.trim().to_owned()
        } else {
            String::new()
        }
    } else {
        msg.sender.trim().to_owned()
    }
}

// ── 卡片 ──────────────────────────────────────────────────────

fn draw_card(
    ui: &mut Ui,
    msg: &MessageView,
    data: &TonData,
    ctx: &ChatContext,
    status: Status,
    outgoing: bool,
    name: &str,
    card: Rect,
    scale: f32,
) {
    let anim = animated_background(ui, card, msg.id);
    let painter = ui.painter().with_clip_rect(card);
    paint_card_background(ui, &painter, card, CARD_RADIUS * scale, anim);
    paint_ribbon(ui, &painter, card, status, scale);

    // 金额：16pt 粗体、小数 0.75em、单位青色。
    let amount = format_gram_amount(data.amount, outgoing);
    let top = card.top() + 66.0 * scale;
    let line_h = 18.0 * scale;
    let whole_font = FontId::proportional(16.0 * scale);
    let frac_font = FontId::proportional(12.0 * scale);
    let whole = painter.layout_no_wrap(
        format!("{}{}", amount.sign, amount.whole),
        whole_font,
        CARD_TEXT,
    );
    let frac = painter.layout_no_wrap(amount.fraction.clone(), frac_font, CARD_TEXT);
    let unit = painter.layout_no_wrap(ticker(), FontId::proportional(16.0 * scale), CARD_CYAN);
    let gap = 0.28 * 16.0 * scale;
    let total = whole.size().x + frac.size().x + gap + unit.size().x;
    let mut x = card.center().x - total * 0.5;
    let base_y = top + (line_h - whole.size().y) * 0.5;
    paint_bold(&painter, Pos2::new(x, base_y), &whole);
    x += whole.size().x;
    painter.galley(
        Pos2::new(x, base_y + whole.size().y - frac.size().y),
        frac.clone(),
        CARD_TEXT,
    );
    x += frac.size().x + gap;
    painter.galley(
        Pos2::new(x, base_y + whole.size().y - unit.size().y),
        unit,
        CARD_CYAN,
    );

    // 名字：12pt 青色、居中、单行省略。
    let name_rect = Rect::from_min_size(
        Pos2::new(card.left() + 8.0 * scale, card.top() + 90.0 * scale),
        Vec2::new(card.width() - 16.0 * scale, 12.0 * scale),
    );
    let name_galley = ellipsis_job(
        ui,
        name,
        FontId::proportional(12.0 * scale),
        CARD_CYAN,
        name_rect.width(),
    );
    painter.galley(
        Pos2::new(
            name_rect.center().x - name_galley.size().x * 0.5,
            name_rect.top() + (name_rect.height() - name_galley.size().y) * 0.5,
        ),
        name_galley,
        CARD_CYAN,
    );

    // 地址：11pt 等宽、两行、底部 7。
    let address = format_gram_address(&data.address);
    let lines: Vec<&str> = address.lines().collect();
    let max_address_w = card.width() - 10.0 * scale;
    let mut address_size = 11.0 * scale;
    // 不同系统的等宽字体宽度差很多：先按 11pt 量最宽一行，超宽就整体等比缩小，
    // pre（地址绝不换行、也绝不越过卡面）。
    let mut widest = 0.0f32;
    for line in &lines {
        widest = widest.max(
            ui.painter()
                .layout_no_wrap(
                    line.to_string(),
                    FontId::monospace(address_size),
                    CARD_ADDRESS,
                )
                .size()
                .x,
        );
    }
    if widest > max_address_w && widest > 0.0 {
        address_size = (address_size * max_address_w / widest).max(7.0);
    }
    let address_font = FontId::monospace(address_size);
    let line_h = 16.0 * scale;
    let mut y = card.bottom() - 7.0 * scale - line_h * lines.len() as f32;
    for line in lines {
        let galley = painter.layout_no_wrap(line.to_owned(), address_font.clone(), CARD_ADDRESS);
        painter.galley(
            Pos2::new(card.center().x - galley.size().x * 0.5, y),
            galley,
            CARD_ADDRESS,
        );
        y += line_h;
    }

    // 56pt 实时钻石：按住 2.2× 放大。
    let stone = Rect::from_center_size(
        Pos2::new(
            card.center().x,
            card.top() + 6.0 * scale + STONE * scale * 0.5,
        ),
        Vec2::splat(STONE * scale),
    );

    // 卡面点击：打开详情。钻石是卡面的兄弟节点且盖在上面，按 / 拖石头不触发这里。
    let card_resp = ui.interact(
        card,
        egui::Id::unique(("ton-transfer-card", msg.id)),
        Sense::click(),
    );
    if card_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let on_stone = ui
        .input(|input| input.pointer.interact_pos())
        .is_some_and(|pos| stone.contains(pos));
    if card_resp.clicked() && !on_stone {
        open_detail(ui, msg, data, ctx, outgoing);
    }

    diamond_view::show_opts(
        ui,
        stone,
        card,
        diamond_view::Options {
            palette: 0,
            press_zoom: true,
            press_scale: 2.2,
            spin: true,
            id: egui::Id::unique(("ton-transfer-diamond", msg.id)),
            debug: false,
        },
    );

    let _ = theme::brand();
}

fn paint_bold(painter: &egui::Painter, pos: Pos2, galley: &std::sync::Arc<egui::Galley>) {
    painter.galley(pos + Vec2::new(0.4, 0.0), galley.clone(), CARD_TEXT);
    painter.galley(pos, galley.clone(), CARD_TEXT);
}

fn animated_background(ui: &Ui, card: Rect, id: i64) -> f32 {
    let target = ui
        .input(|input| input.pointer.hover_pos())
        .filter(|pointer| card.contains(*pointer))
        .map(|pointer| {
            let offset = ((pointer.x - card.center().x) / (card.width() * 0.5)).clamp(-1.0, 1.0);
            offset * 8.0_f32.to_radians()
        })
        .unwrap_or(0.0);
    // 卡面扫光 140ms ease-out；egui 的动画值同样按秒插值。
    ui.ctx()
        .animate_value_with_time(egui::Id::unique(("ton-card-sheen", id)), target, 0.14)
}

fn paint_card_background(ui: &Ui, painter: &egui::Painter, card: Rect, radius: f32, angle: f32) {
    let texture = card_texture(ui.ctx());
    let mut mesh = egui::Mesh::default();
    mesh.texture_id = texture.id();
    let center = card.center();
    let mut add = |pos: Pos2, uv: Pos2| {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv,
            color: Color32::WHITE,
        });
    };
    add(center, Pos2::new(0.5, 0.5));
    let points = rounded_rect_points(card, radius, 6);
    for point in &points {
        let mut d = Vec2::new(
            (point.x - center.x) / (card.width() * 1.22),
            (point.y - center.y) / (card.height() * 1.22),
        );
        let (sin, cos) = (-angle).sin_cos();
        d = Vec2::new(d.x * cos - d.y * sin, d.x * sin + d.y * cos);
        add(*point, Pos2::new(0.5 + d.x, 0.5 + d.y));
    }
    for index in 0..points.len() {
        let next = (index + 1) % points.len();
        mesh.indices.push(0);
        mesh.indices.push(index as u32 + 1);
        mesh.indices.push(next as u32 + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// 圆角矩形边界点（顺时针，从右上角开始）。
fn rounded_rect_points(rect: Rect, radius: f32, steps: usize) -> Vec<Pos2> {
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let corners = [
        (
            Pos2::new(rect.right() - r, rect.top() + r),
            -std::f32::consts::FRAC_PI_2,
        ),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (
            Pos2::new(rect.left() + r, rect.bottom() - r),
            std::f32::consts::FRAC_PI_2,
        ),
        (
            Pos2::new(rect.left() + r, rect.top() + r),
            std::f32::consts::PI,
        ),
    ];
    let mut points = Vec::with_capacity(4 * (steps + 1));
    for (center, start) in corners {
        for i in 0..=steps {
            let angle = start + std::f32::consts::FRAC_PI_2 * i as f32 / steps as f32;
            points.push(Pos2::new(
                center.x + angle.cos() * r,
                center.y + angle.sin() * r,
            ));
        }
    }
    points
}

// ── 卡面光场底图 ──────────────────────────────────────────────

thread_local! {
    static CARD_TEXTURE: RefCell<Option<TextureHandle>> = const { RefCell::new(None) };
    static RIBBONS: RefCell<Option<[(u8, TextureHandle); 3]>> = const { RefCell::new(None) };
}

fn card_texture(ctx: &egui::Context) -> TextureHandle {
    CARD_TEXTURE.with(|slot| {
        if let Some(texture) = slot.borrow().as_ref() {
            return texture.clone();
        }
        // 按卡片的 2× 像素生成（440×296），再 1:1 铺满卡片。
        let width = 440usize;
        let height = 296usize;
        let mut rgba = vec![0u8; width * height * 4];
        for y in 0..height {
            let py = 1.0 - (2.0 * (y as f32 + 0.5)) / height as f32;
            for x in 0..width {
                let px = (2.0 * (x as f32 + 0.5)) / width as f32 - 1.0;
                let raw = sample_lightness(px, py);
                let lightness = FIELD_MIDPOINT + (raw - FIELD_MIDPOINT);
                let green = (lightness - GREEN_OFFSET) / GREEN_SCALE;
                let red = RED_SLOPE * green + RED_OFFSET;
                let ramp = ((green - 107.0) / 56.0).clamp(0.0, 1.0);
                let blue = BLUE_BASE + ramp * BLUE_SPAN;
                let dither = (BAYER_4[(y & 3) * 4 + (x & 3)] as f32 / 16.0 - 0.5) * 0.9;
                let offset = (y * width + x) * 4;
                rgba[offset] = (red + dither).clamp(0.0, 255.0) as u8;
                rgba[offset + 1] = (green + dither).clamp(0.0, 255.0) as u8;
                rgba[offset + 2] = blue.clamp(0.0, 255.0) as u8;
                rgba[offset + 3] = 255;
            }
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
        let texture = ctx.load_texture("ton_transfer_card_bg", image, egui::TextureOptions::LINEAR);
        *slot.borrow_mut() = Some(texture.clone());
        texture
    })
}

fn sample_lightness(x: f32, y: f32) -> f32 {
    let mut tx = [0.0f32; 9];
    let mut ty = [0.0f32; 9];
    tx[0] = 1.0;
    tx[1] = x;
    ty[0] = 1.0;
    ty[1] = y;
    for n in 2..9 {
        tx[n] = 2.0 * x * tx[n - 1] - tx[n - 2];
        ty[n] = 2.0 * y * ty[n - 1] - ty[n - 2];
    }
    let mut value = 0.0;
    for m in 0..9 {
        for n in 0..9 {
            value += CARD_COEFFICIENTS[m * 9 + n] * tx[m] * ty[n];
        }
    }
    value
}

// ── 缎带 ──────────────────────────────────────────────────────

/// 降级用：1×1 全透明图像，贴到哪都看不见，但让失败路径也有合法返回值。
fn transparent_image() -> egui::ColorImage {
    egui::ColorImage::from_rgba_premultiplied([1, 1], &[0, 0, 0, 0])
}

fn ribbon_texture(ctx: &egui::Context, status: Status) -> Option<TextureHandle> {
    let index = match status {
        Status::Received => 0,
        Status::Sent => 1,
        Status::Failed => 2,
    };
    RIBBONS.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            // 降级：某一段缎带解不出来就缓存 1×1 透明贴图占位（卡片不画缎带），
            // 整组照常写进缓存，避免逐帧重试刷日志。
            let mut list = Vec::with_capacity(3);
            for status in [Status::Received, Status::Sent, Status::Failed] {
                let texture = build_ribbon_texture(ctx, status).unwrap_or_else(|| {
                    ctx.load_texture(
                        format!("ton_ribbon_{}_fallback", status_color_index(status)),
                        transparent_image(),
                        egui::TextureOptions::LINEAR,
                    )
                });
                list.push((status_color_index(status), texture));
            }
            // 上面循环固定 push 三次；用 if let 取而不是索引，避免越界假设。
            if let [first, second, third] = list.as_slice() {
                *slot = Some([first.clone(), second.clone(), third.clone()]);
            }
        }
        // 上面分支已把三段都填好（失败段用透明贴图占位）；万一仍取不到就跳过缎带（H12）。
        slot.as_ref()
            .and_then(|list| list.get(index))
            .map(|(_, texture)| texture.clone())
    })
}

fn status_color_index(status: Status) -> u8 {
    match status {
        Status::Received => 0,
        Status::Sent => 1,
        Status::Failed => 2,
    }
}

/// 缎带贴图：失败返回 None（调用方 `ribbon_texture` 会跳过缎带，一段缎带缺失不影响卡片其它内容）。
fn build_ribbon_texture(ctx: &egui::Context, status: Status) -> Option<TextureHandle> {
    let color = status.ribbon();
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 48 48"><path d="{RIBBON_PATH}" fill="#{:02x}{:02x}{:02x}"/></svg>"##,
        color.r(),
        color.g(),
        color.b()
    );
    // 降级：内置 path 拼出的 SVG 解析失败就返回 None，卡片不画缎带（不 panic）。
    let tree = match resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default())
    {
        Ok(tree) => tree,
        Err(error) => {
            eprintln!("[ton-transfer] TON 缎带 SVG 解析失败，跳过缎带：{error}");
            return None;
        }
    };
    // 降级：贴图分配失败（内存不足）返回 None，卡片不画缎带。
    let mut pixmap = match resvg::tiny_skia::Pixmap::new(96, 96) {
        Some(pixmap) => pixmap,
        None => {
            eprintln!("[ton-transfer] TON 缎带贴图分配失败，跳过缎带");
            return None;
        }
    };
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(2.0, 2.0),
        &mut pixmap.as_mut(),
    );
    let mut data = pixmap.data().to_vec();
    // 卡面右上角 16pt 圆角会把缎带外角裁掉。
    for y in 0..96usize {
        for x in 0..96usize {
            let lx = (x as f32 + 0.5) / 2.0;
            let ly = (y as f32 + 0.5) / 2.0;
            if lx > 32.0 && ly < 16.0 {
                let dx = lx - 32.0;
                let dy = ly - 16.0;
                if dx * dx + dy * dy > 16.0 * 16.0 {
                    data[(y * 96 + x) * 4 + 3] = 0;
                }
            }
        }
    }
    let image = egui::ColorImage::from_rgba_premultiplied([96, 96], &data);
    Some(ctx.load_texture(
        format!("ton_ribbon_{}", status_color_index(status)),
        image,
        egui::TextureOptions::LINEAR,
    ))
}

fn paint_ribbon(ui: &Ui, painter: &egui::Painter, card: Rect, status: Status, scale: f32) {
    let Some(texture) = ribbon_texture(ui.ctx(), status) else {
        return;
    };
    let ribbon = Rect::from_min_size(
        Pos2::new(card.right() - 48.0 * scale, card.top()),
        Vec2::splat(48.0 * scale),
    );
    painter.image(
        texture.id(),
        ribbon,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );

    let (key, own) = status.tag_key();
    let label = i18n::tr(key, own);
    let width = label
        .chars()
        .map(|ch| if (ch as u32) > 0x2e80 { 1.0 } else { 0.56 })
        .sum::<f32>();
    let font_size = if width <= 0.0 {
        9.0
    } else {
        ((40.0 / width) * 0.98).min(9.0)
    } * scale;
    let galley = painter.layout_no_wrap(label, FontId::proportional(font_size), Color32::WHITE);
    // text x=30 y=18 rotate(45 30 18)，text-anchor=middle / 垂直居中。
    let target = Pos2::new(ribbon.left() + 30.0 * scale, ribbon.top() + 18.0 * scale);
    let half = galley.size() * 0.5;
    let (sin, cos) = std::f32::consts::FRAC_PI_4.sin_cos();
    let rotated = Vec2::new(half.x * cos - half.y * sin, half.x * sin + half.y * cos);
    let pos = target - rotated;
    painter.add(
        egui::epaint::TextShape::new(pos, galley, Color32::WHITE)
            .with_angle(std::f32::consts::FRAC_PI_4),
    );
}

// ── 交易详情弹窗 ──────────────────────────────────────────────

#[derive(Clone, Default)]
struct TxInfo {
    date: i64,
    fee_amount: i64,
    gasless: bool,
}

#[derive(Clone)]
struct Party {
    name: String,
    photo: Option<AvatarPhoto>,
    accent: u8,
}

#[derive(Clone)]
struct DetailState {
    amount: i64,
    address: String,
    comment: String,
    encrypted: bool,
    transaction_id: String,
    date: i64,
    outgoing: bool,
    party: Option<Party>,
    copied_until: f64,
    requested: bool,
    /// 打开时刻：同一帧的 backdrop click 不能立刻把弹窗关掉。
    opened_at: f64,
}

thread_local! {
    static DETAIL: RefCell<Option<DetailState>> = const { RefCell::new(None) };
    static TRANSACTIONS: RefCell<std::collections::HashMap<String, TxInfo>> =
        RefCell::new(std::collections::HashMap::new());
    static TRANSACTION_ERRORS: RefCell<std::collections::HashMap<String, String>> =
        RefCell::new(std::collections::HashMap::new());
}

/// App 收到 getTonWalletTransaction 回包后写入弹窗数据。
pub fn set_transaction(transaction_id: &str, value: &Value) {
    let kind = value
        .pointer("/type/@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tx = TxInfo {
        date: int_at(value, "date").unwrap_or(0),
        fee_amount: int_at(value, "fee_amount").unwrap_or(0),
        gasless: kind == "tonWalletTransactionTypeTransfer"
            && value
                .pointer("/type/is_gasless")
                .and_then(Value::as_bool)
                .unwrap_or(false),
    };
    TRANSACTIONS.with(|map| {
        map.borrow_mut().insert(transaction_id.to_owned(), tx);
    });
    TRANSACTION_ERRORS.with(|map| {
        map.borrow_mut().remove(transaction_id);
    });
}

/// App 收到错误回包后写入原始错误消息（直接把它当费用文案）。
pub fn set_transaction_error(transaction_id: &str, message: &str) {
    let message = message.trim().to_owned();
    if !message.is_empty() {
        TRANSACTION_ERRORS.with(|map| {
            map.borrow_mut().insert(transaction_id.to_owned(), message);
        });
    }
}

fn open_detail(ui: &Ui, msg: &MessageView, data: &TonData, ctx: &ChatContext, outgoing: bool) {
    let party = if outgoing {
        if ctx.private {
            Some(Party {
                name: ctx.title.clone(),
                photo: ctx.photo.clone(),
                accent: ctx.accent,
            })
        } else {
            None
        }
    } else {
        Some(Party {
            name: msg.sender.clone(),
            photo: msg.sender_photo.clone(),
            accent: msg.accent,
        })
    };
    let requested = !data.transaction_id.is_empty();
    DETAIL.with(|slot| {
        *slot.borrow_mut() = Some(DetailState {
            amount: data.amount,
            address: data.address.clone(),
            comment: data.comment.clone(),
            encrypted: data.encrypted,
            transaction_id: data.transaction_id.clone(),
            date: msg.date,
            outgoing,
            party,
            copied_until: 0.0,
            requested,
            opened_at: ui.input(|input| input.time),
        });
    });
    if requested {
        super::emit_message_event(
            ui.ctx(),
            super::MessageUiEvent::TonTransferTransaction {
                transaction_id: data.transaction_id.clone(),
            },
        );
    }
}

/// Android 系统返回键：TON 转账详情弹窗是否打开。
pub fn detail_dialog_open() -> bool {
    DETAIL.with(|slot| slot.borrow().is_some())
}

/// 收起 TON 转账详情弹窗；返回之前是否打开。
pub fn close_detail_dialog() -> bool {
    DETAIL.with(|slot| slot.borrow_mut().take().is_some())
}

/// 每帧在消息列表之后调用：渲染交易详情弹窗（有打开状态才画）。
pub fn draw_dialog(ctx: &egui::Context) {
    let Some(mut state) = DETAIL.with(|slot| slot.borrow().clone()) else {
        return;
    };
    let now = ctx.input(|input| input.time);
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("ton_transfer_detail_modal"))
        .frame(detail_frame())
        .show(ctx, |ui| {
            ui.set_width(400.0);
            let screen = ctx.viewport_rect();
            let body_max = (screen.height() * 0.9 - 56.0).max(160.0);
            let transaction = if state.transaction_id.is_empty() {
                None
            } else {
                TRANSACTIONS.with(|map| map.borrow().get(&state.transaction_id).cloned())
            };
            let error = if state.transaction_id.is_empty() {
                String::new()
            } else {
                TRANSACTION_ERRORS.with(|map| {
                    map.borrow()
                        .get(&state.transaction_id)
                        .cloned()
                        .unwrap_or_default()
                })
            };
            let loading = state.requested && transaction.is_none() && error.is_empty();
            let mut copy_clicked = false;
            crate::ui::components::touch_scroll::prepare(ui, "ton_transfer_detail_body");
            crate::ui::components::touch_scroll::vertical("ton_transfer_detail_body")
                .max_height(body_max)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(20, 20))
                        .show(ui, |ui| {
                            ui.add_space(4.0);
                            detail_body(
                                ui,
                                &mut state,
                                transaction.as_ref(),
                                loading,
                                error.as_str(),
                                now,
                                &mut copy_clicked,
                            );
                        });
                });

            // 底部固定按钮条。
            let width = ui.available_width();
            let (footer, _) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::hover());
            ui.painter().rect_filled(
                Rect::from_min_size(
                    Pos2::new(footer.left(), footer.top()),
                    Vec2::new(width, 1.0),
                ),
                0.0,
                theme::divider(),
            );
            if theme::is_dark() {
                ui.painter().rect_filled(
                    footer,
                    CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: 16,
                        se: 16,
                    },
                    Color32::from_black_alpha(38),
                );
            } else {
                ui.painter().rect_filled(
                    footer,
                    CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: 16,
                        se: 16,
                    },
                    Color32::from_rgb(0xf9, 0xfa, 0xfb),
                );
            }
            let button = Rect::from_min_size(
                Pos2::new(footer.left() + 20.0, footer.top() + 12.0),
                Vec2::new((width - 40.0).max(60.0), 32.0),
            );
            let resp = ui.interact(
                button,
                egui::Id::unique("ton_transfer_detail_ok"),
                Sense::click(),
            );
            ui.painter().rect_filled(
                button,
                CornerRadius::same(8),
                if resp.hovered() {
                    Color32::from_rgb(0x27, 0x8c, 0xc0)
                } else {
                    DETAIL_BUTTON
                },
            );
            let label = i18n::tr("OK", "OK");
            let galley =
                ui.painter()
                    .layout_no_wrap(label, FontId::proportional(14.0), Color32::WHITE);
            ui.painter().galley(
                Pos2::new(
                    button.center().x - galley.size().x * 0.5,
                    button.center().y - galley.size().y * 0.5,
                ),
                galley,
                Color32::WHITE,
            );
            if resp.clicked() {
                close = true;
            }

            // 右上角关闭按钮（固定，不随内容滚动）。
            let panel = ui.min_rect();
            let close_rect = Rect::from_center_size(
                Pos2::new(panel.right() - 10.0 - 14.0, panel.top() + 10.0 + 14.0),
                Vec2::splat(28.0),
            );
            let close_resp = ui.interact(
                close_rect,
                egui::Id::unique("ton_transfer_detail_close"),
                Sense::click(),
            );
            if close_resp.hovered() {
                ui.painter()
                    .circle_filled(close_rect.center(), 14.0, theme::list_hover());
            }
            icons::paint(
                ui,
                Icon::Close,
                Rect::from_center_size(close_rect.center(), Vec2::splat(18.0)),
                theme::text_muted(),
            );
            if close_resp.clicked() {
                close = true;
            }

            if copy_clicked {
                state.copied_until = now + 1.5;
            }
            if state.copied_until > now {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        });
    // 打开当帧的鼠标释放会落在外层遮罩上，不能当成「点外面关闭」。
    let backdrop_close = modal.should_close() && now - state.opened_at > 0.1;
    if close || backdrop_close {
        DETAIL.with(|slot| *slot.borrow_mut() = None);
    } else {
        DETAIL.with(|slot| *slot.borrow_mut() = Some(state));
    }
}

fn detail_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::card_bg())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(16)
        .inner_margin(egui::Margin::same(0))
        .shadow(theme::glass_shadow())
}

fn detail_body(
    ui: &mut Ui,
    state: &mut DetailState,
    transaction: Option<&TxInfo>,
    loading: bool,
    error: &str,
    now: f64,
    copy_clicked: &mut bool,
) {
    let width = 360.0;
    // 钻石区：112pt，钻石 104pt，只可拖拽、不放大（详情弹窗）。
    let (stone_row, _) = ui.allocate_exact_size(Vec2::new(width, 112.0), Sense::hover());
    let stone = Rect::from_center_size(stone_row.center(), Vec2::splat(104.0));
    diamond_view::show_opts(
        ui,
        stone,
        stone_row,
        diamond_view::Options {
            palette: 0,
            press_zoom: false,
            press_scale: 1.0,
            spin: true,
            id: egui::Id::unique("ton_transfer_detail_diamond"),
            debug: false,
        },
    );

    // 金额：18pt 半粗，入账绿色 / 出账正文色，单位 14pt 中性灰。
    let outgoing = state.outgoing || state.amount < 0;
    let tone = if outgoing {
        theme::text_primary()
    } else {
        Color32::from_rgb(0x05, 0x96, 0x69)
    };
    let amount = format_gram_amount(state.amount, state.outgoing);
    let whole = ui.painter().layout_no_wrap(
        format!("{}{}", amount.sign, amount.whole),
        FontId::proportional(18.0),
        tone,
    );
    let frac =
        ui.painter()
            .layout_no_wrap(amount.fraction.clone(), FontId::proportional(13.5), tone);
    let unit =
        ui.painter()
            .layout_no_wrap(ticker(), FontId::proportional(14.0), theme::text_muted());
    let gap = 4.0;
    let total = whole.size().x + frac.size().x + gap + unit.size().x;
    let (amount_row, _) =
        ui.allocate_exact_size(Vec2::new(width, whole.size().y.max(22.0)), Sense::hover());
    let mut x = amount_row.center().x - total * 0.5;
    let base = amount_row.top() + (amount_row.height() - whole.size().y) * 0.5;
    paint_bold_color(ui.painter(), Pos2::new(x, base), &whole, tone);
    x += whole.size().x;
    ui.painter().galley(
        Pos2::new(x, base + whole.size().y - frac.size().y),
        frac.clone(),
        tone,
    );
    x += frac.size().x + gap;
    ui.painter().galley(
        Pos2::new(x, base + whole.size().y - unit.size().y),
        unit,
        theme::text_muted(),
    );

    let has_comment = state.encrypted || !state.comment.trim().is_empty();
    if has_comment {
        ui.add_space(12.0);
        let text = if state.encrypted {
            i18n::tr("WalletEncryptedComment", "encrypted comment")
        } else {
            state.comment.trim().to_owned()
        };
        let galley = layout_job(
            ui,
            &text,
            FontId::proportional(14.0),
            theme::text_primary(),
            width - 24.0,
            Align::Center,
        );
        let box_h = galley.size().y + 16.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, box_h), Sense::hover());
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(12),
            if theme::is_dark() {
                theme::blend(theme::card_bg(), theme::text_primary(), 0.10)
            } else {
                Color32::from_rgb(0xf3, 0xf4, 0xf6)
            },
        );
        if state.encrypted {
            let mask = Rect::from_center_size(rect.center(), galley.size() + Vec2::new(16.0, 6.0));
            ui.painter().rect_filled(
                mask,
                CornerRadius::same(4),
                theme::blend(theme::card_bg(), theme::text_primary(), 0.16),
            );
        } else {
            ui.painter().galley(
                Pos2::new(
                    rect.center().x - galley.size().x * 0.5,
                    rect.center().y - galley.size().y * 0.5,
                ),
                galley,
                theme::text_primary(),
            );
        }
    }

    ui.add_space(12.0);
    detail_table(ui, state, transaction, loading, error, now, copy_clicked);
}

fn paint_bold_color(
    painter: &egui::Painter,
    pos: Pos2,
    galley: &std::sync::Arc<egui::Galley>,
    color: Color32,
) {
    painter.galley(pos + Vec2::new(0.35, 0.0), galley.clone(), color);
    painter.galley(pos, galley.clone(), color);
}

fn detail_table(
    ui: &mut Ui,
    state: &mut DetailState,
    transaction: Option<&TxInfo>,
    loading: bool,
    error: &str,
    now: f64,
    copy_clicked: &mut bool,
) {
    let width = 360.0;
    let label_w = 72.0;
    let party_h = if state.party.is_some() { 40.0 } else { 0.0 };
    let address_lines = format_gram_address_lines(&state.address)
        .lines()
        .count()
        .max(1) as f32;
    let address_h = (address_lines * 16.0 + 12.0).max(40.0);
    let fee_h = 40.0;
    let date_h = 40.0;
    let table_h = party_h + address_h + fee_h + date_h;
    let (table, _) = ui.allocate_exact_size(Vec2::new(width, table_h), Sense::hover());
    let painter = ui.painter().with_clip_rect(table);
    painter.rect_filled(table, CornerRadius::same(8), theme::card_bg());
    painter.rect_stroke(
        table,
        CornerRadius::same(8),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let label_bg = if theme::is_dark() {
        theme::blend(theme::card_bg(), theme::text_primary(), 0.06)
    } else {
        Color32::from_rgb(0xf9, 0xfa, 0xfb)
    };
    let mut y = table.top();
    let row = |painter: &egui::Painter, y: f32, h: f32| {
        let rect = Rect::from_min_size(Pos2::new(table.left(), y), Vec2::new(width, h));
        painter.rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(label_w, h)),
            0.0,
            label_bg,
        );
        if y > table.top() {
            painter.rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(width, 1.0)),
                0.0,
                theme::divider(),
            );
        }
        rect
    };
    let label = |painter: &egui::Painter, rect: Rect, text: &str| {
        let galley = painter.layout_no_wrap(
            text.to_owned(),
            FontId::proportional(13.0),
            theme::text_muted(),
        );
        painter.galley(
            Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y * 0.5),
            galley,
            theme::text_muted(),
        );
    };

    if let Some(party) = &state.party {
        let rect = row(&painter, y, party_h);
        let label_text = if state.outgoing {
            i18n::tr("WalletRecipient", "Recipient")
        } else {
            i18n::tr("WalletSender", "Sender")
        };
        label(&painter, rect, &label_text);
        let value_x = rect.left() + label_w + 10.0;
        let avatar_rect = Rect::from_center_size(
            Pos2::new(value_x + 12.0, rect.center().y),
            Vec2::splat(24.0),
        );
        avatars::paint_account(
            ui,
            avatar_rect,
            party.name.as_str(),
            party.accent,
            party.photo.as_ref(),
            crate::ui::components::avatars::is_deleted_account_name(&party.name),
            100,
            false,
            crate::tdlib::queue::Priority::Normal,
        );
        let galley = painter.layout(
            party.name.clone(),
            FontId::proportional(13.0),
            link_color(),
            width - label_w - 54.0,
        );
        painter.galley(
            Pos2::new(
                avatar_rect.right() + 6.0,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            link_color(),
        );
        y += party_h;
    }

    // 地址行：整行可点复制，悬停高亮 + 右侧复制 / 对勾图标。
    let address_rect = row(&painter, y, address_h);
    label(
        &painter,
        address_rect,
        &i18n::tr("WalletAddress", "Address"),
    );
    let address_resp = ui.interact(
        address_rect,
        egui::Id::unique("ton_transfer_detail_address"),
        Sense::click(),
    );
    if address_resp.hovered() {
        painter.rect_filled(
            address_rect,
            0.0,
            theme::blend(theme::card_bg(), theme::text_primary(), 0.05),
        );
    }
    let address_text = format_gram_address_lines(&state.address);
    let address_text = if address_text.is_empty() {
        "—".to_owned()
    } else {
        address_text
    };
    let mut line_y = address_rect.top() + 6.0;
    for line in address_text.lines() {
        let galley = painter.layout_no_wrap(
            line.to_owned(),
            FontId::monospace(12.0),
            theme::text_primary(),
        );
        painter.galley(
            Pos2::new(address_rect.left() + label_w + 10.0, line_y),
            galley,
            theme::text_primary(),
        );
        line_y += 16.0;
    }
    let copied = state.copied_until > now;
    let icon_rect = Rect::from_center_size(
        Pos2::new(address_rect.right() - 14.0, address_rect.center().y),
        Vec2::splat(14.0),
    );
    if copied {
        icons::paint(
            ui,
            Icon::Check,
            icon_rect,
            Color32::from_rgb(0x10, 0xb9, 0x81),
        );
    } else if address_resp.hovered() {
        icons::paint(ui, Icon::Copy, icon_rect, theme::text_muted());
    }
    if address_resp.clicked() && !state.address.trim().is_empty() {
        ui.ctx().copy_text(state.address.trim().to_owned());
        toast::success(i18n::tr(
            "WalletAddressCopied",
            "Wallet address copied to clipboard",
        ));
        *copy_clicked = true;
    }
    y += address_h;

    // 手续费：gasless 显示「免费」并带 ? 说明；查询中显示骨架。
    let fee_rect = row(&painter, y, fee_h);
    label(&painter, fee_rect, &i18n::tr("WalletFee", "Fee"));
    let fee_text = if loading {
        String::new()
    } else if let Some(tx) = transaction {
        if tx.gasless {
            i18n::tr("WalletFeePaidByTelegram", "Free (paid by Telegram)")
        } else {
            format!("{} {}", format_gram_fee(tx.fee_amount), ticker())
        }
    } else if !error.is_empty() {
        error.to_owned()
    } else if !state.transaction_id.is_empty() {
        i18n::tr("WalletUnknown", "Unknown")
    } else {
        "—".to_owned()
    };
    let value_x = fee_rect.left() + label_w + 10.0;
    if loading {
        let skeleton = Rect::from_min_size(
            Pos2::new(value_x, fee_rect.center().y - 6.0),
            Vec2::new(64.0, 12.0),
        );
        painter.rect_filled(
            skeleton,
            CornerRadius::same(6),
            theme::blend(theme::card_bg(), theme::text_primary(), 0.12),
        );
    } else {
        let galley = painter.layout(
            fee_text,
            FontId::proportional(13.0),
            theme::text_primary(),
            width - label_w - 40.0,
        );
        painter.galley(
            Pos2::new(value_x, fee_rect.center().y - galley.size().y * 0.5),
            galley.clone(),
            theme::text_primary(),
        );
        if transaction.is_some_and(|tx| tx.gasless) {
            let help = Rect::from_center_size(
                Pos2::new(value_x + galley.size().x + 14.0, fee_rect.center().y),
                Vec2::splat(16.0),
            );
            let hint = i18n::tr(
                "WalletNoFeesInfo",
                "The first 5 transfers each day are free. The rest cost almost nothing.",
            );
            let resp = ui.interact(
                help,
                egui::Id::unique("ton_transfer_detail_fee_help"),
                Sense::hover(),
            );
            painter.circle_filled(help.center(), 8.0, theme::brand());
            let q =
                painter.layout_no_wrap("?".to_owned(), FontId::proportional(10.0), Color32::WHITE);
            painter.galley(
                Pos2::new(
                    help.center().x - q.size().x * 0.5,
                    help.center().y - q.size().y * 0.5,
                ),
                q,
                Color32::WHITE,
            );
            let _ = resp.on_hover_text(hint);
        }
    }
    y += fee_h;

    // 日期：交易还没完成时用消息时间兜底。
    let date_rect = row(&painter, y, date_h);
    label(&painter, date_rect, &i18n::tr("WalletDate", "Date"));
    // 有交易就用 tx.date（即使 0 → 空串），没有交易才用消息时间。
    let date_timestamp = transaction.map(|tx| tx.date as i64).unwrap_or(state.date);
    let date_value = format_gram_date(date_timestamp);
    let galley = painter.layout_no_wrap(
        if date_value.is_empty() {
            "—".to_owned()
        } else {
            date_value
        },
        FontId::proportional(13.0),
        theme::text_primary(),
    );
    painter.galley(
        Pos2::new(
            date_rect.left() + label_w + 10.0,
            date_rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        theme::text_primary(),
    );
}

fn link_color() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x38, 0xbd, 0xf8)
    } else {
        Color32::from_rgb(0x16, 0x8a, 0xcd)
    }
}

fn layout_job(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
    align: Align,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.halign = align;
    ui.painter().layout_job(job)
}

/// 单行省略：超过卡面宽度时用「…」收尾。
fn ellipsis_job(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.halign = Align::Center;
    job.wrap.max_rows = 1;
    job.wrap.overflow_character = Some('…');
    ui.painter().layout_job(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gram_amount_matches_web_rules() {
        // 0.15 → 0.15（不足 0.01 才用 4 位小数；这里正好两位）
        let amount = format_gram_amount(150_000_000, false);
        assert_eq!(amount.sign, "+");
        assert_eq!(amount.whole, "0");
        assert_eq!(amount.fraction, ".15");
        // 2.5 → 2.5（末尾零去掉）
        let amount = format_gram_amount(2_500_000_000, false);
        assert_eq!(amount.whole, "2");
        assert_eq!(amount.fraction, ".5");
        // 出账带 en dash（不是 ASCII 减号）
        let amount = format_gram_amount(-150_000_000, true);
        assert_eq!(amount.sign, "\u{2013}");
        // 0.0055 → 四位小数
        let amount = format_gram_amount(5_500_000, false);
        assert_eq!(amount.fraction, ".0055");
        // 1 Gram → 无小数
        let amount = format_gram_amount(1_000_000_000, false);
        assert_eq!((amount.whole.as_str(), amount.fraction.as_str()), ("1", ""));
    }

    #[test]
    fn gram_address_splits_like_web() {
        let address = "UQBxDEMO0000000000000000000000000000000000000000";
        let rendered = format_gram_address(address);
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "UQBX DEMO 0000 0000 0000 0000");
        assert_eq!(lines[1], "0000 0000 0000 0000 0000 0000");

        let rendered = format_gram_address_lines(address);
        let detail: Vec<&str> = rendered.lines().collect();
        assert_eq!(detail.len(), 3);
        assert_eq!(detail[0], "UQBX DEMO 0000 0000");
        assert_eq!(detail[2], "0000 0000 0000 0000");
    }

    #[test]
    fn gram_fee_uses_absolute_and_trims() {
        assert_eq!(format_gram_fee(5_500_000), "0.0055");
        assert_eq!(format_gram_fee(-5_500_000), "0.0055");
        assert_eq!(format_gram_fee(2_500_000_000), "2.5");
    }

    #[test]
    fn gram_date_uses_local_clock() {
        // 2024-01-01 19:04 UTC = 2024-01-02 03:04 UTC+8
        assert_eq!(format_gram_date(1_704_135_840), "2024/01/02 03:04");
    }

    #[test]
    fn status_prefers_failed_then_outgoing() {
        assert_eq!(status_of(-1, false, true), Status::Failed);
        assert_eq!(status_of(1, true, false), Status::Sent);
        assert_eq!(status_of(-1, false, false), Status::Sent);
        assert_eq!(status_of(1, false, false), Status::Received);
    }

    #[test]
    fn action_template_uses_unigram_placeholders() {
        let sent = "You sent un1 **{0}**";
        assert_eq!(
            render_action_template(sent, "Alice", "0.15 GRAM"),
            "You sent Alice 0.15 GRAM"
        );
        assert_eq!(
            render_action_template(sent, "", "0.15 GRAM"),
            "You sent 0.15 GRAM"
        );
        let received = "un1 sent you **{0}**";
        assert_eq!(
            render_action_template(received, "Alice", "2.5 GRAM"),
            "Alice sent you 2.5 GRAM"
        );
        assert_eq!(ticker(), "GRAM");
    }

    #[test]
    fn card_background_centre_is_dark_blue() {
        // 系数在中心（x=y=0）的和决定卡面基色：蓝通道接近 255、红通道很低。
        let lightness = sample_lightness(0.0, 0.0);
        let green = (lightness - GREEN_OFFSET) / GREEN_SCALE;
        let red = RED_SLOPE * green + RED_OFFSET;
        assert!(green > 100.0, "green={green}");
        assert!(red < green, "red={red} green={green}");
    }
}
