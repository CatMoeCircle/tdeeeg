//! 钱包页：页头、钱包卡、收款 / 转账、交易与收藏品 Tab、助记词
//! 备份与各弹窗，以及钱包页自用的警示条 / 词条网格 / 详情表 / 菜单行。

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::settings::Settings;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome, SettingsCommand};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsPage;

use crate::ui::components::wallet_card::{self, TiltState};

use super::actions::wallet_action;
use super::transactions::{transaction_row, tx_failed};
use super::types::{
    centered, modal_footer, modal_frame, modal_title, paint_clipped, paragraph, AMBER,
};

/// 助记词复制后在剪贴板中保留的最长时间。
const PHRASE_CLIPBOARD_SECONDS: u64 = 30;

/// 琥珀色警示条。
fn warning_box(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    let mut job = egui::text::LayoutJob::simple(
        crate::i18n::tr_owned(text),
        FontId::proportional(11.5),
        AMBER,
        (width - 40.0).max(60.0),
    );
    job.halign = Align::LEFT;
    let g = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(width, g.size().y.max(16.0) + 16.0),
        Sense::hover(),
    );
    ui.painter().rect_filled(
        rect,
        8.0,
        Color32::from_rgba_unmultiplied(AMBER.r(), AMBER.g(), AMBER.b(), 22),
    );
    icons::paint(
        ui,
        Icon::ShieldAlert,
        Rect::from_center_size(
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        AMBER,
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 32.0, rect.center().y - g.size().y * 0.5),
        g,
        AMBER,
    );
    ui.add_space(4.0);
}

/// 助记词词条：3 列 × N 行（grid-cols-3 gap-2，每格灰底）。
fn phrase_grid(ui: &mut Ui, words: &[String]) {
    let cols = 3usize;
    let gap = 8.0;
    let rows = (words.len() + cols - 1) / cols;
    let cell_h = 28.0;
    let width = ui.available_width();
    let cell_w = (width - gap * (cols as f32 - 1.0)) / cols as f32;
    let start = ui.cursor().min;
    for (i, word) in words.iter().enumerate() {
        let cell = Rect::from_min_size(
            Pos2::new(
                start.x + (i % cols) as f32 * (cell_w + gap),
                start.y + (i / cols) as f32 * (cell_h + gap),
            ),
            Vec2::new(cell_w, cell_h),
        );
        ui.painter()
            .rect_filled(cell, 8.0, theme::segmented_track());
        widgets::text(
            ui,
            Pos2::new(cell.left() + 8.0, cell.center().y - 7.0),
            &format!("{}", i + 1),
            10.0,
            theme::text_faint(),
        );
        widgets::text(
            ui,
            Pos2::new(cell.left() + 22.0, cell.center().y - 8.0),
            word,
            12.0,
            theme::text_primary(),
        );
    }
    let total_h = rows as f32 * cell_h + rows.saturating_sub(1) as f32 * gap;
    ui.allocate_exact_size(Vec2::new(width, total_h), Sense::hover());
}

/// 交易详情表格（弹窗里 1px 描边键值表：左 96 灰底标签列）。
fn detail_table(ui: &mut Ui, rows: &[(&str, &str)]) {
    let width = ui.available_width();
    let row_h = 34.0;
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(width, rows.len() as f32 * row_h), Sense::hover());
    for (i, (label, value)) in rows.iter().enumerate() {
        let top = rect.top() + i as f32 * row_h;
        let label_rect = Rect::from_min_size(Pos2::new(rect.left(), top), Vec2::new(96.0, row_h));
        ui.painter()
            .rect_filled(label_rect, 0.0, theme::segmented_track());
        if i > 0 {
            ui.painter().line_segment(
                [Pos2::new(rect.left(), top), Pos2::new(rect.right(), top)],
                Stroke::new(1.0, theme::divider()),
            );
        }
        widgets::text(
            ui,
            Pos2::new(label_rect.left() + 10.0, top + row_h * 0.5 - 7.0),
            label,
            12.5,
            theme::text_muted(),
        );
        paint_clipped(
            ui,
            Pos2::new(label_rect.right() + 10.0, top + row_h * 0.5 - 8.0),
            value,
            13.0,
            theme::text_primary(),
            width - 96.0 - 20.0,
        );
    }
    ui.painter().rect_stroke(
        rect,
        12.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
}

/// 更多菜单行（px-4 py-2.5，图标 + 14px 文字）。
fn menu_row(ui: &mut Ui, width: f32, icon: Icon, label: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect.shrink2(Vec2::new(4.0, 0.0)), 8.0, theme::list_hover());
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(
            Pos2::new(rect.left() + 24.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme::text_faint(),
    );
    widgets::text(
        ui,
        Pos2::new(rect.left() + 44.0, rect.center().y - 9.0),
        label,
        14.0,
        theme::text_primary(),
    );
    resp.clicked()
}

/// 转账弹窗这次点的是哪个按钮。
///
/// 为什么要分类型：用户名模式第一次点的是「解析收款人」，解析成功后才变成「发送」。
/// 两种点击对应的命令完全不同（ResolveWalletRecipient vs SendWalletTransfer），
/// 用一个 bool 表达不了；隐式约定「没解析就发」又会把空地址传下去。
#[derive(Clone, Copy, PartialEq, Eq)]
enum SubmitKind {
    None,
    /// 解析请求还在飞：这次点击什么也不做（弹窗里已有「正在解析…」提示）。
    Pending,
    Resolve,
    Send,
}

/// 清掉用户名收款人解析结果（关弹窗 / 切模式 / 改用户名 / 发送后都要调）。
///
/// 页面这里只做界面清理；App 侧另有 `reset_wallet_recipient` 处理回包路径。
/// 两处都清是刻意的：谁先发生都不会留下旧地址（发错人就是真实资金损失）。
fn clear_recipient(extra: &mut crate::settings::wallet::WalletExtra) {
    extra.send_resolved_user_id = 0;
    extra.send_resolved_address.clear();
    extra.send_resolving = false;
    extra.send_note = None;
}

/// 金额解析失败 → 弹窗里的中文原因。
fn amount_error_text(error: crate::settings::server::TonAmountError) -> String {
    use crate::settings::server::TonAmountError;
    match error {
        TonAmountError::Empty => crate::i18n::tr_owned("own.settings.enter_the_transfer_amount"),
        // 金额是钱：不猜、不四舍五入，让用户自己改。
        TonAmountError::NotANumber => {
            crate::i18n::tr_owned("own.settings.amount_must_be_a_number_e_g_1_5")
        }
        TonAmountError::TooManyDecimals => crate::i18n::tr_owned(
            "own.settings.up_to_9_decimal_places_the_smallest_gram_unit_is_10_9",
        ),
        TonAmountError::Overflow => {
            crate::i18n::tr_owned("own.settings.the_amount_is_too_large_to_display")
        }
    }
}

// ── 钱包───────────────────────────

/// 钱包：页头（返回 / 刷新 / 更多）+ 钱包卡 + 收款 / 转账 +
/// 交易记录 / 收藏品 Tab；收款、转账、交易详情、助记词都是弹窗。
pub fn wallet_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    settings.wallet_extra.ensure_seeded();
    // 截图验收钩子：TD_WALLET_RECEIVE=1 打开钱包页即弹出收款二维码（TD_PROFILE_WALLET 同性质，
    // 只影响当前进程，不写设置）。
    if !settings.wallet_extra.receive_open
        && std::env::var_os("TD_WALLET_RECEIVE").is_some_and(|v| v != "0")
    {
        settings.wallet_extra.receive_open = true;
    }
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;

    // 钱包数据先克隆成本地值：本页既要读 settings.wallet（余额 / 流水）又要写
    // settings.wallet_extra（弹窗 / Tab 状态），先取出来借用最干净（每帧几条小结构，开销可忽略）。
    let address = settings.wallet_extra.ton_address.clone();
    let balance = settings.wallet.gram_balance.clone();
    // 卡面法币估值：TDLib 的 Gram→USD 汇率（与 Gram 收入页同一个字段）。
    let usd_rate = settings.wallet_extra.revenue_usd_rate;
    let backup_enabled = settings.wallet_extra.backup_enabled;
    let gasless_left = settings.wallet_extra.gasless_left;
    let card_name = {
        let first = settings.profile.first_name.trim();
        let last = settings.profile.last_name.trim();
        format!("{first} {last}").trim().to_owned()
    };

    // ── 页头：返回圆钮 + 标题「钱包」+ 刷新 / 更多 圆钮 ──
    let more_open = settings.wallet_extra.more_open;
    let mut more_rect = Rect::NOTHING;
    let mut more_clicked = false;
    let mut refresh_clicked = false;
    out.back = kit::page_header(ui, &crate::i18n::tr("WalletTitle", "WalletTitle"), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
        more_rect = rect;
        if more_open {
            ui.painter()
                .circle_filled(rect.center(), rect.width() * 0.5, theme::list_hover());
        }
        more_clicked = kit::icon_button(
            ui,
            rect,
            "wallet_more",
            Icon::EllipsisVertical,
            theme::text_muted(),
        );
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
        refresh_clicked = kit::icon_button(
            ui,
            rect,
            "wallet_refresh",
            Icon::RotateCcw,
            theme::text_muted(),
        );
    });
    if refresh_clicked {
        out.commands
            .push(SettingsCommand::RefreshPage(SettingsPage::Wallet));
        note = Some(crate::i18n::tr_owned("own.legacy.refreshing_wallet"));
    }
    if more_clicked {
        settings.wallet_extra.more_open = !more_open;
    }

    // ── 内容列：max-w-2xl（672）水平居中，纵向 padding 20──
    kit::page_body(ui, "wallet_page_scroll", |ui| {
        ui.add_space(20.0);
        let full = ui.available_width();
        let col_w = 672.0_f32.min((full - 32.0).max(280.0));
        let pad = ((full - col_w) * 0.5).max(16.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(pad);
            ui.vertical(|ui| {
                ui.set_width(col_w);
                let collectibles = settings.wallet_extra.collectibles.clone();
                let extra = &mut settings.wallet_extra;

                // 1) 主视觉：Gram 钱包卡——与资料页大卡是同一份实现（components::wallet_card），
                // 宽度 min(400, 列宽) 居中，上下各留 26 给卡片投影与侧面厚度。
                let card_w = 400.0_f32.min(col_w);
                let card_h = (card_w * 243.0 / 400.0).round();
                let (slot, _) =
                    ui.allocate_exact_size(Vec2::new(col_w, card_h + 52.0), Sense::hover());
                let card = Rect::from_center_size(slot.center(), Vec2::new(card_w, card_h));
                // 倾斜角跨帧保存：只放 egui 临时数据，设置层不放 UI 类型。
                let tilt_id = egui::Id::unique("wallet_page_card_tilt");
                let mut tilt = ui
                    .data(|d| d.get_temp::<TiltState>(tilt_id))
                    .unwrap_or_default();
                wallet_card::tilt_interaction(ui, card, &mut tilt);
                ui.data_mut(|d| d.insert_temp(tilt_id, tilt));
                let gram = balance.trim().parse::<f64>().unwrap_or(0.0);
                let fiat = wallet_card::fiat_label(gram, usd_rate);
                let card_data = wallet_card::CardData {
                    address: &address,
                    gram,
                    fiat: fiat.as_deref(),
                    name: &card_name,
                    width: card_w,
                    palette: None,
                    stickers: &[],
                    symbol: None,
                };
                // 返回 true = 点了 QR 芯片 → 收款弹窗。
                if wallet_card::paint(ui, card, &card_data, tilt) {
                    extra.receive_open = true;
                }

                // 2) 操作按钮：两列 48pt、gap 8、整体最宽 400 居中
                let actions_w = 400.0_f32.min(col_w);
                let (actions, _) = ui.allocate_exact_size(Vec2::new(col_w, 48.0), Sense::hover());
                let left = actions.center().x - actions_w * 0.5;
                let button_w = (actions_w - 8.0) * 0.5;
                let receive_rect =
                    Rect::from_min_size(Pos2::new(left, actions.top()), Vec2::new(button_w, 48.0));
                let send_rect = Rect::from_min_size(
                    Pos2::new(left + button_w + 8.0, actions.top()),
                    Vec2::new(button_w, 48.0),
                );
                if wallet_action(ui, receive_rect, "收款", true) {
                    extra.receive_open = true;
                }
                if wallet_action(
                    ui,
                    send_rect,
                    &crate::i18n::tr("WalletSend", "WalletSend"),
                    false,
                ) {
                    extra.send_open = true;
                }

                // 3) 交易记录 / 收藏品 Tab（钱包品牌实心胶囊；仅钱包里有收藏品时出现， nftTabAvailable）
                let tab_id = egui::Id::unique("wallet_active_tab");
                let mut tab = ui.data(|d| d.get_temp::<usize>(tab_id)).unwrap_or(0);
                if collectibles.is_empty() {
                    tab = 0;
                } else {
                    ui.add_space(20.0);
                    let wallet_tabs = [
                        crate::i18n::tr("MonetizationTransactions", "MonetizationTransactions"),
                        crate::i18n::tr("WalletCollectibles", "WalletCollectible"),
                    ];
                    let wallet_tab_refs: Vec<&str> =
                        wallet_tabs.iter().map(String::as_str).collect();
                    if kit::segment_bar(
                        ui,
                        "wallet_active_tab",
                        &wallet_tab_refs,
                        &mut tab,
                        400.0,
                        44.0,
                    ) {
                        ui.data_mut(|d| d.insert_temp(tab_id, tab));
                    }
                }

                if tab == 0 {
                    // 4) 交易记录：rounded-2xl 卡片行 + 底部「加载更多」胶囊
                    ui.add_space(20.0);
                    let wallet_txs = settings.wallet.wallet_transactions.clone();
                    if wallet_txs.is_empty() && !extra.wallet_txs_loaded {
                        // 交易记录（getTonTransactions）首屏：先转圈，再决定是空还是没拉到。
                        let (row, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 44.0),
                            Sense::hover(),
                        );
                        widgets::spinner_at(
                            ui,
                            Rect::from_center_size(
                                Pos2::new(row.center().x - 30.0, row.center().y),
                                Vec2::splat(16.0),
                            ),
                        );
                        widgets::text(
                            ui,
                            Pos2::new(row.center().x - 14.0, row.center().y - 8.0),
                            "正在加载交易记录…",
                            12.0,
                            theme::text_faint(),
                        );
                        ui.add_space(24.0);
                    } else if wallet_txs.is_empty() {
                        centered(
                            ui,
                            ui.cursor().min.x + col_w * 0.5,
                            ui.cursor().min.y + 20.0,
                            "own.common.no_transactions_yet_2",
                            12.0,
                            theme::text_faint(),
                        );
                        ui.add_space(44.0);
                    } else {
                        for (i, tx) in wallet_txs.iter().enumerate() {
                            if i > 0 {
                                ui.add_space(8.0);
                            }
                            if transaction_row(ui, tx, col_w) {
                                extra.tx_detail = Some(i);
                            }
                        }
                        if settings.wallet.wallet_has_more {
                            ui.add_space(12.0);
                            let (row, _) =
                                ui.allocate_exact_size(Vec2::new(col_w, 32.0), Sense::hover());
                            let pill = Rect::from_center_size(row.center(), Vec2::new(112.0, 32.0));
                            let resp = ui.interact(
                                pill,
                                ui.scope_id().with("wallet_load_more"),
                                Sense::click(),
                            );
                            if resp.hovered() {
                                ui.painter().rect_filled(pill, 16.0, theme::list_hover());
                            }
                            ui.painter().rect_stroke(
                                pill,
                                16.0,
                                Stroke::new(1.0, theme::divider()),
                                StrokeKind::Inside,
                            );
                            let g = ui.painter().layout_no_wrap(
                                crate::i18n::tr("ShowMore", "own.common.load_more"),
                                FontId::proportional(12.0),
                                theme::brand(),
                            );
                            ui.painter().galley(
                                Pos2::new(
                                    pill.center().x - g.size().x * 0.5,
                                    pill.center().y - g.size().y * 0.5,
                                ),
                                g,
                                theme::brand(),
                            );
                            if resp.clicked() {
                                out.commands.push(SettingsCommand::LoadMoreWallet);
                            }
                        }
                    }
                } else {
                    // 5) 收藏品：3~4 列正方形圆角 16 网格（图块 + 名称 13 + 副标题 11）
                    ui.add_space(20.0);
                    let cols = if col_w >= 560.0 { 4usize } else { 3usize };
                    let gap = 12.0;
                    let cell_w = (col_w - gap * (cols as f32 - 1.0)) / cols as f32;
                    let cell_h = cell_w + 6.0 + 18.0 + 16.0;
                    let start = ui.cursor().min;
                    for (i, item) in collectibles.iter().enumerate() {
                        let tile = Rect::from_min_size(
                            Pos2::new(
                                start.x + (i % cols) as f32 * (cell_w + gap),
                                start.y + (i / cols) as f32 * (cell_h + gap),
                            ),
                            Vec2::splat(cell_w),
                        );
                        ui.painter().rect_filled(tile, 16.0, theme::glass_surface());
                        ui.painter().rect_stroke(
                            tile,
                            16.0,
                            Stroke::new(1.0, theme::divider()),
                            StrokeKind::Inside,
                        );
                        icons::paint(
                            ui,
                            Icon::Sparkles,
                            Rect::from_center_size(tile.center(), Vec2::splat(40.0)),
                            theme::text_faint(),
                        );
                        paint_clipped(
                            ui,
                            Pos2::new(tile.left(), tile.bottom() + 6.0),
                            &item.name,
                            13.0,
                            theme::text_primary(),
                            cell_w,
                        );
                        paint_clipped(
                            ui,
                            Pos2::new(tile.left(), tile.bottom() + 24.0),
                            &item.subtitle,
                            11.0,
                            theme::text_muted(),
                            cell_w,
                        );
                    }
                    let rows = (collectibles.len() + cols - 1) / cols;
                    let total_h = rows as f32 * cell_h + rows.saturating_sub(1) as f32 * gap;
                    ui.allocate_exact_size(Vec2::new(col_w, total_h), Sense::hover());
                }
            });
        });
        ui.add_space(20.0);
    });

    // ── 更多菜单（右上下拉：助记词 / 复制地址 / 备份状态 / 免手续费剩余）──
    if settings.wallet_extra.more_open {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let menu_w = 256.0_f32;
        let menu_x = (more_rect.right() - menu_w).clamp(
            screen.left() + 8.0,
            (screen.right() - menu_w - 8.0).max(screen.left() + 8.0),
        );
        let menu_y = more_rect.bottom() + 8.0;
        let menu = egui::Area::new(egui::Id::unique("wallet_more_menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(menu_x, menu_y))
            .show(&ctx, |ui| {
                egui::Frame::new()
                    .fill(theme::card_bg())
                    .stroke(Stroke::new(1.0, theme::divider()))
                    .corner_radius(12)
                    .shadow(theme::glass_shadow())
                    .inner_margin(egui::Margin::same(0))
                    .show(ui, |ui| {
                        ui.set_width(menu_w);
                        let extra = &mut settings.wallet_extra;
                        if menu_row(
                            ui,
                            menu_w,
                            Icon::KeyRound,
                            &crate::i18n::tr(
                                "WalletRecoveryPhraseLearnTitle",
                                "WalletRecoveryPhraseLearnTitle",
                            ),
                        ) {
                            extra.phrase_step = 1;
                            extra.phrase_password.clear();
                            extra.phrase_words.clear();
                            extra.phrase_copied = false;
                            extra.phrase_copy_confirm = false;
                            extra.phrase_copy_deadline = None;
                            extra.more_open = false;
                        }
                        if menu_row(ui, menu_w, Icon::Copy, "WalletCopyAddress") {
                            ui.ctx().copy_text(address.clone());
                            extra.address_copied = true;
                            extra.more_open = false;
                            note =
                                Some(crate::i18n::tr_owned("own.legacy.receiving_address_copied"));
                        }
                        // 状态块（border-t px-4 py-2.5 两行小字）
                        let (status, _) =
                            ui.allocate_exact_size(Vec2::new(menu_w, 56.0), Sense::hover());
                        ui.painter().line_segment(
                            [
                                Pos2::new(status.left(), status.top()),
                                Pos2::new(status.right(), status.top()),
                            ],
                            Stroke::new(1.0, theme::divider()),
                        );
                        widgets::text(
                            ui,
                            Pos2::new(status.left() + 16.0, status.top() + 10.0),
                            &crate::i18n::tr("WalletEncryptedBackup", "WalletEncryptedBackup"),
                            12.0,
                            theme::text_muted(),
                        );
                        widgets::text(
                            ui,
                            Pos2::new(status.left() + 68.0, status.top() + 10.0),
                            if backup_enabled {
                                "own.common.enabled"
                            } else {
                                "own.common.not_enabled"
                            },
                            12.0,
                            theme::text_primary(),
                        );
                        widgets::text(
                            ui,
                            Pos2::new(status.left() + 16.0, status.top() + 30.0),
                            &format!("今日免手续费剩余 {gasless_left} 笔"),
                            12.0,
                            theme::brand(),
                        );
                    });
            });
        // 点击菜单 / 「更多」按钮以外的地方关闭（不铺 backdrop，避免抢同帧点击）
        let menu_rect = menu.response.rect;
        if ui.ctx().input(|i| i.pointer.any_click()) {
            let outside = ui
                .ctx()
                .input(|i| i.pointer.interact_pos())
                .map_or(true, |p| !menu_rect.contains(p) && !more_rect.contains(p));
            if outside {
                settings.wallet_extra.more_open = false;
            }
        }
    }

    // ── 收款弹窗──
    // 与资料页大卡上的 QR 芯片共用同一份实现（ui::components::gram_receive）：
    // 全站统一弹窗壳（kit::modal_dialog）+ H 级二维码 + 完整地址 + 复制地址按钮，
    // 返回 true = 点了遮罩 / Esc / 标题栏或按钮条的关闭钮。
    if settings.wallet_extra.receive_open {
        let ctx = ui.ctx().clone();
        if crate::ui::components::gram_receive::show(&ctx, &address) {
            settings.wallet_extra.receive_open = false;
        }
    }

    // ── 转账弹窗──
    //
    // 两段式：
    //   1) 用户名模式先解析收款人（searchPublicChat → getUserTonWalletAddresses），
    //      结果由 App 写回 wallet_extra.send_resolved_*，本页只读；
    //   2) 解析成功后才允许点「发送」，此时才真正发 sendTonWalletTransfer。
    // 地址模式没有解析步骤，点一次就发。
    if settings.wallet_extra.send_open {
        let ctx = ui.ctx().clone();
        let modal = egui::Modal::new(egui::Id::unique("wallet_send_modal"))
            .frame(modal_frame())
            .show(&ctx, |ui| {
                ui.set_width(400.0);
                modal_title(ui, "own.common.send_gram");
                let extra = &mut settings.wallet_extra;
                let mut mode = extra.send_mode;
                if kit::segment_bar(
                    ui,
                    "wallet_send_mode",
                    &["UseProxyUsername", "WalletAddress"],
                    &mut mode,
                    360.0,
                    36.0,
                ) {
                    extra.send_mode = mode;
                    // 换收款方式 = 换收款人：旧的解析结果必须作废，否则可能把钱发给上一个人。
                    clear_recipient(extra);
                    changed = true;
                }
                ui.add_space(6.0);
                if extra.send_mode == 0 {
                    // 改用户名同样作废旧解析结果（这里只能清状态，真正的解析在 App 侧发起）。
                    if kit::text_row(
                        ui,
                        "WalletRecipient",
                        "own.common.telegram_username",
                        &mut extra.send_username,
                    ) {
                        clear_recipient(extra);
                        changed = true;
                    }
                    if extra.send_resolving {
                        paragraph(ui, "正在解析收款人…", 11.5, theme::text_faint());
                    } else if !extra.send_resolved_address.is_empty() {
                        // 地址展示：完整地址按 4 字符分组，发送用完整串（缩略只用于一行说明）。
                        let groups = crate::settings::server::ton_address_groups(
                            &extra.send_resolved_address,
                        );
                        paragraph(
                            ui,
                            &format!("收款钱包：{}", groups.join(" ")),
                            11.5,
                            theme::text_primary(),
                        );
                    }
                } else {
                    changed |=
                        kit::text_row(ui, "own.common.ton_address", "UQ…", &mut extra.send_address);
                }
                changed |= kit::text_row(ui, "own.common.amount", "0.00", &mut extra.send_amount);
                changed |= kit::text_row(
                    ui,
                    "ProfileNotes",
                    "own.common.optional_comment",
                    &mut extra.send_comment,
                );
                // 解析 / 转账失败的中文原因留在弹窗里（toast 会消失，这里要一直可见）。
                if let Some(note_text) = extra.send_note.clone() {
                    paragraph(ui, &note_text, 11.5, AMBER);
                }
                ui.add_space(2.0);
                paragraph(
                    ui,
                    &format!("可用余额：{balance} GRAM；今日剩余 {gasless_left} 笔免手续费转账。"),
                    11.5,
                    theme::text_faint(),
                );
                paragraph(
                    ui,
                    "own.settings-misc.transfers_on_the_ton_blockchain_cannot_be_reversed",
                    11.5,
                    AMBER,
                );
                // 用户名模式在解析成功前不给「发送」按钮：按钮永远做它说的事（V2），
                // 不给一个点了只会提示「还没解析」的假按钮。
                let ready = extra.send_mode == 1 || !extra.send_resolved_address.is_empty();
                let (cancel, submit) = modal_footer(
                    ui,
                    Some(if ready {
                        "WalletSend"
                    } else {
                        "解析收款人"
                    }),
                    Some(&crate::i18n::tr("Cancel", "Cancel")),
                );
                let kind = if !submit {
                    SubmitKind::None
                } else if ready {
                    SubmitKind::Send
                } else if extra.send_resolving {
                    // 解析还在飞：按钮已经是「解析收款人」，再点不能变成「发到空地址」。
                    SubmitKind::Pending
                } else {
                    // 未解析时点「解析收款人」：请求交给 App（V3：点了必须有可见结果）。
                    SubmitKind::Resolve
                };
                (cancel, kind)
            });
        let (cancel, submit) = modal.inner;
        if modal.should_close() || cancel {
            settings.wallet_extra.send_open = false;
            clear_recipient(&mut settings.wallet_extra);
        }
        match submit {
            SubmitKind::Resolve => {
                out.commands.push(SettingsCommand::ResolveWalletRecipient(
                    settings.wallet_extra.send_username.trim().to_owned(),
                ));
                note = Some(crate::i18n::tr_owned("own.settings.resolving_recipient"));
            }
            SubmitKind::Send => {
                // 金额：字符串 → nanogram 整数（不经过 f64，见 parse_gram_nanograms）。
                match crate::settings::server::parse_gram_nanograms(
                    &settings.wallet_extra.send_amount,
                ) {
                    Err(error) => {
                        note = Some(amount_error_text(error));
                    }
                    Ok(nanograms) => {
                        if nanograms <= 0 {
                            note = Some(crate::i18n::tr_owned(
                                "own.legacy.enter_a_valid_transfer_amount",
                            ));
                        } else {
                            let comment = settings.wallet_extra.send_comment.trim().to_owned();
                            let (user_id, address) = if settings.wallet_extra.send_mode == 0 {
                                (
                                    settings.wallet_extra.send_resolved_user_id,
                                    settings.wallet_extra.send_resolved_address.clone(),
                                )
                            } else {
                                (0, settings.wallet_extra.send_address.trim().to_owned())
                            };
                            out.commands.push(SettingsCommand::SendWalletTransfer {
                                user_id,
                                address,
                                nanograms,
                                comment,
                            });
                            settings.wallet_extra.send_open = false;
                            clear_recipient(&mut settings.wallet_extra);
                            note = Some(crate::i18n::tr_owned(
                                "own.legacy.transfer_request_submitted",
                            ));
                        }
                    }
                }
            }
            SubmitKind::Pending => {
                note = Some(crate::i18n::tr_owned(
                    "own.settings.resolving_recipient_please_wait",
                ));
            }
            SubmitKind::None => {}
        }
    }

    // ── 交易详情弹窗──
    let detail_index = settings.wallet_extra.tx_detail;
    if let Some(index) = detail_index {
        let txs = &settings.wallet.wallet_transactions;
        if let Some(tx) = txs.get(index) {
            let ctx = ui.ctx().clone();
            let modal = egui::Modal::new(egui::Id::unique("wallet_tx_detail_modal"))
                .frame(modal_frame())
                .show(&ctx, |ui| {
                    ui.set_width(360.0);
                    modal_title(ui, "own.common.transaction_details");
                    let amount = format!("{} GRAM", tx.amount);
                    let fee = if tx.positive {
                        crate::i18n::tr_owned("own.legacy.free_no_transfer_fee")
                    } else {
                        "0.005 GRAM".to_string()
                    };
                    let state = if tx_failed(tx) {
                        crate::i18n::tr("StarsFailed", "WalletTransferStatusFailed")
                    } else {
                        crate::i18n::tr_owned("own.common.completed")
                    };
                    let type_label = crate::i18n::tr_owned("own.common.type");
                    let amount_label = crate::i18n::tr_owned("own.common.amount");
                    let desc_label = crate::i18n::tr("Caption", "Caption");
                    let fee_label = crate::i18n::tr_owned("WalletFee");
                    let state_label = crate::i18n::tr("Gift2Status", "Gift2Status");
                    let rows: [(&str, &str); 5] = [
                        (type_label.as_str(), tx.title.as_str()),
                        (amount_label.as_str(), amount.as_str()),
                        (desc_label.as_str(), tx.subtitle.as_str()),
                        (fee_label.as_str(), fee.as_str()),
                        (state_label.as_str(), state.as_str()),
                    ];
                    detail_table(ui, &rows);
                    modal_footer(ui, None, Some(&crate::i18n::tr("Close", "Close"))).0
                });
            if modal.should_close() || modal.inner {
                settings.wallet_extra.tx_detail = None;
            }
        } else {
            settings.wallet_extra.tx_detail = None;
        }
    }

    // ── 助记词弹窗（二次确认 → 两步验证 → 词条）──
    if settings.wallet_extra.phrase_step > 0 {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let mut clipboard_remaining = None;
        if let Some(deadline) = settings.wallet_extra.phrase_copy_deadline {
            if deadline <= now {
                ui.ctx().copy_text(String::new());
                settings.wallet_extra.phrase_copy_deadline = None;
                settings.wallet_extra.phrase_copied = false;
                settings.wallet_extra.phrase_copy_confirm = false;
                note = Some(crate::i18n::tr_owned(
                    "own.legacy.mnemonic_cleared_from_the_clipboard",
                ));
            } else {
                let remaining = deadline.saturating_duration_since(now);
                clipboard_remaining = Some(remaining.as_secs() + 1);
                ui.ctx()
                    .request_repaint_after(remaining.min(Duration::from_secs(1)));
            }
        }
        let step = settings.wallet_extra.phrase_step;
        let modal = egui::Modal::new(egui::Id::unique("wallet_phrase_modal"))
            .frame(modal_frame())
            .show(&ctx, |ui| {
                ui.set_width(420.0);
                modal_title(ui, "own.settings-misc.back_up_secret_phrase");
                let extra = &mut settings.wallet_extra;
                match step {
                    1 => {
                        warning_box(
                            ui,
                            "own.common.the_recovery_phrase_gives_full_control_over_the_wallet_never_sha",
                        );
                        paragraph(
                            ui,
                            "own.settings-misc.your_12_secret_words_will_be_shown_next_make_sure_nobody_can_see",
                            12.0,
                            theme::text_muted(),
                        );
                        let (cancel, next) = modal_footer(
                            ui,
                            Some(&crate::i18n::tr(
                                "WalletRecoveryPhraseLearnButton",
                                "WalletRecoveryPhraseLearnButton",
                            )),
                            Some(&crate::i18n::tr("Cancel", "Cancel")),
                        );
                        (cancel, next)
                    }
                    2 => {
                        paragraph(
                            ui,
                            "own.common.enter_your_telegram_two_step_verification_password_to_export_the",
                            12.0,
                            theme::text_muted(),
                        );
                        changed |=
                            kit::secret_row(ui, "UseProxyPassword", "own.common.two_step_verification_password", &mut extra.phrase_password);
                        let (back, confirm) =
                            modal_footer(ui, Some(&crate::i18n::tr("OK", "OK")), Some("Back"));
                        (back, confirm)
                    }
                    _ => {
                        if extra.phrase_words.is_empty() {
                            paragraph(
                                ui,
                                "own.legacy.fetching_the_mnemonic",
                                12.0,
                                theme::text_muted(),
                            );
                            paragraph(
                                ui,
                                "own.settings-misc.if_it_does_not_appear_after_a_while_close_this_and_try_again",
                                11.0,
                                theme::text_faint(),
                            );
                        } else {
                            paragraph(
                                ui,
                                "own.common.write_these_words_down_in_order_and_keep_them_offline",
                                12.0,
                                theme::text_muted(),
                            );
                            phrase_grid(ui, &extra.phrase_words);
                            warning_box(ui, "own.settings-misc.the_secret_phrase_gives_full_control_of_your_wallet_never_share");
                        }
                        if extra.phrase_copy_confirm {
                            warning_box(ui, &format!(
                                "复制后助记词会在剪贴板中保留最多 {} 秒，随后自动清空。任何能读取剪贴板的应用都可能获取它。",
                                PHRASE_CLIPBOARD_SECONDS
                            ));
                        } else if extra.phrase_copied {
                            if let Some(seconds) = clipboard_remaining {
                                paragraph(
                                    ui,
                                    &format!("助记词已复制，将在 {seconds} 秒后清空剪贴板。"),
                                    12.0,
                                    theme::text_muted(),
                                );
                            }
                        }
                        let copy_label = crate::i18n::tr("Copy", "Copy");
                        let close_label = crate::i18n::tr("Close", "Close");
                        let back_label = crate::i18n::tr("Back", "Back");
                        let confirm_copy = crate::i18n::tr_owned("own.legacy.confirm_copy");
                        let (primary, secondary) = if extra.phrase_words.is_empty() {
                            (None, close_label.as_str())
                        } else if extra.phrase_copy_confirm {
                            (Some(confirm_copy.as_str()), back_label.as_str())
                        } else if extra.phrase_copied {
                            (None, close_label.as_str())
                        } else {
                            (Some(copy_label.as_str()), close_label.as_str())
                        };
                        let (close, copy) = modal_footer(ui, primary, Some(secondary));
                        (close, copy)
                    }
                }
            });
        let (secondary, primary) = modal.inner;
        let extra = &mut settings.wallet_extra;
        match step {
            1 => {
                if secondary {
                    extra.phrase_step = 0;
                    extra.phrase_password.clear();
                    extra.phrase_words.clear();
                    extra.phrase_copied = false;
                    extra.phrase_copy_confirm = false;
                    extra.phrase_copy_deadline = None;
                }
                if primary {
                    extra.phrase_password.clear();
                    extra.phrase_words.clear();
                    extra.phrase_copied = false;
                    extra.phrase_copy_confirm = false;
                    extra.phrase_copy_deadline = None;
                    extra.phrase_step = 2;
                }
            }
            2 => {
                if secondary {
                    extra.phrase_step = 1;
                    extra.phrase_password.clear();
                    extra.phrase_copy_confirm = false;
                    extra.phrase_copy_deadline = None;
                }
                if primary {
                    let password = std::mem::take(&mut extra.phrase_password);
                    extra.phrase_words.clear();
                    extra.phrase_copied = false;
                    extra.phrase_copy_confirm = false;
                    extra.phrase_copy_deadline = None;
                    extra.phrase_step = 3;
                    out.commands
                        .push(SettingsCommand::RequestWalletSecret(password));
                    note = Some(crate::i18n::tr_owned("own.legacy.fetching_the_mnemonic"));
                }
            }
            _ => {
                if secondary {
                    if extra.phrase_copy_confirm {
                        extra.phrase_copy_confirm = false;
                    } else {
                        if extra.phrase_copied || extra.phrase_copy_deadline.is_some() {
                            ui.ctx().copy_text(String::new());
                            note = Some(crate::i18n::tr_owned(
                                "own.legacy.mnemonic_dialog_closed_clipboard_cleared",
                            ));
                        }
                        extra.phrase_step = 0;
                        extra.phrase_words.clear();
                        extra.phrase_password.clear();
                        extra.phrase_copied = false;
                        extra.phrase_copy_confirm = false;
                        extra.phrase_copy_deadline = None;
                    }
                }
                if primary && !extra.phrase_words.is_empty() {
                    if extra.phrase_copy_confirm {
                        let phrase = extra.phrase_words.join(" ");
                        ui.ctx().copy_text(phrase);
                        extra.phrase_copy_confirm = false;
                        extra.phrase_copied = true;
                        extra.phrase_copy_deadline =
                            Some(Instant::now() + Duration::from_secs(PHRASE_CLIPBOARD_SECONDS));
                        note = Some(format!(
                            "助记词已复制，将在 {PHRASE_CLIPBOARD_SECONDS} 秒后清空剪贴板"
                        ));
                    } else if !extra.phrase_copied {
                        extra.phrase_copy_confirm = true;
                    }
                }
            }
        }
        if modal.should_close() {
            if extra.phrase_copied || extra.phrase_copy_deadline.is_some() {
                ui.ctx().copy_text(String::new());
                note = Some(crate::i18n::tr_owned(
                    "own.legacy.mnemonic_dialog_closed_clipboard_cleared",
                ));
            }
            extra.phrase_step = 0;
            extra.phrase_words.clear();
            extra.phrase_password.clear();
            extra.phrase_copied = false;
            extra.phrase_copy_confirm = false;
            extra.phrase_copy_deadline = None;
        }
    }

    out.changed = changed;
    out.note = note;
    out
}
