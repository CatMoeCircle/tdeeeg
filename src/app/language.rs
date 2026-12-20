//! Language-pack discovery, download and localization updates.

use super::*;

use crate::tdlib::api::td_api as td;

impl App {
    pub(super) fn builtin_index_for_pack(pack_id: &str) -> Option<usize> {
        (0..crate::settings::LANGUAGES.len())
            .find(|index| crate::settings::pack_id_for_index(*index) == pack_id)
    }

    /// 语言包列表 + TDLib 当前语言：TDLib 参数提交后调一次（重建客户端会重置）。
    ///
    /// 本地列表先用着，联网后替换成
    /// `getLocalizationTargetInfo` 的语言包列表；同时把语言包 id 同步给 TDLib，
    /// 让服务端本地化文案与客户端保持一致。
    pub(super) fn ensure_language_packs(&mut self) {
        if self.mock || self.lang_list_requested || self.tdlib.is_none() {
            return;
        }
        self.lang_list_requested = true;
        self.send(
            td::set_option("localization_target".to_owned())
                .value(td::OptionValue::optionValueString {
                    value: "unigram".to_owned(),
                })
                .with_extra("lang_target"),
        );
        self.set_tdlib_language_pack(self.settings.language.effective_pack_id().as_str());
        self.send(td::get_localization_target_info(false).with_extra("lang_packs"));
    }

    /// 把当前语言包 id 写给 TDLib。
    pub(super) fn set_tdlib_language_pack(&self, pack_id: &str) {
        if self.tdlib.is_none() {
            return;
        }
        self.send(
            td::set_option("language_pack_id".to_owned())
                .value(td::OptionValue::optionValueString {
                    value: pack_id.to_owned(),
                })
                .with_extra("lang_pack_id"),
        );
    }

    /// 切换界面语言：本地有包立刻生效；没有就先回退英文，再去 TDLib 下载。
    ///
    /// 先应用已有缓存（离线也能切）
    /// 再在线补齐当前语言包；`I18n::set_pack` 是全局的，下一帧全站重绘。
    pub(super) fn apply_language(&mut self, pack_id: String, native_name: String) {
        if let Some(index) = Self::builtin_index_for_pack(&pack_id) {
            self.settings.language.index = index;
        }
        self.settings.language.pack_id = pack_id.clone();
        self.settings.language.native_name = native_name.clone();
        self.set_tdlib_language_pack(&pack_id);
        // 先切文案层，再换语言包：两者一起生效，下一帧全站重绘。
        self.i18n.set_pack_locale(&pack_id);
        match crate::i18n::load_pack(&self.data_dir, &pack_id) {
            Some(pack) => {
                let legacy_cache = pack.plurals.is_empty();
                self.i18n.set_pack(pack);
                let text = crate::i18n::tr_named(
                    "own.common.switched_to_name",
                    &[("name", &native_name)],
                );
                crate::ui::components::toast::success(text);
                if legacy_cache {
                    // 旧版平面缓存没有复数六形态：先照常显示，再静默补拉当前包。
                    self.request_language_pack(pack_id, native_name, true);
                }
            }
            None => {
                // 没缓存：先清空覆盖，让语言包 key 走打包英文兜底（不残留上一门语言），
                // 再在线拉取；下载完成会自动应用。
                self.i18n.set_pack(crate::i18n::LanguagePack::default());
                self.request_language_pack(pack_id, native_name, false);
            }
        }
        // 语言切换后重算数据层缓存文案（在线状态 / 联系人 / 分组栏 / 资料页状态行）。
        self.relocalize_cached_texts();
        // 收藏夹标题由客户端本地化生成（TDLib 下发的是自己的名字），也要跟着换。
        self.chats.relocalize_saved();
    }

    /// 在线下载语言包：`synchronizeLanguagePack` 触发服务端同步，
    /// `getLanguagePackStrings` 拉全量字符串（keys 空 = 全部）。
    pub(super) fn request_language_pack(
        &mut self,
        pack_id: String,
        native_name: String,
        quiet: bool,
    ) {
        if self.tdlib.is_none() || self.mock {
            if !quiet {
                crate::ui::components::toast::warning(crate::i18n::tr_named(
                    "own.appdata.not_connected_to_telegram_the_native_name_language_pack_can_t_be",
                    &[("native_name", &native_name)],
                ));
            }
            return;
        }
        if self.lang_pack_pending.is_some() {
            return;
        }
        self.lang_pack_pending = Some(pack_id.clone());
        // synchronizeLanguagePack 的失败不致命：TDLib 本地已有字符串时照样能读出来。
        self.send(
            td::synchronize_language_pack(pack_id.clone())
                .with_extra(&format!("lang_sync:{pack_id}")),
        );
        self.send(
            td::get_language_pack_strings(pack_id.clone(), Vec::new())
                .with_extra(&format!("lang_pack:{pack_id}")),
        );
        if !quiet {
            crate::ui::components::toast::info(format!("正在下载 {native_name} 语言包…"));
        }
    }

    pub(super) fn handle_language_action(&mut self, action: LanguageAction) {
        match action {
            LanguageAction::Refresh => {
                self.lang_list_requested = false;
                self.lang_packs = crate::i18n::load_packs(&self.data_dir);
                if self.lang_packs.is_empty() {
                    self.lang_packs = crate::i18n::builtin_packs(&self.data_dir);
                }
                self.ensure_language_packs();
                crate::ui::components::toast::info("正在刷新语言包列表…");
            }
            LanguageAction::Apply {
                pack_id,
                native_name,
            } => self.apply_language(pack_id, native_name),
        }
    }

    /// getLocalizationTargetInfo 的回复：刷新语言页列表并写回 packs.json。
    pub(super) fn on_language_packs(&mut self, update: &Value) {
        self.on_language_packs_legacy(update);
    }

    /// JSON 实现：读 language_packs 数组。
    fn on_language_packs_legacy(&mut self, update: &Value) {
        let Some(list) = update.get("language_packs").and_then(Value::as_array) else {
            return;
        };
        let packs = crate::i18n::packs_from_tdlib(list, &self.data_dir);
        self.apply_language_packs(packs);
    }

    fn apply_language_packs(&mut self, packs: Vec<LangPackInfo>) {
        if packs.is_empty() {
            return;
        }
        if let Err(e) = crate::i18n::save_packs(&self.data_dir, &packs) {
            eprintln!("[i18n] 保存语言包列表失败: {e}");
        }
        self.lang_packs = packs;
        // 当前语言还没缓存（新装机 / 换机器）：静默补一份
        let current = self.settings.language.effective_pack_id();
        let installed = self
            .lang_packs
            .iter()
            .any(|pack| pack.id == current && pack.is_installed);
        let cached = crate::i18n::load_pack(&self.data_dir, &current);
        let missing = !installed && cached.is_none();
        let legacy_cache = cached.as_ref().is_some_and(|pack| pack.plurals.is_empty());
        if current != "en" && (missing || legacy_cache) {
            let name = self.settings.language.label().to_string();
            self.request_language_pack(current, name, true);
        }
    }

    /// getLanguagePackStrings 的回复：写本地缓存，当前语言立即应用。
    pub(super) fn on_language_pack_strings(&mut self, update: &Value, extra: &str) {
        let pack_id = extra.trim_start_matches("lang_pack:").to_owned();
        if pack_id.is_empty() {
            return;
        }
        self.lang_pack_pending = None;
        let pack = language_pack_strings_legacy(update);
        self.apply_language_pack_strings(pack_id, pack);
    }

    fn apply_language_pack_strings(&mut self, pack_id: String, pack: crate::i18n::LanguagePack) {
        if pack.strings.is_empty() && pack.plurals.is_empty() {
            eprintln!("[i18n] {pack_id}: getLanguagePackStrings 返回空");
            let text = crate::i18n::tr_owned("own.common.failed_to_switch_language");
            crate::ui::components::toast::warning(format!("{text} ({pack_id})"));
            return;
        }
        if let Err(e) = crate::i18n::save_pack(&self.data_dir, &pack_id, &pack) {
            eprintln!("[i18n] 保存语言包 {pack_id} 失败: {e}");
        }
        if let Some(pack) = self.lang_packs.iter_mut().find(|pack| pack.id == pack_id) {
            pack.is_installed = true;
        }
        // 已缓存（或刚下载）的语言包排到最前面；登录设置与设置页同步生效。
        crate::i18n::sort_packs(&mut self.lang_packs);
        if self.settings.language.effective_pack_id() == pack_id {
            let name = self.settings.language.native_name.clone();
            self.i18n.set_pack(pack);
            self.i18n.set_pack_locale(&pack_id);
            self.relocalize_cached_texts();
            let text =
                crate::i18n::tr_named("own.common.switched_to_name", &[("name", &name)]);
            crate::ui::components::toast::success(text);
        }
    }

    /// updateLanguagePackStrings：TDLib 同步过程中的增量推送。
    /// 只处理当前语言（其它语言的增量等用户切过去时全量拉一次即可）。
    pub(super) fn on_language_pack_update(&mut self, update: &Value) {
        self.on_language_pack_update_legacy(update);
    }

    /// JSON 实现：读 language_pack_id / strings 数组。
    fn on_language_pack_update_legacy(&mut self, update: &Value) {
        let pack_id = update
            .get("language_pack_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let strings = update
            .get("strings")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let delta = crate::i18n::parse_tdlib_strings(&strings);
        self.apply_language_pack_update(&pack_id, strings.len(), delta);
    }

    fn apply_language_pack_update(
        &mut self,
        pack_id: &str,
        strings_len: usize,
        delta: crate::i18n::LanguagePack,
    ) {
        if pack_id.is_empty() || self.settings.language.effective_pack_id() != pack_id {
            return;
        }
        if strings_len == 0 {
            return;
        }
        let Some(mut pack) = crate::i18n::load_pack(&self.data_dir, pack_id) else {
            return;
        };
        pack.strings.extend(delta.strings);
        pack.plurals.extend(delta.plurals);
        if let Err(e) = crate::i18n::save_pack(&self.data_dir, pack_id, &pack) {
            eprintln!("[i18n] 合并语言包 {pack_id} 失败: {e}");
        }
        self.i18n.set_pack(pack);
        self.relocalize_cached_texts();
    }
}

/// JSON 实现：getLanguagePackStrings 回复的 strings 数组。
fn language_pack_strings_legacy(update: &Value) -> crate::i18n::LanguagePack {
    let strings = update
        .get("strings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    crate::i18n::parse_tdlib_strings(&strings)
}
