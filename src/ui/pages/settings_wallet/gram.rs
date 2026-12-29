//! Stars 页与 Gram 收入页：
//! 头部主视觉、充值 / 提现操作行、方向 Tabs + 交易列表与充值 / 提现弹窗。

use eframe::egui::{self, Align, Color32, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::settings::Settings;
use crate::theme;
use crate::ui::components::diamond;
use crate::ui::components::icons::Icon;
use crate::ui::components::settings_kit::{self as kit, PageOutcome, SettingsCommand};
use crate::ui::components::star3d_view;
use crate::ui::components::wallet_card;
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsPage;

use super::star_detail;
use super::transactions::{transaction_rows, TxUnit};
use super::types::{
    centered, detail_page_body, form_field, format_gram, format_stars, modal_footer, modal_frame,
    modal_title, paragraph, plan_list, text_link, GREEN,
};

// ── Stars───────────────────────────

pub fn stars_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    settings.wallet_extra.ensure_seeded();
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;

    let mut header_refresh = false;
    out.back = kit::page_header(
        ui,
        &crate::i18n::tr("MenuTelegramStars", "MenuTelegramStars"),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
            header_refresh = kit::icon_button(
                ui,
                rect,
                "stars_header_refresh",
                Icon::RotateCcw,
                theme::text_muted(),
            );
        },
    );
    if header_refresh {
        out.commands
            .push(SettingsCommand::RefreshPage(SettingsPage::Stars));
        note = Some(crate::i18n::tr_owned("own.legacy.refreshing_stars"));
    }

    let balance = settings.wallet.stars_balance;
    let star_txs = settings.wallet.star_transactions.clone();
    let updated = settings.wallet_extra.stars_updated.clone();
    // 提现入口：余额为正 **并且** 达到 TDLib 的最低提现额
    // （option `star_withdrawal_count_min`，常见 1000）才出现。
    let withdraw_min = settings.wallet_extra.stars_withdraw_min;
    let withdraw_max = settings.wallet_extra.stars_withdraw_max;
    let can_withdraw = balance > 0 && (withdraw_min == 0 || balance >= withdraw_min);
    let mut scroll_to_tx = false;
    let mut open_topup = false;
    let mut open_withdraw = false;

    detail_page_body(ui, "stars_page_scroll", |ui| {
        // ── A. 头部主视觉（section px-6 pt-7 pb-6 text-center，无卡片底）──
        let updated_h = if updated.is_empty() { 0.0 } else { 20.0 };
        let withdraw_h = if can_withdraw { 56.0 } else { 0.0 };
        let hero_h = 28.0
            + 156.0
            + 4.0
            + 40.0
            + 4.0
            + 20.0
            + 2.0
            + 18.0
            + updated_h
            + 20.0
            + 48.0
            + withdraw_h
            + 24.0;
        let (hero, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), hero_h), Sense::hover());
        let cx = hero.center().x;
        let mut y = hero.top() + 28.0;
        let star_box = Rect::from_min_size(Pos2::new(cx - 78.0, y), Vec2::splat(156.0));
        // 3D 金星：拖拽、点击翻转、回弹、待机与呼吸星芒。
        star3d_view::show(ui, star_box);
        y += 156.0 + 4.0;
        centered(
            ui,
            cx,
            y,
            &format_stars(balance),
            32.0,
            theme::text_primary(),
        );
        y += 40.0 + 4.0;
        centered(
            ui,
            cx,
            y,
            &crate::i18n::tr("StarsYourBalance", "StarsYourBalance"),
            14.0,
            theme::text_muted(),
        );
        y += 20.0 + 2.0;
        centered(
            ui,
            cx,
            y,
            "own.common.used_for_gifts_reactions_and_subscriptions",
            13.0,
            theme::text_faint(),
        );
        y += 18.0;
        if !updated.is_empty() {
            y += 4.0;
            centered(
                ui,
                cx,
                y,
                &format!("更新于 {updated}"),
                11.0,
                theme::text_faint(),
            );
            y += 16.0;
        }
        y += 20.0;
        let inner_w = hero.width() - 48.0;
        let left = hero.left() + 24.0;
        let half = (inner_w - 8.0) * 0.5;
        let topup_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(half, 48.0));
        let history_rect =
            Rect::from_min_size(Pos2::new(left + half + 8.0, y), Vec2::new(half, 48.0));
        open_topup = kit::action_button_at(
            ui,
            topup_rect,
            "stars_topup",
            &crate::i18n::tr("StarsBuyMore", "StarsBuyMore"),
            true,
        );
        scroll_to_tx = kit::action_button_at(
            ui,
            history_rect,
            "stars_history",
            &crate::i18n::tr("MonetizationTransactions", "MonetizationTransactions"),
            false,
        );
        y += 48.0;
        if can_withdraw {
            y += 8.0;
            let withdraw_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(inner_w, 48.0));
            // 里提现入口的文案是 `BotStarsButtonWithdrawUntil`（Withdraw via Fragment）。
            open_withdraw = kit::action_button_at(
                ui,
                withdraw_rect,
                "stars_withdraw",
                &crate::i18n::tr("BotStarsButtonWithdrawUntil", "BotStarsButtonWithdrawUntil"),
                false,
            );
        }

        // ── B. 交易区：方向 Tabs（品牌实心胶囊）+ 交易列表 ──
        ui.add_space(8.0);
        if scroll_to_tx {
            let anchor =
                Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 40.0));
            ui.scroll_to_rect(anchor, Some(Align::TOP));
        }
        let mut filter = settings.wallet_extra.stars_tx_filter;
        let star_filters = [
            crate::i18n::tr("StarsTransactionsAll", "StarsTransactionsAll"),
            crate::i18n::tr("StarsTransactionsIncoming", "StarsTransactionsIncoming"),
            crate::i18n::tr("StarsTransactionsOutgoing", "StarsTransactionsOutgoing"),
        ];
        let star_filter_refs: Vec<&str> = star_filters.iter().map(String::as_str).collect();
        if kit::segment_bar(
            ui,
            "stars_tx_tabs",
            &star_filter_refs,
            &mut filter,
            360.0,
            40.0,
        ) {
            settings.wallet_extra.stars_tx_filter = filter;
        }
        ui.add_space(12.0);
        if let Some(id) = transaction_rows(
            ui,
            &star_txs,
            filter,
            TxUnit::Stars,
            "own.common.no_transactions_yet_2",
            "own.common.no_matching_transactions",
        ) {
            settings.wallet_extra.stars_detail_id = id;
        }
        ui.add_space(12.0);
        if settings.wallet.stars_has_more {
            ui.vertical_centered(|ui| {
                if kit::button(
                    ui,
                    &crate::i18n::tr("ShowMore", "own.common.load_more"),
                    false,
                ) {
                    out.commands.push(SettingsCommand::LoadMoreStars);
                }
            });
        }
    });

    if open_topup {
        settings.wallet_extra.stars_topup_open = true;
    }
    if open_withdraw {
        settings.wallet_extra.stars_withdraw_open = true;
    }

    // ── 充值弹窗（ModalDialog topUpOpen：只列 getStarPaymentOptions 返回的档位）──
    if settings.wallet_extra.stars_topup_open {
        let ctx = ui.ctx().clone();
        let plans = settings.wallet_extra.stars_plans.clone();
        let show_all = settings.wallet_extra.stars_show_all;
        let has_additional = plans.iter().any(|plan| plan.additional);
        let mut toggle = false;
        let mut selected = settings.wallet_extra.stars_selected_plan;
        let mut purchase = false;
        let modal = egui::Modal::new(egui::Id::unique("stars_topup_modal"))
            .frame(modal_frame())
            .show(&ctx, |ui| {
                ui.set_width(512.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                modal_title(ui, "own.common.buy_stars");
                let visible: Vec<&crate::settings::wallet::StarPlan> = plans
                    .iter()
                    .filter(|plan| show_all || !plan.additional)
                    .collect();
                if visible.is_empty() && !settings.wallet_extra.stars_plans_loaded {
                    // 档位还在拉：先给指示器，别直接报「没有可用支付渠道」。
                    let (rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
                    widgets::spinner_at(
                        ui,
                        Rect::from_center_size(
                            Pos2::new(rect.center().x - 30.0, rect.center().y),
                            Vec2::splat(16.0),
                        ),
                    );
                    widgets::text(
                        ui,
                        Pos2::new(rect.center().x - 14.0, rect.center().y - 8.0),
                        "own.settings-misc.loading_top_up_options",
                        12.0,
                        theme::text_faint(),
                    );
                } else if visible.is_empty() {
                    let (rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
                    centered(
                        ui,
                        rect.center().x,
                        rect.center().y - 7.0,
                        "own.common.no_payment_options_are_available_in_this_region",
                        12.0,
                        theme::text_faint(),
                    );
                } else if let Some(index) = plan_list(ui, &visible, selected) {
                    selected = Some(index);
                }
                if has_additional {
                    ui.add_space(12.0);
                    toggle = text_link(
                        ui,
                        if show_all {
                            "own.common.show_fewer_options"
                        } else {
                            "own.common.show_all_options"
                        },
                        theme::brand(),
                    );
                }
                ui.add_space(12.0);
                paragraph(
                    ui,
                    "own.settings-misc.choose_a_top_up_option_and_tap_buy_payment_is_handled_by_telegra",
                    11.0,
                    theme::text_faint(),
                );
                let (buy, close) = modal_footer(ui, Some("own.settings-misc.buy"), Some("Close"));
                purchase = buy;
                close
            });
        settings.wallet_extra.stars_selected_plan = selected;
        if modal.should_close() || modal.inner && !purchase {
            settings.wallet_extra.stars_topup_open = false;
        }
        if purchase {
            if let Some(index) = selected {
                let visible: Vec<&crate::settings::wallet::StarPlan> = plans
                    .iter()
                    .filter(|plan| show_all || !plan.additional)
                    .collect();
                if let Some(plan) = visible.get(index) {
                    out.commands.push(SettingsCommand::PurchaseStars {
                        currency: plan.currency.clone(),
                        amount: plan.amount,
                        stars: i64::from(plan.stars),
                    });
                    settings.wallet_extra.stars_topup_open = false;
                    note = Some(crate::i18n::tr_owned(
                        "own.legacy.creating_the_telegram_payment",
                    ));
                }
            } else {
                note = Some(crate::i18n::tr_owned("own.legacy.choose_a_top_up_amount"));
            }
        }
        if toggle {
            settings.wallet_extra.stars_show_all = !show_all;
            settings.wallet_extra.stars_selected_plan = None;
        }
    }

    // ── 提现弹窗（ModalDialog withdrawOpen：数量 + 两步验证密码）──
    if settings.wallet_extra.stars_withdraw_open {
        let ctx = ui.ctx().clone();
        // 壳走全站统一弹窗（kit::modal_dialog）；文案取 提现流程的真 key：
        // 标题 BotStarsButtonWithdrawUntil / 数量占位 BotStarsWithdrawPlaceholder /
        // 密码字段 LoginPassword / 密码提示 PleaseEnterCurrentPasswordWithdraw / 按钮 OK、Close。
        let title = crate::i18n::tr("BotStarsButtonWithdrawUntil", "BotStarsButtonWithdrawUntil");
        let amount_label = crate::i18n::tr("BotStarsWithdrawPlaceholder", "输入提现金额");
        let password_label = crate::i18n::tr("LoginPassword", "UseProxyPassword");
        let password_hint =
            crate::i18n::tr("PleaseEnterCurrentPasswordWithdraw", "请输入密码以完成提现");
        let ok_label = crate::i18n::tr("OK", "OK");
        let close_label = crate::i18n::tr("Close", "Close");
        let extra = &mut settings.wallet_extra;
        let modal = kit::modal_dialog(
            &ctx,
            "stars_withdraw",
            &title,
            448.0,
            |ui| {
                paragraph(
                    ui,
                    &format!("可提现 {} 个 Stars", format_stars(balance)),
                    12.0,
                    theme::text_muted(),
                );
                ui.add_space(8.0);
                changed |= form_field(
                    ui,
                    &amount_label,
                    "",
                    &mut extra.stars_withdraw_amount,
                    false,
                );
                // 起提额 / 封顶：的 BotStarsWithdrawMinLimit 带 `**` 粗体标记与 {0}
                // 占位（直接渲染会露星号），这里保留仓库自有中文，见 docs/changes。
                if withdraw_min > 0 {
                    paragraph(
                        ui,
                        &format!("单次至少提现 {} 个 Stars", format_stars(withdraw_min)),
                        11.0,
                        theme::text_faint(),
                    );
                }
                if withdraw_max > 0 {
                    paragraph(
                        ui,
                        &format!("单次最多提现 {} 个 Stars", format_stars(withdraw_max)),
                        11.0,
                        theme::text_faint(),
                    );
                }
                ui.add_space(4.0);
                changed |= form_field(
                    ui,
                    &password_label,
                    "",
                    &mut extra.stars_withdraw_password,
                    true,
                );
                paragraph(ui, &password_hint, 11.0, theme::text_faint());
                ui.add_space(4.0);
                paragraph(
                    ui,
                    "own.common.the_withdrawal_page_opens_in_your_system_browser",
                    11.0,
                    theme::text_faint(),
                );
            },
            Some(|ui: &mut Ui| -> kit::ModalChoice {
                if kit::button(ui, &ok_label, true) {
                    kit::ModalChoice::Primary
                } else if kit::button(ui, &close_label, false) {
                    kit::ModalChoice::Close
                } else {
                    kit::ModalChoice::None
                }
            }),
        );
        let submit = modal.primary;
        if modal.closed {
            settings.wallet_extra.stars_withdraw_open = false;
            settings.wallet_extra.stars_withdraw_password.clear();
        }
        if submit {
            let stars = settings
                .wallet_extra
                .stars_withdraw_amount
                .trim()
                .parse::<i64>()
                .unwrap_or(0);
            let min = settings.wallet_extra.stars_withdraw_min as i64;
            let max = settings.wallet_extra.stars_withdraw_max as i64;
            if stars <= 0 || stars > i64::from(balance) {
                note = Some(crate::i18n::tr_owned(
                    "own.legacy.enter_a_valid_withdrawal_amount_within_your_balance",
                ));
            } else if min > 0 && stars < min {
                note = Some(format!("单次至少提现 {min} 个 Stars"));
            } else if max > 0 && stars > max {
                note = Some(format!("单次最多提现 {max} 个 Stars"));
            } else {
                let password = std::mem::take(&mut settings.wallet_extra.stars_withdraw_password);
                out.commands
                    .push(SettingsCommand::RequestStarWithdrawal { stars, password });
                settings.wallet_extra.stars_withdraw_open = false;
                note = Some(crate::i18n::tr_owned(
                    "own.legacy.fetching_the_withdrawal_link",
                ));
            }
        }
    }

    // ── 交易详情弹窗（点列表任意一笔：插图 + 金额 + 明细表 + 交易号复制）──
    if !settings.wallet_extra.stars_detail_id.is_empty() {
        let id = settings.wallet_extra.stars_detail_id.clone();
        match settings
            .wallet
            .star_transactions
            .iter()
            .find(|tx| tx.tx_id == id)
        {
            Some(tx) => {
                let ctx = ui.ctx().clone();
                let outcome = star_detail::show(&ctx, tx);
                if outcome.copied {
                    ctx.copy_text(tx.tx_id.clone());
                    crate::ui::components::toast::success(crate::i18n::tr(
                        "StarsTransactionIDCopied",
                        "交易号已复制到剪贴板",
                    ));
                }
                if outcome.closed {
                    settings.wallet_extra.stars_detail_id.clear();
                }
            }
            None => settings.wallet_extra.stars_detail_id.clear(),
        }
    }

    out.changed = changed;
    out.note = note;
    out
}

// ── Gram 收入─────────────────

pub fn gram_revenue_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    settings.wallet_extra.ensure_seeded();
    let mut out = PageOutcome::default();
    let mut note: Option<String> = None;

    let mut header_refresh = false;
    out.back = kit::page_header(ui, "GramEarnings", |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
        header_refresh = kit::icon_button(
            ui,
            rect,
            "gram_header_refresh",
            Icon::RotateCcw,
            theme::text_muted(),
        );
    });
    if header_refresh {
        out.commands
            .push(SettingsCommand::RefreshPage(SettingsPage::GramRevenue));
        note = Some(crate::i18n::tr_owned("own.legacy.refreshing_gram_earnings"));
    }

    let balance_raw = settings.wallet.gram_revenue.clone();
    let total_raw = settings.wallet_extra.revenue_total.clone();
    let usd_rate = settings.wallet_extra.revenue_usd_rate;
    let enabled = settings.wallet_extra.revenue_enabled;
    let revenue_txs = settings.wallet_extra.revenue_txs.clone();
    let mut open_withdraw = false;
    let mut refresh_clicked = false;

    detail_page_body(ui, "gram_revenue_page_scroll", |ui| {
        // ── A. 头部主视觉：3D 钻石 + 未提现余额 ──
        let balance = format_gram(&balance_raw);
        let balance_gram: f64 = balance_raw.trim().parse().unwrap_or(0.0);
        let total = format_gram(&total_raw);
        let usd = wallet_card::fiat_label(balance_gram, usd_rate);
        let hero_h =
            32.0 + 124.0 + 8.0 + 40.0 + 4.0 + 20.0 + 2.0 + 18.0 + 20.0 + 48.0 + 12.0 + 20.0 + 24.0;
        let (hero, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), hero_h), Sense::hover());
        let cx = hero.center().x;
        let mut y = hero.top() + 32.0;
        let diamond_box = Rect::from_min_size(Pos2::new(cx - 62.0, y), Vec2::splat(124.0));
        let diamond_rect =
            Rect::from_center_size(diamond_box.center(), diamond::size_for_width(112.0));
        // 只贴钻石本体：diamond::paint 会多画一层灰色底部投影，主视觉是透明背景上的 3D 钻石。
        let diamond_tex = diamond::texture(ui.ctx(), diamond::DiamondForm::Blue);
        ui.painter().image(
            diamond_tex.id(),
            diamond_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        y += 124.0 + 8.0;
        centered(ui, cx, y, &balance, 32.0, theme::text_primary());
        y += 40.0 + 4.0;
        centered(ui, cx, y, "未提现余额", 14.0, theme::text_muted());
        y += 20.0 + 2.0;
        let earned_line = match usd {
            Some(usd) => format!("总收益 {total} Gram · {usd}"),
            None => format!("总收益 {total} Gram"),
        };
        centered(ui, cx, y, &earned_line, 13.0, theme::text_faint());
        y += 18.0 + 20.0;
        let inner_w = hero.width() - 48.0;
        let left = hero.left() + 24.0;
        if enabled {
            let half = (inner_w - 8.0) * 0.5;
            let withdraw_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(half, 48.0));
            let refresh_rect =
                Rect::from_min_size(Pos2::new(left + half + 8.0, y), Vec2::new(half, 48.0));
            open_withdraw = kit::action_button_at(
                ui,
                withdraw_rect,
                "gram_withdraw",
                "own.common.withdraw",
                true,
            );
            refresh_clicked = kit::action_button_at(
                ui,
                refresh_rect,
                "gram_refresh",
                "own.common.refresh",
                false,
            );
        } else {
            let refresh_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(inner_w, 48.0));
            refresh_clicked = kit::action_button_at(
                ui,
                refresh_rect,
                "gram_refresh",
                "own.common.refresh",
                false,
            );
        }
        y += 48.0 + 12.0;
        // withdrawal_enabled 状态行（mt-3：6px 圆点 + 13px 文案）
        let state_color = if enabled { GREEN } else { theme::text_muted() };
        let state_text = if enabled {
            crate::i18n::tr_owned("own.common.withdrawals_are_available")
        } else {
            crate::i18n::tr_owned("own.common.withdrawals_are_not_available_yet")
        };
        let state_galley = ui.painter().layout_no_wrap(
            state_text.to_owned(),
            FontId::proportional(13.0),
            state_color,
        );
        let state_w = 14.0 + state_galley.size().x;
        let state_x = cx - state_w * 0.5;
        ui.painter()
            .circle_filled(Pos2::new(state_x + 3.0, y + 9.0), 3.0, state_color);
        ui.painter().galley(
            Pos2::new(state_x + 14.0, y + 9.0 - state_galley.size().y * 0.5),
            state_galley,
            state_color,
        );

        // ── B. 交易区：方向 Tabs（品牌实心胶囊）+ 交易列表 ──
        let mut filter = settings.wallet_extra.revenue_tx_filter;
        if kit::segment_bar(
            ui,
            "gram_tx_tabs",
            &[
                "StarsTransactionsAll",
                "ChannelAffiliateProgramProgramsSortRevenue",
                "StarsTransactionsOutgoing",
            ],
            &mut filter,
            360.0,
            40.0,
        ) {
            settings.wallet_extra.revenue_tx_filter = filter;
        }
        ui.add_space(12.0);
        // Gram 收入页的流水只读：点击不弹详情（TDLib 没有 Gram 交易详情接口）。
        let _ = transaction_rows(
            ui,
            &revenue_txs,
            filter,
            TxUnit::Gram,
            "own.common.no_transactions_yet",
            "own.common.no_transactions_yet",
        );
    });

    if open_withdraw {
        settings.wallet_extra.revenue_withdraw_open = true;
    }
    if refresh_clicked {
        out.commands
            .push(SettingsCommand::RefreshPage(SettingsPage::GramRevenue));
        note = Some(crate::i18n::tr_owned("own.legacy.refreshing_gram_earnings"));
    }

    // ── 提现说明弹窗（withdrawOpen：TDLib 无 Gram 提现接口，只展示 Fragment 说明）──
    if settings.wallet_extra.revenue_withdraw_open {
        let ctx = ui.ctx().clone();
        let modal = egui::Modal::new(egui::Id::unique("gram_withdraw_modal"))
            .frame(modal_frame())
            .show(&ctx, |ui| {
                ui.set_width(512.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                modal_title(ui, "own.common.withdraw_gram");
                let (icon_row, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 80.0), Sense::hover());
                let diamond_rect =
                    Rect::from_center_size(icon_row.center(), diamond::size_for_width(64.0));
                diamond::paint(
                    ui.painter(),
                    ui.ctx(),
                    diamond::DiamondForm::Blue,
                    diamond_rect,
                );
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::tr_owned("own.common.gram_earnings_are_withdrawn_through_fragment"))
                                .size(14.0)
                                .color(theme::text_primary()),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::tr_owned("own.common.this_page_only_shows_revenue_statistics_the_actual_withdrawal_is"))
                                .size(13.0)
                                .color(theme::text_faint()),
                        )
                        .wrap(),
                    );
                });
                let (_, close) = modal_footer(ui, None, Some("Close"));
                close
            });
        if modal.should_close() || modal.inner {
            settings.wallet_extra.revenue_withdraw_open = false;
        }
    }

    out.note = note;
    out
}
