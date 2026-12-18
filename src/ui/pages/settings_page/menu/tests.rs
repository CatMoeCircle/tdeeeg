//! 设置主页菜单可见性单测（menu 的子模块，直接用 MenuItem 私有构造函数）。

use eframe::egui::Color32;

use crate::data::settings_page::SettingsPage;
use crate::i18n;
use crate::settings::Settings;
use crate::ui::components::icons::Icon;

use super::{groups, join_segments, menu_item_visible, menu_subtitle, MenuBalance, MenuItem, Seg};

fn balance_item(balance: MenuBalance) -> MenuItem {
    let (page, tg) = match balance {
        MenuBalance::Wallet => (
            SettingsPage::Wallet,
            crate::ui::components::tg_icons::TgIcon::GramColored,
        ),
        MenuBalance::Stars => (
            SettingsPage::Stars,
            crate::ui::components::tg_icons::TgIcon::StarColored,
        ),
        MenuBalance::GramRevenue => (
            SettingsPage::GramRevenue,
            crate::ui::components::tg_icons::TgIcon::GramEarnings,
        ),
    };
    MenuItem::balance("", Icon::Star, balance, page, tg)
}

#[test]
fn balance_entries_hide_when_empty() {
    let mut settings = Settings::default();
    let wallet = balance_item(MenuBalance::Wallet);
    let stars = balance_item(MenuBalance::Stars);
    let revenue = balance_item(MenuBalance::GramRevenue);

    // 默认空余额：钱包 / Gram 收入隐藏，Stars 始终显示
    assert!(!menu_item_visible(&wallet, &settings));
    assert!(menu_item_visible(&stars, &settings));
    assert!(!menu_item_visible(&revenue, &settings));

    // 拉取失败留下的 "0" / "0.00" 也视为空
    settings.wallet.gram_balance = "0.00".to_owned();
    settings.wallet.gram_revenue = "0".to_owned();
    assert!(!menu_item_visible(&wallet, &settings));
    assert!(!menu_item_visible(&revenue, &settings));

    // 有余额：三个入口都出现
    settings.wallet.gram_balance = "12.34".to_owned();
    settings.wallet.stars_balance = 100;
    settings.wallet.gram_revenue = "0.5".to_owned();
    assert!(menu_item_visible(&wallet, &settings));
    assert!(menu_item_visible(&stars, &settings));
    assert!(menu_item_visible(&revenue, &settings));
}

#[test]
fn non_balance_entries_always_visible() {
    let settings = Settings::default();
    let nav = MenuItem::nav(
        "",
        &[],
        Icon::User,
        Color32::WHITE,
        SettingsPage::EditProfile,
    );
    let action = MenuItem::action("", &[], Icon::Star, Color32::WHITE);
    assert!(menu_item_visible(&nav, &settings));
    assert!(menu_item_visible(&action, &settings));
}

#[test]
fn subtitle_segments_join_with_comma() {
    // 副标题是翻译键拼装的结果：段间固定 ", "。
    assert_eq!(join_segments(&[]), "");
    assert_eq!(join_segments(&[Seg::Lit("a")]), "a");
    assert_eq!(join_segments(&[Seg::Lit("a"), Seg::Lit("b")]), "a, b");
    assert_eq!(
        join_segments(&[Seg::Lit("@tdeeeg"), Seg::Uni("Username", "用户名")]),
        "@tdeeeg, Username"
    );
}

#[test]
fn menu_subtitle_follows_settings_state() {
    // 语言行显示当前语言名；AI / 翻译关闭时副标题是「已关闭」；其余行用拼装串。
    let mut settings = Settings::default();
    let language = MenuItem::nav("", &[], Icon::Globe, Color32::WHITE, SettingsPage::Language);
    assert_eq!(
        menu_subtitle(&language, &settings),
        settings.language.label()
    );

    let ai = MenuItem::nav(
        "",
        &[Seg::Own("aiSettings.listSubtitle", "供应商与模型")],
        Icon::Sparkles,
        Color32::WHITE,
        SettingsPage::Ai,
    );
    settings.ai.enabled = false;
    assert_eq!(menu_subtitle(&ai, &settings), "已关闭");
    settings.ai.enabled = true;
    assert!(!menu_subtitle(&ai, &settings).is_empty());
}

#[test]
fn subtitle_segments_fall_back_to_english_without_pack() {
    // 单测环境没有加载语言包：语言包 key 落到打包英文（unigram-en），自有 key 落到
    // assets/locales/en.json —— 证明副标题是按翻译键拼的，不是写死的中文。
    assert_eq!(
        join_segments(&[
            Seg::Uni("FirstNameSmall", "名字"),
            Seg::Uni("Username", "用户名"),
        ]),
        "First name, Username"
    );
    // 自有 key 走文案层：没切过语言时默认 zh-CN，所以取到中文；
    // 这正是「键存在、按当前语言取值」的证据。
    assert_eq!(
        Seg::Own("settingsList.myFolders", "我的文件夹").text(),
        i18n::web("settingsList.myFolders", "我的文件夹")
    );
    assert!(!i18n::web("settingsList.myFolders", "").is_empty());
}

#[test]
fn official_group_is_never_removed_and_developer_group_only_exists_in_debug() {
    let visible = groups(false);
    assert!(
        visible
            .iter()
            .flatten()
            .any(|item| item.title == "TDEEEG 官方群组"),
        "官方群组应始终存在，不能因为隐藏开发者选项被 pop 掉"
    );
    let with_toggle = groups(true);
    assert!(with_toggle
        .iter()
        .flatten()
        .any(|item| item.title == "TDEEEG 官方群组"));
    // SettingsPage::Developer 只在 debug 构建存在（H8）；release 的 --all-targets
    // 也要能编译这份单测，所以按 profile 分别断言。
    #[cfg(debug_assertions)]
    {
        assert!(
            !visible
                .iter()
                .flatten()
                .any(|item| item.page == Some(SettingsPage::Developer)),
            "未开启 debug_mode 时不显示开发者选项"
        );
        assert!(
            with_toggle
                .iter()
                .flatten()
                .any(|item| item.page == Some(SettingsPage::Developer)),
            "开启 debug_mode 后显示开发者选项"
        );
    }
    #[cfg(not(debug_assertions))]
    {
        assert!(
            !with_toggle
                .iter()
                .flatten()
                .any(|item| item.title == "开发者选项"),
            "开发者选项只编译进 debug 构建（H8）"
        );
    }
}
