//! 资料页卡片：音乐卡 / 已保存卡片 / Gram 钱包大卡 / 个人频道卡 / 社区入口卡。

use super::paint::{
    card_border, card_glass, cover_placeholder_bg, ellipsis_line, galley_w, glass_card_hover,
    paint_text,
};
use super::state::{ProfileOutcome, ProfileUiAction, ProfileUiState};
use crate::store::profile::{ProfileData, ProfileKind};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::telegram_symbols::{self, Symbol};
use crate::ui::components::widgets;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

// ── 资料音乐卡（用户模式）──────────────────────────────────

/// 保存音乐卡高度：56pt 封面 + 上下各 12pt 内边距。
const MUSIC_CARD_H: f32 = 80.0;
/// 保存音乐卡与同排钱包卡共用的外层圆角。
const SAVED_CARD_RADIUS: f32 = 20.0;
/// 保存音乐卡内部封面边长与圆角。
const MUSIC_COVER: f32 = 56.0;
const MUSIC_COVER_RADIUS: u8 = 12;
const MUSIC_COVER_RADIUS_PCT: u8 = 43;
/// 保存音乐卡四周内边距。
const MUSIC_CARD_PAD: f32 = 12.0;

pub(super) fn saved_cards(
    ui: &mut Ui,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] saved_cards");
    }
    if !data.is_user_mode() || (data.saved_music.is_none() && data.wallet.is_none()) {
        return;
    }
    let has_music = data.saved_music.is_some();
    let has_wallet = data.wallet.is_some();
    // 第二部分外层 `<div class="px-4">`：标题与两张卡都左右内缩 16。
    let full_w = ui.available_width();
    let side = if full_w >= 220.0 { 16.0 } else { 0.0 };
    if has_music {
        let (label, _) = ui.allocate_exact_size(Vec2::new(full_w, 22.0), Sense::hover());
        // 保存的音乐（lng_settings_saved_music_privacy）。
        let text = crate::i18n::tr_owned(&crate::i18n::tr_owned("PrivacyMusic"));
        // `text-sm font-semibold mb-2`（14 / 600，下边距 8）。
        paint_text(
            ui,
            Pos2::new(label.left() + side, label.top() + 2.0),
            &text,
            14.0,
            theme::text_primary(),
            f32::INFINITY,
        );
        paint_text(
            ui,
            Pos2::new(label.left() + side + 0.4, label.top() + 2.0),
            &text,
            14.0,
            theme::text_primary(),
            f32::INFINITY,
        );
        ui.add_space(8.0);
    }
    let width = (full_w - side * 2.0).max(1.0);
    let card_h = if has_music { MUSIC_CARD_H } else { 76.0 };
    let (slot, _) = ui.allocate_exact_size(Vec2::new(full_w, card_h), Sense::hover());
    let row = Rect::from_min_size(
        Pos2::new(slot.left() + side, slot.top()),
        Vec2::new(width, card_h),
    );
    let gap = 12.0;
    if has_music && has_wallet {
        let cell = ((width - gap) * 0.5).max(1.0);
        let music = Rect::from_min_size(row.min, Vec2::new(cell, row.height()));
        let wallet = Rect::from_min_size(
            Pos2::new(music.right() + gap, row.top()),
            Vec2::new(cell, row.height()),
        );
        music_card_at(ui, music, data, state, out);
        wallet_card_at(ui, wallet, data, state);
    } else if has_music {
        music_card_at(ui, row, data, state, out);
    } else if has_wallet {
        wallet_card_at(ui, row, data, state);
    }
}

fn music_card_at(
    ui: &mut Ui,
    card: Rect,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    let Some(track) = data.saved_music.as_ref() else {
        return;
    };
    let resp = ui.interact(card, ui.scope_id().with("profile_music"), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(card, SAVED_CARD_RADIUS, glass_card_hover());
    } else {
        ui.painter()
            .rect_filled(card, SAVED_CARD_RADIUS, card_glass());
    }
    ui.painter().rect_stroke(
        card,
        SAVED_CARD_RADIUS,
        Stroke::new(1.0, card_border()),
        StrokeKind::Inside,
    );
    let cover = Rect::from_center_size(
        Pos2::new(
            card.left() + MUSIC_CARD_PAD + MUSIC_COVER * 0.5,
            card.center().y,
        ),
        Vec2::splat(MUSIC_COVER),
    );
    crate::ui::pages::music_player::paint_music_cover(
        ui,
        cover,
        track.cover.as_ref(),
        &track.performer,
        &track.title,
        MUSIC_COVER_RADIUS_PCT,
        cover_placeholder_bg(),
        theme::text_faint(),
        24.0,
    );
    ui.painter().rect_filled(
        cover,
        egui::CornerRadius::same(MUSIC_COVER_RADIUS),
        Color32::from_black_alpha(77),
    );
    // 封面是独立按钮：后注册的交互盖住整卡，点封面只走播放 / 暂停，
    // 点其余区域才走「只打开播放器」。
    let cover_resp = ui.interact(
        cover,
        ui.scope_id().with("profile_music_cover"),
        Sense::click(),
    );
    if state.music_preparing {
        widgets::spinner_at(
            ui,
            Rect::from_center_size(cover.center(), Vec2::splat(22.0)),
        );
    } else {
        icons::paint(
            ui,
            if state.music_playing {
                Icon::Pause
            } else {
                Icon::Play
            },
            Rect::from_center_size(cover.center(), Vec2::splat(20.0)),
            Color32::WHITE,
        );
    }
    let text_x = cover.right() + 12.0;
    let max_w = (card.right() - MUSIC_CARD_PAD - text_x).max(24.0);
    // 标题 `text-sm font-semibold`、作者 `text-xs text-gray-500`，行内垂直居中
    // （卡高 80 = py-3 12 + 封面 56 + 12；标题与作者两行一起以封面中线居中）。
    let title_top = card.center().y - 20.0;
    paint_text(
        ui,
        Pos2::new(text_x, title_top),
        &track.title,
        14.0,
        theme::text_primary(),
        max_w,
    );
    paint_text(
        ui,
        Pos2::new(text_x + 0.4, title_top),
        &track.title,
        14.0,
        theme::text_primary(),
        max_w,
    );
    paint_text(
        ui,
        Pos2::new(text_x, title_top + 22.0),
        &track.performer,
        12.0,
        theme::text_muted(),
        max_w,
    );
    if cover_resp.clicked() {
        // App 按「当前是否正在播这首」决定暂停 / 继续，或换歌并打开播放器；
        // 图标状态由 App 回写，不在 UI 先翻转。
        out.push(ProfileUiAction::PlayProfileMusic);
    } else if resp.clicked() {
        // 卡片其余区域只负责打开播放器，不碰播放 / 暂停状态。
        out.push(ProfileUiAction::OpenProfileMusicPlayer);
    }
}

/// 缩略钱包卡：玻璃卡壳 + 左侧 84 宽的
/// `TonWalletCardMini` + 右侧 `{余额} GRAM`。
///
/// 点击只把 `wallet_open` 翻成 true，不产生 App 动作：
/// 大卡浮层由本页自己画，绝不跳设置页（那是浮层里「钱包」按钮的事）。
fn wallet_card_at(ui: &mut Ui, card: Rect, data: &ProfileData, state: &mut ProfileUiState) {
    let Some(wallet) = data.wallet.as_ref() else {
        return;
    };
    let resp = ui.interact(card, ui.scope_id().with("profile_wallet"), Sense::click());
    let radius = if data.saved_music.is_some() {
        SAVED_CARD_RADIUS
    } else {
        16.0
    };
    ui.painter().rect_filled(card, radius, card_glass());
    ui.painter().rect_stroke(
        card,
        radius,
        Stroke::new(1.0, card_border()),
        StrokeKind::Inside,
    );
    if resp.hovered() {
        ui.painter().rect_filled(card, radius, glass_card_hover());
    }
    // `px-3.5 flex items-center gap-3`，左侧 TonWalletCardMini width=84（高按 400:243 折算 = 51）。
    // 卡面（材质 / 配色 / 圆角 / 3D 钻石底板）全部由 crate::ui::components::wallet_card 负责，这里只摆位。
    let mini = Rect::from_center_size(
        Pos2::new(card.left() + 14.0 + 42.0, card.center().y),
        Vec2::new(84.0, 51.0),
    );
    // 缩略卡与大卡同源：背景礼物的 backdrop 配色 + areaPosition 贴纸（None = 默认蓝卡）。
    let (palette, stickers) = wallet_card_view(wallet);
    crate::ui::components::wallet_card::paint_mini(
        ui,
        mini,
        &wallet.address,
        wallet.gram,
        &data.title,
        palette,
        &stickers,
        wallet.symbol.as_ref(),
    );
    // 右侧只有一行 `text-base font-semibold` 的 `{余额} GRAM`（无副标题、无箭头）
    // 与左侧 84 宽的 mini 卡在 76 高卡片里垂直居中。
    let text_x = mini.right() + 12.0;
    let max_w = (card.right() - 14.0 - text_x).max(24.0);
    let text = format!("{} GRAM", format_gram(wallet.gram));
    paint_text(
        ui,
        Pos2::new(text_x, card.center().y - 10.0),
        &text,
        16.0,
        theme::text_primary(),
        max_w,
    );
    paint_text(
        ui,
        Pos2::new(text_x + 0.4, card.center().y - 10.0),
        &text,
        16.0,
        theme::text_primary(),
        max_w,
    );
    if resp.clicked() {
        state.wallet_open = true;
        state.wallet_just_opened = true;
        state.wallet_tilt = crate::ui::components::wallet_card::TiltState::default();
    }
}

// ── Gram 钱包大卡浮层──────────

/// 钱包卡 → 绘制用的（配色, 贴纸列表）。
///
/// 大卡与缩略卡共用同一份换算：背景礼物 backdrop → 卡面材质配色，
/// ton_wallet_card.stickers → areaPosition 百分比的贴纸位。两处各写一遍就会漂移。
type WalletCardView = (
    Option<crate::ui::components::wallet_card::Palette>,
    Vec<crate::ui::components::wallet_card::StickerPlacement>,
);

fn wallet_card_view(wallet: &crate::store::profile::WalletCard) -> WalletCardView {
    let palette = wallet
        .colors
        .map(crate::ui::components::wallet_card::Palette::from_colors);
    let stickers = wallet
        .stickers
        .iter()
        .map(
            |sticker| crate::ui::components::wallet_card::StickerPlacement {
                position: sticker.position,
                sticker: sticker.sticker.clone(),
            },
        )
        .collect();
    (palette, stickers)
}

/// 大卡宽度：`updateWalletExpandedWidth` = `Math.round(Math.max(300, Math.min(470, innerWidth - 140)))`。
fn wallet_expanded_width(screen: Rect) -> f32 {
    (screen.width() - 140.0).clamp(300.0, 470.0).round()
}

/// 浮层压暗色：`bg-black/50`。
///
/// 颜色取 `theme::scrim()`（纯黑 ~50%）：查看器舞台底已经是卡片底色，
/// 不能再借 `viewer_backdrop()`——浅色主题下那会变成一层白纱，把白底资料页洗成灰白。
fn wallet_scrim() -> Color32 {
    theme::scrim()
}

/// 遮罩本体：真实毛玻璃**并且把压暗合进同一个 pass**
/// （`BackdropPass.tint`），不再叠第二层矩形——两层 AA 会在边缘留一道亮线。
/// 毛玻璃不可用（老显卡 / 无 GL3.3）时退回纯色压暗，至少保证内容仍然被压暗。
fn paint_wallet_scrim(ui: &Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, wallet_scrim());
}

/// 大卡下方胶囊钮的底：`bg-white/15`，悬停 `hover:bg-white/25`。
/// 压在黑色遮罩上，深浅主题都是同一组白——照 Tailwind 的 white/15、white/25 换算。
fn wallet_pill_bg(hovered: bool) -> Color32 {
    Color32::from_white_alpha(if hovered { 64 } else { 38 })
}

/// 单行文字宽度（pt）：给自动宽度的胶囊钮量宽度用。
fn wallet_text_width(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(size), Color32::WHITE)
        .size()
        .x
}

/// 胶囊钮里的小图标：关闭是 Lucide 的 ChevronDown，钱包是 Telegram 符号字体的 `Card`
/// （Lucide 图标集里还没有 `wallet` 路径，补图标要改 `scripts/gen-lucide.mjs` 与生成文件
/// 不归本文件管；先按项目规则用现成资源，别手画）。
#[derive(Clone, Copy)]
enum WalletPillIcon {
    Lucide(Icon),
    Telegram(Symbol),
}

/// 大卡浮层下方的胶囊钮：`h-10 rounded-full bg-white/15 hover:bg-white/25 text-white`。
///
/// `label` 为 None 时只居中画图标（关闭钮是 112 宽的纯图标钮）。
fn wallet_pill_button(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    icon: WalletPillIcon,
    label: Option<&str>,
) -> bool {
    let resp = ui.interact(rect, id, Sense::click());
    ui.painter()
        .rect_filled(rect, rect.height() * 0.5, wallet_pill_bg(resp.hovered()));
    // 关闭钮 w-5 h-5、钱包钮 w-4 h-4 + `gap-2` + `text-sm font-medium`。
    // 文字/图标色是 Tailwind 的 `text-white`：胶囊压在 50% 黑遮罩上，浅深主题同为白色，
    // 与资料页其它表面「走 theme 函数」的规则不冲突（它们不在遮罩上）。
    let icon_side = if label.is_some() { 16.0 } else { 20.0 };
    let fg = Color32::WHITE;
    let (icon_left, text_left) = match label {
        Some(text) => {
            let content = icon_side + 8.0 + wallet_text_width(ui, text, 14.0);
            let left = rect.center().x - content * 0.5;
            (left, Some(left + icon_side + 8.0))
        }
        None => (rect.center().x - icon_side * 0.5, None),
    };
    let icon_rect = Rect::from_min_size(
        Pos2::new(icon_left, rect.center().y - icon_side * 0.5),
        Vec2::splat(icon_side),
    );
    match icon {
        WalletPillIcon::Lucide(icon) => icons::paint(ui, icon, icon_rect, fg),
        WalletPillIcon::Telegram(symbol) => {
            telegram_symbols::paint_symbol(ui, symbol, icon_rect, fg)
        }
    }
    if let (Some(text), Some(x)) = (label, text_left) {
        paint_text(
            ui,
            Pos2::new(x, rect.center().y - 9.0),
            text,
            14.0,
            fg,
            rect.right() - 4.0 - x,
        );
    }
    resp.clicked()
}

/// 大卡浮层：遮罩 + 居中大卡 + 卡片下方胶囊钮。
///
/// 卡面（材质 / 配色 / 圆角 / 3D 钻石 / QR 芯片 / 法币估值）全部由
/// `crate::ui::components::wallet_card` 负责，这里只管遮罩、摆位、按钮与状态机
/// （`wallet_open` / `wallet_tilt` / `wallet_receive_open`）。`usd_rate` 是 1 Gram 的美元汇率。
///
/// 用 Area + `Order::Foreground` 而不是画在资料页里：滚动区的裁剪会切掉浮层。
pub(crate) fn wallet_overlay(
    ctx: &egui::Context,
    painter: &egui::Painter,
    data: &ProfileData,
    state: &mut ProfileUiState,
    usd_rate: f32,
    out: &mut ProfileOutcome,
) {
    // 拖拽冻结：在页面内容已提交、遮罩尚未提交的这一刻抓整窗快照，
    // 之后拖拽期间只把快照贴回 + 画这一层浮层（见 app/egui_ui.rs::wallet_freeze）。
    if state.wallet_capture {
        state.wallet_capture = false;
        if let Some(frost) = ctx.data(|d| {
            d.get_temp::<crate::ui::layout::frost::Frost>(crate::ui::layout::frost::handle_id())
        }) {
            frost.capture_snapshot(painter);
        }
    }
    if !state.wallet_open {
        // 大卡不在时收款弹窗没有宿主：一并收起（弹窗只挂在大卡）。
        state.wallet_receive_open = false;
        return;
    }
    let Some(wallet) = data.wallet.as_ref() else {
        state.wallet_open = false;
        state.wallet_receive_open = false;
        return;
    };
    let screen = ctx.content_rect();
    // Esc 关闭大卡：收款弹窗盖在卡片上时由它自己消费 Esc
    // 这里只在弹窗没开时关卡片，保证一次按键只关一层。
    if !state.wallet_receive_open
        && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        state.wallet_open = false;
        state.wallet_receive_open = false;
        return;
    }
    const CARD_ASPECT: f32 = 243.0 / 400.0;
    let card_w = wallet_expanded_width(screen);
    let card_h = (card_w * CARD_ASPECT).round();
    // 容器 `flex flex-col items-center justify-center gap-5 p-6`：卡片 + 按钮整体垂直居中。
    let gap = 20.0; // gap-5
    let pills_h = 40.0; // h-10
    let total_h = card_h + gap + pills_h;
    let card = Rect::from_min_size(
        Pos2::new(
            screen.center().x - card_w * 0.5,
            screen.center().y - total_h * 0.5,
        ),
        Vec2::new(card_w, card_h),
    );
    let pills_row = Rect::from_min_size(
        Pos2::new(card.left(), card.bottom() + gap),
        Vec2::new(card_w, pills_h),
    );

    // 遮罩 + 大卡放在**同一个 Area** 里，按绘制顺序保证「遮罩在下、卡片在上」。
    //
    // 但两个 Area 各自注册、又都能交互，一旦某帧顺序反过来，遮罩就压到卡片上——
    // 卡片整体像被蒙了一层灰（实际像素正好乘 0.5），看起来就是「卡片上面糊了一层」。
    // 合成一层后不存在跨层排序问题。
    let mut scrim_clicked = false;
    let mut close_clicked = false;
    let mut wallet_clicked = false;
    let mut qr_clicked = false;
    egui::Area::new(egui::Id::unique(("profile_wallet_host", data.id)))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ctx, |ui| {
            let full = Rect::from_min_size(screen.min, screen.size());
            // 只占满 Area（决定裁剪与尺寸），不注册 click：同一个 Area 里一个全屏 click
            // widget 会抢在卡片前面命中（egui 同层命中取最前注册的那个），点卡片会误关浮层。
            let _ = ui.allocate_rect(full, Sense::hover());
            paint_wallet_scrim(ui, full);

            // 再申请「卡片 + 胶囊钮」这一整块的点击热区：点卡片内部、或卡片与按钮之间的
            // 空隙都不该关浮层（卡片是 @click.stop，空隙属于容器不会冒泡到遮罩）。
            let panel = Rect::from_min_size(card.min, Vec2::new(card_w, total_h));
            let _ = ui.interact(panel, ui.scope_id().with("wallet_panel"), Sense::click());
            // 大卡本体：几何 / 材质 / 配色 / 圆角由 wallet_card 负责，这里只给矩形与倾斜角。
            crate::ui::components::wallet_card::tilt_interaction(ui, card, &mut state.wallet_tilt);
            // 配色 / 贴纸全部来自 store::profile::WalletCard（ton_wallet_card）：
            // background_nft_address → 礼物 backdrop 配色，stickers → areaPosition 贴纸。
            let (palette, placements) = wallet_card_view(wallet);
            // 法币估值：与钱包页卡同一份格式化，汇率未知时卡面省略这一行。
            let fiat = crate::ui::components::wallet_card::fiat_label(wallet.gram, usd_rate);
            let card_data = crate::ui::components::wallet_card::CardData {
                address: &wallet.address,
                gram: wallet.gram,
                fiat: fiat.as_deref(),
                name: &data.title,
                width: card_w,
                palette,
                stickers: &placements,
                symbol: wallet.symbol.as_ref(),
            };
            // 返回 true = 本帧点了 QR 芯片 → 打开收款弹窗（弹窗盖在卡片上，卡片保持展开）。
            if crate::ui::components::wallet_card::paint(ui, card, &card_data, state.wallet_tilt) {
                qr_clicked = true;
            }

            // 卡片下方一排横向胶囊：左「关闭」，右「钱包」（仅自己）。
            let close_w = 112.0; // w-28
            let gap_between = 12.0; // gap-3
            let wallet_label = crate::i18n::tr_owned("WalletTitle");
            let wallet_w = if data.kind == ProfileKind::Own {
                16.0 + 16.0 + 8.0 + wallet_text_width(ui, &wallet_label, 14.0)
            } else {
                0.0
            };
            let row_w = close_w
                + if wallet_w > 0.0 {
                    gap_between + wallet_w
                } else {
                    0.0
                };
            let mut x = pills_row.center().x - row_w * 0.5;
            let close_rect =
                Rect::from_min_size(Pos2::new(x, pills_row.top()), Vec2::new(close_w, pills_h));
            close_clicked = wallet_pill_button(
                ui,
                close_rect,
                ui.scope_id().with("wallet_close"),
                WalletPillIcon::Lucide(Icon::ChevronDown),
                None,
            );
            if wallet_w > 0.0 {
                x += close_w + gap_between;
                let wallet_rect = Rect::from_min_size(
                    Pos2::new(x, pills_row.top()),
                    Vec2::new(wallet_w, pills_h),
                );
                wallet_clicked = wallet_pill_button(
                    ui,
                    wallet_rect,
                    ui.scope_id().with("wallet_settings"),
                    WalletPillIcon::Telegram(Symbol::Card),
                    Some(wallet_label.as_str()),
                );
            }
        });
    // 点遮罩关闭（点遮罩即关卡片）。判定依据是「点击位置不在卡片 + 胶囊面板内」。
    // 刚展开的那一帧跳过：缩略卡的 click 就是这一帧的 release，不能自己把自己关掉。
    let panel = Rect::from_min_size(card.min, Vec2::new(card_w, total_h));
    let just_opened = state.wallet_just_opened;
    state.wallet_just_opened = false;
    if !just_opened && !state.wallet_receive_open && ctx.input(|i| i.pointer.primary_clicked()) {
        let pos = ctx.input(|i| i.pointer.interact_pos());
        let outside = pos.is_some_and(|pos| !panel.contains(pos));
        if std::env::var_os("TD_WALLET_DEBUG").is_some() {
            eprintln!(
                "[wallet] click={pos:?} panel={panel:?} screen={screen:?} ppp={}",
                ctx.pixels_per_point()
            );
        }
        if outside {
            scrim_clicked = true;
        }
    }
    if std::env::var_os("TD_WALLET_DEBUG").is_some()
        && (scrim_clicked || close_clicked || wallet_clicked || qr_clicked)
    {
        eprintln!(
            "[wallet] scrim={scrim_clicked} close={close_clicked} wallet={wallet_clicked} qr={qr_clicked}"
        );
    }
    if scrim_clicked {
        state.wallet_open = false;
        state.wallet_receive_open = false;
        return;
    }
    if qr_clicked {
        state.wallet_receive_open = true;
    }
    if close_clicked {
        state.wallet_open = false;
        state.wallet_receive_open = false;
    }
    if wallet_clicked {
        // openWalletSettings：先收起放大层，再进设置里的 Gram 钱包页。
        state.wallet_open = false;
        state.wallet_receive_open = false;
        out.push(ProfileUiAction::OpenWalletSettings);
    }
    // 收款弹窗画在卡片之后（它在大卡之后渲染，弹窗盖在卡片）：true = 请求关闭。
    if state.wallet_receive_open && crate::ui::components::gram_receive::show(ctx, &wallet.address)
    {
        state.wallet_receive_open = false;
    }
}

pub(super) fn personal_channel_card(ui: &mut Ui, data: &ProfileData, out: &mut ProfileOutcome) {
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] personal_channel_card");
    }
    let Some(channel) = data.personal_channel.as_ref() else {
        return;
    };
    // 音乐/钱包块的 `mb-4` 是 16；没有那一块时频道卡直接接 hero 的 pb-3（12）。
    let gap_above = if data.saved_music.is_some() || data.wallet.is_some() {
        16.0
    } else {
        0.0
    };
    ui.add_space(gap_above);
    let width = ui.available_width();
    let side = if width >= 220.0 { 16.0 } else { 0.0 };
    // 卡高：头部 pt-3 12 + 标题行 20 + pb-1.5 6 = 38；行 py-2.5 10 + 头像 40 + 10 = 60 → 98。
    let (slot, _) = ui.allocate_exact_size(Vec2::new(width, 98.0), Sense::hover());
    let card = Rect::from_min_size(
        Pos2::new(slot.left() + side, slot.top()),
        Vec2::new(width - side * 2.0, 98.0),
    );
    let resp = ui.interact(
        card,
        ui.scope_id().with("profile_personal_channel"),
        Sense::click(),
    );
    ui.painter().rect_filled(card, 16.0, card_glass());
    ui.painter().rect_stroke(
        card,
        16.0,
        Stroke::new(1.0, card_border()),
        StrokeKind::Inside,
    );
    if resp.hovered() {
        ui.painter().rect_filled(card, 16.0, glass_card_hover());
    }
    // 头部：`flex items-baseline justify-between px-3.5 pt-3 pb-1.5`
    // 左 `text-sm font-semibold`，右订阅数徽标 `px-2 py-0.5 rounded-full text-xs font-medium`，
    // 徽标颜色用该用户的主题色（profileAccent：文字主色、底同色 10%）。
    let header = crate::i18n::tr_owned("EditProfileChannelTitle");
    paint_text(
        ui,
        Pos2::new(card.left() + 14.0, card.top() + 12.0),
        &header,
        14.0,
        theme::text_primary(),
        card.width() - 28.0,
    );
    paint_text(
        ui,
        Pos2::new(card.left() + 14.4, card.top() + 12.0),
        &header,
        14.0,
        theme::text_primary(),
        card.width() - 28.0,
    );
    if channel.subscribers > 0 {
        // 订阅数：官方 `Subscribers` key（en `{0} subscribers`），按当前语言包取值并替换计数。
        let label = crate::i18n::tr_plural(
            "Subscribers",
            &format!("{} 位订阅者", channel.subscribers),
            i64::from(channel.subscribers),
        );
        let (accent, _) = theme::avatar_gradient(data.accent as usize);
        let w = galley_w(ui, &label, 12.0) + 16.0;
        let pill = Rect::from_min_size(
            Pos2::new(card.right() - 14.0 - w, card.top() + 12.0),
            Vec2::new(w, 20.0),
        );
        ui.painter().rect_filled(
            pill,
            10.0,
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 26),
        );
        paint_text(
            ui,
            Pos2::new(pill.left() + 8.0, pill.top() + 4.0),
            &label,
            12.0,
            accent,
            w - 16.0,
        );
    }
    let avatar = Rect::from_center_size(
        Pos2::new(card.left() + 34.0, card.top() + 68.0),
        Vec2::splat(40.0),
    );
    crate::ui::components::avatars::paint(
        ui,
        avatar,
        &channel.title,
        channel.accent,
        channel.photo.as_ref(),
        100,
        false,
        crate::tdlib::queue::Priority::Low,
    );
    let text_x = avatar.right() + 12.0;
    let max_w = (card.right() - 14.0 - text_x).max(24.0);
    let title_w = paint_text(
        ui,
        Pos2::new(text_x, card.top() + 49.0),
        &channel.title,
        14.0,
        theme::text_primary(),
        max_w,
    );
    paint_text(
        ui,
        Pos2::new(text_x + 0.4, card.top() + 49.0),
        &channel.title,
        14.0,
        theme::text_primary(),
        max_w,
    );
    icons::paint(
        ui,
        Icon::Megaphone,
        Rect::from_min_size(
            Pos2::new(text_x + title_w + 4.0, card.top() + 52.0),
            Vec2::splat(14.0),
        ),
        theme::text_faint(),
    );
    if !channel.time.is_empty() {
        let time_w = galley_w(ui, &channel.time, 11.0);
        paint_text(
            ui,
            Pos2::new(card.right() - 14.0 - time_w, card.top() + 52.0),
            &channel.time,
            11.0,
            theme::text_faint(),
            time_w + 1.0,
        );
    }
    if !channel.preview.is_empty() {
        paint_text(
            ui,
            Pos2::new(text_x, card.top() + 71.0),
            &channel.preview,
            12.0,
            theme::text_muted(),
            max_w,
        );
    }
    if resp.clicked() {
        out.push(ProfileUiAction::OpenPersonalChannel(data.personal_chat_id));
    }
}

pub(super) fn counts_loading_row(ui: &mut Ui) {
    ui.add_space(16.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
    widgets::spinner_at(
        ui,
        Rect::from_center_size(
            Pos2::new(rect.center().x - 44.0, rect.center().y),
            Vec2::splat(16.0),
        ),
    );
    widgets::text(
        ui,
        Pos2::new(rect.center().x - 28.0, rect.center().y - 8.0),
        "Loading",
        12.5,
        theme::text_faint(),
    );
}

fn format_gram(gram: f64) -> String {
    if gram.fract().abs() < f64::EPSILON {
        format!("{gram:.0}")
    } else {
        format!("{gram:.2}")
    }
}

/// 资料页内容末尾的「社区入口卡片」。
///
/// 位置：个人信息卡 / 秘密聊天卡之后、底部标签栏之前。
/// 只有 `ProfileData.community_id > 0`（群 / 频道来自 `supergroupFullInfo.community_id`，
/// 机器人来自 `userFullInfo.community_id`）时才显示。
///
/// 数据：名称 / 头像 / 「N 个聊天」全部来自 `store::community` 缓存；缓存还没到时先用
/// 「社区」+ 0 个聊天渲染，并登记 `want` 让 App 主动拉 `getCommunityFullInfo`。
/// 点击只登记「打开社区详情」意图，由 App 的 `community_frame` 消费（UI 层不发请求）。
pub(super) fn community_entry_card(ui: &mut Ui, data: &ProfileData) {
    if data.community_id <= 0 {
        return;
    }
    let display = crate::store::community::display(data.community_id);
    if display.is_none() {
        crate::store::community::want(data.community_id);
    }
    let name = display
        .as_ref()
        .map(|display| display.name.trim().to_owned())
        .unwrap_or_default();
    let accent = display
        .as_ref()
        .map(|display| display.accent)
        .unwrap_or_else(|| data.community_id.rem_euclid(8) as u8);
    let photo = display.as_ref().and_then(|display| display.photo.clone());
    let chat_count = display
        .as_ref()
        .map(|display| display.chat_count)
        .unwrap_or(0);
    let fallback = crate::i18n::tr_owned("own.community.title");
    let title = if name.is_empty() { fallback } else { name };
    let subtitle = crate::i18n::tr_named(
        "own.community.profile_status",
        &[("count", &chat_count.to_string())],
    );

    // 容器 px-4 mt-3；卡片 flex items-center gap-3 px-3 py-2 rounded-2xl border
    // bg-white/70（玻璃面）。高度 = py-2(16) + 两行文字（14/12）≈ 52。
    ui.add_space(12.0);
    const CARD_H: f32 = 52.0;
    const SIDE: f32 = 16.0;
    let full_w = ui.available_width();
    let side = if full_w >= 220.0 { SIDE } else { 0.0 };
    let card_w = (full_w - side * 2.0).max(1.0);
    let (slot, _) = ui.allocate_exact_size(Vec2::new(full_w, CARD_H), Sense::hover());
    let card = Rect::from_min_size(
        Pos2::new(slot.left() + side, slot.top()),
        Vec2::new(card_w, CARD_H),
    );
    let response = ui.interact(
        card,
        ui.scope_id()
            .with(("profile_community_card", data.community_id)),
        Sense::click(),
    );
    let fill = if response.hovered() {
        theme::glass_surface_active()
    } else {
        theme::glass_surface()
    };
    ui.painter().rect_filled(card, 16.0, fill);
    ui.painter().rect_stroke(
        card,
        16.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    // 社区头像 32（默认 size-class w-8 h-8）：三张折叠卡的尺寸跟着 32pt 缩放。
    let avatar_side = 32.0;
    let avatar_rect = Rect::from_center_size(
        Pos2::new(card.left() + 12.0 + avatar_side * 0.5, card.center().y),
        Vec2::splat(avatar_side),
    );
    crate::ui::components::community_avatar::community_avatar(
        ui,
        avatar_rect,
        photo.as_ref(),
        &title,
        accent,
    );

    // 右侧 ChevronRight 16（text-gray-400 shrink-0）。
    let chevron = Rect::from_center_size(
        Pos2::new(card.right() - 12.0 - 8.0, card.center().y),
        Vec2::splat(16.0),
    );
    icons::paint(ui, Icon::ChevronRight, chevron, theme::text_faint());

    // 文本列：gap-3 = 12，右缘与 chevron 之间留 8。
    let text_left = avatar_rect.right() + 12.0;
    let wrap = (chevron.left() - 8.0 - text_left).max(1.0);
    let name_galley = ellipsis_line(ui, &title, 14.0, theme::text_primary(), wrap);
    let sub_galley = ellipsis_line(ui, &subtitle, 12.0, theme::text_muted(), wrap);
    let text_h = name_galley.size().y + 2.0 + sub_galley.size().y;
    let text_top = card.center().y - text_h * 0.5;
    ui.painter().galley(
        Pos2::new(text_left, text_top),
        name_galley.clone(),
        theme::text_primary(),
    );
    ui.painter().galley(
        Pos2::new(text_left, text_top + name_galley.size().y + 2.0),
        sub_galley,
        theme::text_muted(),
    );

    if response.clicked() {
        crate::ui::components::community_avatar::request_open(ui.ctx(), data.community_id);
        ui.ctx().request_repaint();
    }
}
