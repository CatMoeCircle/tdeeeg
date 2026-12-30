//! 对话背景（「为此聊天设置了新壁纸」服务消息）：卡片按钮 → 预览 / 移除 → TDLib。
//!
//! 两条路径：
//!
//! - **查看壁纸**：打开全屏预览（[crate::ui::overlays::wallpaper_preview]），
//!   预览里可以「为自己应用」（`inputBackgroundPrevious`，沿用这条消息里的背景）
//!   或「为自己和对方应用」（`inputBackgroundRemote` + `only_for_self: false`，需要会员）。
//! - **移除**：先弹确认（`RemoveWallpaperTitle` / `RemoveWallpaperMessage`），
//!   确认后 `deleteChatBackground(restore_previous: true)`。
//!
//! 界面态只有两份：
//! - `wallpaper_preview`：正在预览的壁纸（`None` = 没有打开）；
//! - `wallpaper_remove_confirm`：等确认的移除（`None` = 没有弹窗）。
//!
//! 按钮语义由 `store::chat_background::WallpaperButton::resolve` 统一判定；
//! 本模块只在事件到达后核对一次上下文（第二层防御，规则 V1），不合法就 toast 拒绝。

use eframe::egui;
use serde_json::Value;

use crate::store::chat_background::{ChatBackgroundView, WallpaperButton};
use crate::store::message::MessageContent;
use crate::tdlib::api::td_api as td;
use crate::tdlib::queue::Priority;
use crate::ui::components::toast;
use crate::ui::overlays::wallpaper_preview::{WallpaperPreviewAction, WallpaperPreviewState};

/// 预览面板打开的壁纸：数据 + 归属消息（`inputBackgroundPrevious` 要用消息 id）。
pub(crate) struct WallpaperPreviewTarget {
    /// 背景本身（卡片里那条消息 content 里的 `chatBackground`）。
    pub view: ChatBackgroundView,
    /// 服务消息 id。
    pub message_id: i64,
    /// 会话 id（`setChatBackground.chat_id`）。
    pub chat_id: i64,
    /// 对话对方名称（预览里的提示与「为自己和对方应用」按钮要用）。
    pub peer_name: String,
    /// 自己是不是 Premium（「为自己和对方应用」只对会员开放）。
    pub premium: bool,
}

/// 等待确认的替换 / 移除动作。
pub(crate) enum WallpaperPendingRemove {
    /// 移除会话背景（`deleteChatBackground`）。
    Remove,
}

impl super::App {
    /// 处理「壁纸卡片按钮」事件。
    pub(crate) fn handle_wallpaper_action(
        &mut self,
        message_id: i64,
        chat_id: i64,
        button: WallpaperButton,
        ctx: &egui::Context,
    ) {
        let Some(chat_id) = self.resolve_wallpaper_chat(chat_id) else {
            toast::error(crate::i18n::tr("ChatNotFound", "会话不存在"));
            return;
        };
        let Some(message) = self.message_by_id(message_id) else {
            toast::error(crate::i18n::tr("MessageNotFound", "消息不存在"));
            return;
        };
        // 第二层防御：按钮必须仍然指向这条消息里真实存在的背景，
        // 且语义与当前上下文一致（防止缓存过期后点到一个已经不适用的按钮）。
        let MessageContent::Service(service) = &message.content else {
            toast::error(crate::i18n::tr("MessageNotFound", "消息不存在"));
            return;
        };
        if service.kind != "messageChatSetBackground" {
            toast::error(crate::i18n::tr("MessageNotFound", "消息不存在"));
            return;
        }
        let Some(view) = ChatBackgroundView::from_message_content(&service.data) else {
            toast::error(crate::i18n::tr("ChatWallpaper", "ChatWallpaper"));
            return;
        };
        let Some(expected) = self.wallpaper_button(&chat_id, &message.content) else {
            // 上下文已经不再允许这个按钮：拒绝并说明，不静默 return（V3）。
            toast::error(crate::i18n::tr("ChatWallpaper", "ChatWallpaper"));
            return;
        };
        if expected != button {
            toast::error(crate::i18n::tr("ChatWallpaper", "ChatWallpaper"));
            return;
        }
        match button.action() {
            crate::store::chat_background::WallpaperAction::Preview => {
                let peer_name = self.wallpaper_peer_name(chat_id);
                let premium = self.self_is_premium();
                self.wallpaper_preview = Some(WallpaperPreviewTarget {
                    view,
                    message_id,
                    chat_id,
                    peer_name,
                    premium,
                });
                ctx.request_repaint();
            }
            crate::store::chat_background::WallpaperAction::Remove => {
                self.wallpaper_remove_confirm = Some((chat_id, WallpaperPendingRemove::Remove));
            }
        }
    }

    /// 当前上下文下这条服务消息卡片的按钮语义（`None` = 不出按钮）。
    fn wallpaper_button(&self, chat_id: &i64, content: &MessageContent) -> Option<WallpaperButton> {
        let MessageContent::Service(service) = content else {
            return None;
        };
        let view = ChatBackgroundView::from_message_content(&service.data)?;
        let item = self.chats.get(*chat_id)?;
        WallpaperButton::resolve(crate::store::chat_background::WallpaperCardContext {
            outgoing: false,
            channel_post: false,
            private_chat: matches!(
                item.kind,
                crate::store::models::ChatKind::Private | crate::store::models::ChatKind::Secret
            ),
            background_id: view.id,
            current_background_id: item.background_id(),
            peer_allows_background: self.peer_set_chat_background(*chat_id),
        })
    }

    /// 服务消息里的壁纸属于哪个会话：群组 / 频道一律拒绝（只支持私聊）。
    fn resolve_wallpaper_chat(&self, chat_id: i64) -> Option<i64> {
        let chat_id = if chat_id != 0 {
            chat_id
        } else {
            self.selected_chat?
        };
        let item = self.chats.get(chat_id)?;
        matches!(
            item.kind,
            crate::store::models::ChatKind::Private | crate::store::models::ChatKind::Secret
        )
        .then_some(chat_id)
    }

    fn message_by_id(&self, message_id: i64) -> Option<&crate::store::models::MessageView> {
        self.messages
            .iter()
            .find(|message| message.id == message_id)
    }

    /// 预览里的「对方名称」：私聊取对方名，自己设的背景取会话标题。
    fn wallpaper_peer_name(&self, chat_id: i64) -> String {
        let Some(item) = self.chats.get(chat_id) else {
            return String::new();
        };
        if !item.title.trim().is_empty() {
            return item.title.trim().to_owned();
        }
        item.user_id
            .and_then(|id| self.users.get(&id))
            .map(|user| user.display())
            .unwrap_or_default()
    }

    /// 自己是不是 Telegram Premium（「为自己和对方应用」的权限判定）。
    fn self_is_premium(&self) -> bool {
        self.self_user_id
            .and_then(|id| self.users.get(&id))
            .is_some_and(|user| user.is_premium)
    }

    /// `userFullInfo.set_chat_background`：拿不到时按 `true`。
    pub(crate) fn peer_set_chat_background(&self, chat_id: i64) -> bool {
        let Some(item) = self.chats.get(chat_id) else {
            return true;
        };
        let Some(user_id) = item.user_id else {
            return true;
        };
        self.users
            .get(&user_id)
            .map(|user| user.set_chat_background)
            .unwrap_or(true)
    }

    /// 当前私聊的对方补一次 `getUserFullInfo`（`set_chat_background` 的唯一来源）。
    ///
    /// 同一个用户只请求一次：用 `requested_peer_full` 去重，避免每帧重发。
    pub(crate) fn request_wallpaper_peer_full(&mut self) {
        if self.mock {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let Some(item) = self.chats.get(chat_id) else {
            return;
        };
        // 只有私聊 / 私密聊天才需要这个权限位。
        if !matches!(
            item.kind,
            crate::store::models::ChatKind::Private
                | crate::store::models::ChatKind::Secret
                | crate::store::models::ChatKind::Bot
        ) {
            return;
        }
        let Some(user_id) = item.user_id else {
            return;
        };
        if self.user_inaccessible(user_id) {
            return;
        }
        if !self.requested_peer_full.insert(user_id) {
            return;
        }
        let _ = self.queue.push(
            format!("getUserFullInfo:{user_id}"),
            Priority::Normal,
            crate::tdlib::api::td_api::get_user_full_info(user_id),
        );
    }

    /// 渲染壁纸预览浮层，并把用户动作翻成 TDLib 请求。
    pub(crate) fn wallpaper_preview_frame(&mut self, ctx: &egui::Context) {
        if self.wallpaper_preview.is_none() {
            return;
        }
        let Some(target) = self.wallpaper_preview.as_mut() else {
            return;
        };
        let state = WallpaperPreviewState {
            view: &target.view,
            peer_name: &target.peer_name,
            premium: target.premium,
        };
        let dark = crate::theme::is_dark();
        let outcome = crate::ui::overlays::wallpaper_preview::show(ctx, &state, dark);
        let mut close = outcome.close;
        match outcome.action {
            Some(WallpaperPreviewAction::ApplyForMe {
                blurred,
                dark_theme_dimming,
            }) => {
                // 「为自己应用」必须走 inputBackgroundPrevious：沿用这条消息里的背景，
                // 而不是提交一张新背景（`inputBackgroundRemote` 会被服务端当成
                // 「又设置了一次新壁纸」，多出一条服务消息）。
                let chat_id = target.chat_id;
                let message_id = target.message_id;
                let request = td::set_chat_background(chat_id, dark_theme_dimming, true)
                    .background(td::InputBackground::inputBackgroundPrevious { message_id });
                let request = if let Some(kind) = wallpaper_input_type(&target.view, blurred) {
                    request.r#type(kind)
                } else {
                    request
                };
                let _ = self.queue.push(
                    format!("set_chat_background:{chat_id}:{message_id}"),
                    Priority::High,
                    request,
                );
                close = true;
            }
            Some(WallpaperPreviewAction::ApplyForBoth {
                blurred,
                dark_theme_dimming,
            }) => {
                if !target.premium {
                    toast::error(crate::i18n::tr("PremiumRequired", "需要 Telegram Premium"));
                } else if target.view.id == 0 {
                    // 本地文件背景没有云端 id，不能提交给「为自己和对方」。
                    toast::error(crate::i18n::tr(
                        "ChatWallpaperHint",
                        "这个背景不能应用到对方",
                    ));
                } else {
                    let chat_id = target.chat_id;
                    let background_id = target.view.id;
                    let request = td::set_chat_background(chat_id, dark_theme_dimming, false)
                        .background(td::InputBackground::inputBackgroundRemote { background_id });
                    let request = if let Some(kind) = wallpaper_input_type(&target.view, blurred) {
                        request.r#type(kind)
                    } else {
                        request
                    };
                    let _ = self.queue.push(
                        format!("set_chat_background:{chat_id}:both"),
                        Priority::High,
                        request,
                    );
                    close = true;
                }
            }
            None => {}
        }
        if close {
            self.wallpaper_preview = None;
            ctx.request_repaint();
        }
    }

    /// 渲染「移除壁纸」确认弹窗。
    pub(crate) fn wallpaper_remove_frame(&mut self, ctx: &egui::Context) {
        let Some((chat_id, _)) = self.wallpaper_remove_confirm else {
            return;
        };
        let title = crate::i18n::lookup_exact("RemoveWallpaperTitle")
            .unwrap_or_else(|| "RestToDefaultBackground".to_owned());
        let message = crate::i18n::lookup_exact("RemoveWallpaperMessage")
            .unwrap_or_else(|| "确定要重置这个聊天的壁纸吗？".to_owned());
        let primary = crate::i18n::lookup_exact("RemoveWallpaperAction")
            .unwrap_or_else(|| "RemoveWallpaperAction".to_owned());
        let outcome = crate::ui::components::settings_kit::modal_dialog(
            ctx,
            "wallpaper-remove-confirm",
            &title,
            360.0,
            |ui| {
                crate::ui::components::widgets::text(
                    ui,
                    ui.max_rect().min,
                    &message,
                    14.0,
                    crate::theme::text_primary(),
                );
            },
            Some(|ui: &mut egui::Ui| {
                use crate::ui::components::settings_kit::ModalChoice;
                if crate::ui::components::settings_kit::button(ui, &primary, true) {
                    ModalChoice::Primary
                } else if crate::ui::components::settings_kit::button(
                    ui,
                    &crate::i18n::lookup_exact("Cancel").unwrap_or_else(|| "Cancel".to_owned()),
                    false,
                ) {
                    ModalChoice::Close
                } else {
                    ModalChoice::None
                }
            }),
        );
        if outcome.closed {
            self.wallpaper_remove_confirm = None;
            return;
        }
        if outcome.primary {
            self.wallpaper_remove_confirm = None;
            // restore_previous: true —— 恢复会话原来的背景。
            let _ = self.queue.push(
                format!("delete_chat_background:{chat_id}"),
                Priority::High,
                td::delete_chat_background(chat_id, true),
            );
        }
    }

    /// 处理 `setChatBackground` / `deleteChatBackground` 的回包。
    pub(crate) fn handle_wallpaper_response(&mut self, extra: &str, result: &Value) {
        let failed = result.get("@type").and_then(Value::as_str) == Some("error");
        if failed {
            let detail = result
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            eprintln!("[wallpaper] {extra} 失败: {detail}");
            toast::error(detail);
            return;
        }
        // 成功后 TDLib 会推 updateChatBackground：不用自己改缓存。
        toast::success(
            crate::i18n::lookup_exact("ChatWallpaper")
                .unwrap_or_else(|| "ChatWallpaper".to_owned()),
        );
    }
}

/// 预览里勾选「模糊」后提交的背景类型。
///
/// chat theme 不能用于私聊（TDLib 说明），壁纸 / 图案 / 填充各自带自己的参数；
/// 不确定的类型返回 `None`，让 TDLib 按背景自身默认值处理。
fn wallpaper_input_type(view: &ChatBackgroundView, blurred: bool) -> Option<td::BackgroundType> {
    match &view.kind {
        crate::store::chat_background::BackgroundKind::Wallpaper { is_moving, .. } => {
            Some(td::BackgroundType::backgroundTypeWallpaper {
                is_blurred: blurred,
                is_moving: *is_moving,
            })
        }
        crate::store::chat_background::BackgroundKind::Pattern {
            fill,
            intensity,
            inverted,
            is_moving,
        } => Some(td::BackgroundType::backgroundTypePattern {
            fill: background_fill(fill)?,
            intensity: *intensity,
            is_inverted: *inverted,
            is_moving: *is_moving,
        }),
        crate::store::chat_background::BackgroundKind::Fill(fill) => {
            Some(td::BackgroundType::backgroundTypeFill {
                fill: background_fill(fill)?,
            })
        }
        _ => None,
    }
}

/// 视图模型的填充 → TDLib `BackgroundFill`。
fn background_fill(
    fill: &crate::store::chat_background::BackgroundFill,
) -> Option<td::BackgroundFill> {
    use crate::store::chat_background::BackgroundFill as Fill;
    Some(match fill {
        Fill::Solid(color) => td::BackgroundFill::backgroundFillSolid {
            color: color.to_u32() as i32,
        },
        Fill::Gradient {
            top,
            bottom,
            rotation,
        } => td::BackgroundFill::backgroundFillGradient {
            top_color: top.to_u32() as i32,
            bottom_color: bottom.to_u32() as i32,
            rotation_angle: *rotation,
        },
        Fill::Freeform(colors) => td::BackgroundFill::backgroundFillFreeformGradient {
            colors: colors.iter().map(|color| color.to_u32() as i32).collect(),
        },
        Fill::Unknown => return None,
    })
}

// ── 壁纸页：已安装背景清单（全类型壁纸）+ 右键菜单动作 ─────────────────────

impl super::App {
    /// 壁纸页的 TDLib 动作（PageOutcome.commands 里的 SettingsCommand::Wallpaper）。
    ///
    /// 设置页拿不到 App：UI 只把意图带出来，请求构造、回包处理与 toast 全在这里
    /// （分层见 §5.1）。四个动作各自带专属队列 key，回包由
    /// [Self::handle_wallpaper_library_response] 接。
    pub(crate) fn handle_wallpaper_command(
        &mut self,
        command: crate::ui::pages::settings_page::WallpaperCommand,
    ) {
        use crate::ui::pages::settings_page::WallpaperCommand as Cmd;
        match command {
            Cmd::Refresh { for_dark } => self.refresh_installed_backgrounds(for_dark),
            Cmd::ApplyDefault { background_id } => self.apply_installed_background(background_id),
            Cmd::ResetDefault { for_dark } => self.reset_default_background(for_dark),
            Cmd::Share { background_id } => self.share_installed_background(background_id),
            Cmd::Delete { background_id } => self.delete_installed_background(background_id),
            Cmd::PickLocal { for_dark } => self.pick_local_wallpaper(for_dark),
        }
    }

    /// 壁纸页「选择图片文件」：和 web 一样只接受图片，并转成 TDLib 要求的 JPEG 后
    /// 提交给当前正在编辑的主题；桌面同步选择，Android 走 SAF 回调（见 file_picks）。
    fn pick_local_wallpaper(&mut self, for_dark: bool) {
        match crate::filedlg::FileDialog::new(crate::filedlg::PickPurpose::CurrentWallpaper {
            for_dark,
        })
        .set_title(crate::i18n::tr("ChoosePhotoOrVideo", "ChoosePhotoOrVideo"))
        .add_filter(
            crate::i18n::tr("AttachPhoto", "AttachPhoto").as_str(),
            &["jpg", "jpeg", "png", "webp", "bmp"],
        )
        .pick_file()
        {
            crate::filedlg::PickFile::Picked(path) => {
                self.apply_local_wallpaper_pick(path, for_dark, None)
            }
            crate::filedlg::PickFile::Cancelled | crate::filedlg::PickFile::Pending => {}
        }
    }

    pub(crate) fn apply_local_wallpaper_pick(
        &mut self,
        path: std::path::PathBuf,
        for_dark: bool,
        ctx: Option<&egui::Context>,
    ) {
        let is_video = crate::ui::layout::backdrop::is_video_path(&path);
        let ext = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let is_image = matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "bmp");
        if !is_image && !is_video {
            toast::error(crate::i18n::tr_owned(
                "own.legacy.unsupported_wallpaper_format_png_jpg_webp_bmp_mp4_mov_mkv_webm",
            ));
            return;
        }
        let jpeg = if is_image {
            match crate::store::wallpaper_file::ensure_jpeg(&path) {
                Ok(path) => path,
                Err(error) => {
                    eprintln!("[wallpaper] 本地壁纸转换 JPEG 失败：{error}");
                    toast::error(crate::i18n::tr_owned(
                        "own.appdata.failed_to_apply_wallpaper",
                    ));
                    return;
                }
            }
        } else {
            path
        };
        let kind = if is_video {
            crate::settings::Wallpaper::Video
        } else {
            crate::settings::Wallpaper::Image
        };
        self.settings.set_wallpaper_kind(for_dark, kind);
        if is_video {
            self.settings
                .set_wallpaper_video(for_dark, Some(jpeg.clone()));
            self.settings.set_wallpaper_image(for_dark, None);
        } else {
            self.settings
                .set_wallpaper_image(for_dark, Some(jpeg.clone()));
            self.settings.set_wallpaper_video(for_dark, None);
        }
        let key = format!("wallpaper_local:{for_dark}:{}", jpeg.display());
        if !self.queue.push(
            key,
            Priority::High,
            td::set_default_background(for_dark)
                .background(td::InputBackground::inputBackgroundLocal {
                    background: td::InputFile::inputFileLocal {
                        path: jpeg.to_string_lossy().into_owned(),
                    },
                })
                .r#type(td::BackgroundType::backgroundTypeWallpaper {
                    is_blurred: false,
                    is_moving: false,
                }),
        ) {
            toast::error(crate::i18n::tr_owned(
                "own.appdata.the_request_queue_is_busy_please_try_again_later",
            ));
        }
        if let Some(ctx) = ctx {
            self.apply_settings(ctx);
        }
    }

    /// 拉一份已安装背景清单（同一套主题已经在等回包时不重复发）。
    fn refresh_installed_backgrounds(&mut self, for_dark: bool) {
        let waiting = crate::store::chat_background::with_installed(|library| {
            library.sets[usize::from(for_dark)].loading
        });
        if waiting {
            crate::store::chat_background::select_installed(for_dark);
            return;
        }
        crate::store::chat_background::with_installed_mut(|library| {
            let set = &mut library.sets[usize::from(for_dark)];
            set.loading = true;
            set.error = None;
            if library.for_dark == for_dark {
                library.loading = true;
                library.error = None;
            }
        });
        if !self.queue.push(
            format!("wallpaper_lib:{for_dark}"),
            Priority::Normal,
            td::get_installed_backgrounds(for_dark),
        ) {
            // 队列繁忙：别把「正在加载」永远挂在那里，给出可见失败（V3）。
            let message = crate::i18n::tr_owned(
                "own.appdata.the_request_queue_is_busy_please_try_again_later",
            );
            crate::store::chat_background::with_installed_mut(|library| {
                let set = &mut library.sets[usize::from(for_dark)];
                set.loading = false;
                set.error = Some(message.clone());
                if library.for_dark == for_dark {
                    library.loading = false;
                    library.error = Some(message);
                }
            });
            toast::error(crate::i18n::tr_owned(
                "own.appdata.the_request_queue_is_busy_please_try_again_later",
            ));
        }
    }

    /// 清单里按 id 找一张背景（None = 已经被删掉 / 还没加载）。
    fn installed_background(&self, background_id: i64) -> Option<ChatBackgroundView> {
        crate::store::chat_background::with_installed(|library| {
            let set = &library.sets[usize::from(library.for_dark)];
            set.items
                .iter()
                .find(|item| item.id == background_id)
                // 单个视图模型很小（几个字符串 + 标量），这里要把所有权带出闭包。
                .cloned()
        })
    }

    /// 应用为默认壁纸：setDefaultBackground（云端背景用 inputBackgroundRemote）。
    fn apply_installed_background(&mut self, background_id: i64) {
        let Some(view) = self.installed_background(background_id) else {
            toast::error(crate::i18n::tr(
                "WallpaperNotInstalled",
                "这张壁纸已不在已保存列表里",
            ));
            return;
        };
        let for_dark = crate::store::chat_background::with_installed(|library| library.for_dark);
        let key = format!("wallpaper_apply:{for_dark}:{background_id}");
        if self.queue.contains(&key) {
            return;
        }
        // 先在本地应用目标背景，点击立即有画面；请求失败再回滚并提示。
        let previous =
            crate::store::chat_background::with_default_background(for_dark, |view| view.cloned());
        let previous_wallpaper = self.settings.wallpaper_kind(for_dark);
        let previous_id =
            crate::store::chat_background::with_installed(|library| library.applied_id);
        self.wallpaper_apply_previous = Some((
            background_id,
            previous.clone(),
            previous_wallpaper,
            for_dark,
        ));
        crate::store::chat_background::set_default_background(for_dark, Some(view.clone()));
        self.settings
            .set_wallpaper_kind(for_dark, crate::settings::Wallpaper::Default);
        crate::store::chat_background::with_installed_mut(|library| {
            library.applied_id = background_id;
        });
        let request = td::set_default_background(for_dark)
            .background(td::InputBackground::inputBackgroundRemote { background_id });
        // 类型必须一起提交：图案 / 壁纸各自的参数（intensity / is_blurred）由背景自身决定。
        let request = match wallpaper_input_type(&view, false) {
            Some(kind) => request.r#type(kind),
            None => request,
        };
        if !self.queue.push(key, Priority::High, request) {
            self.wallpaper_apply_previous = None;
            crate::store::chat_background::set_default_background(for_dark, previous);
            self.settings
                .set_wallpaper_kind(for_dark, previous_wallpaper);
            crate::store::chat_background::with_installed_mut(|library| {
                library.applied_id = previous_id;
            });
            toast::error(crate::i18n::tr_owned(
                "own.appdata.the_request_queue_is_busy_please_try_again_later",
            ));
        }
    }

    /// 恢复默认壁纸：清缓存（立刻生效）+ deleteDefaultBackground。
    ///
    /// 只删「云端那一套」，本地纯色壁纸从没写进云端，所以这里
    /// 同样只发 deleteDefaultBackground；回包失败会在
    /// [Self::handle_wallpaper_library_response] 里 toast + 重新拉清单。
    fn reset_default_background(&mut self, for_dark: bool) {
        crate::store::chat_background::set_default_background(for_dark, None);
        self.settings
            .set_wallpaper_kind(for_dark, crate::settings::Wallpaper::Default);
        if !self.queue.push(
            format!("wallpaper_delete:default:{for_dark}"),
            Priority::High,
            td::delete_default_background(for_dark),
        ) {
            toast::error(crate::i18n::tr(
                "RequestQueueBusy",
                "own.appdata.the_request_queue_is_busy_please_try_again_later",
            ));
        }
    }

    /// 复制该背景的 t.me/bg 链接（getBackgroundUrl → 剪贴板）。
    fn share_installed_background(&mut self, background_id: i64) {
        let Some(view) = self.installed_background(background_id) else {
            toast::error(crate::i18n::tr(
                "WallpaperNotInstalled",
                "这张壁纸已不在已保存列表里",
            ));
            return;
        };
        let Some(kind) = wallpaper_input_type(&view, false) else {
            toast::error(crate::i18n::tr(
                "WallpaperShareUnavailable",
                "这个壁纸没有可分享的链接",
            ));
            return;
        };
        if view.name.trim().is_empty() {
            toast::error(crate::i18n::tr(
                "WallpaperShareUnavailable",
                "这个壁纸没有可分享的链接",
            ));
            return;
        }
        let _ = self.queue.push(
            format!("wallpaper_share:{background_id}"),
            Priority::Normal,
            td::get_background_url(view.name.clone(), kind),
        );
    }

    /// 从已安装背景里删除（removeInstalledBackground）。
    fn delete_installed_background(&mut self, background_id: i64) {
        if background_id == 0 {
            toast::error(crate::i18n::tr(
                "WallpaperNotInstalled",
                "这张壁纸已不在已保存列表里",
            ));
            return;
        }
        let _ = self.queue.push(
            format!("wallpaper_delete:{background_id}"),
            Priority::High,
            td::remove_installed_background(background_id),
        );
    }

    /// 处理 wallpaper_lib / wallpaper_apply / wallpaper_share / wallpaper_delete 回包。
    ///
    /// 每个分支都必须给出可见结果（V3）：成功 toast + 刷新清单，失败 toast + 日志。
    pub(crate) fn handle_wallpaper_library_response(&mut self, extra: &str, result: &Value) {
        let failed = result.get("@type").and_then(Value::as_str) == Some("error");
        let detail = result
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default();
        let report = |fallback: String| -> String {
            if detail.is_empty() {
                fallback
            } else {
                detail.clone()
            }
        };
        if extra.starts_with("wallpaper_lib:") {
            let for_dark = extra.trim_start_matches("wallpaper_lib:") == "true";
            if failed {
                eprintln!("[wallpaper] 已保存壁纸清单加载失败: {detail}");
                let message = report(crate::i18n::tr_owned(
                    "own.appdata.couldn_t_load_the_wallpaper",
                ));
                crate::store::chat_background::with_installed_mut(|library| {
                    let set = &mut library.sets[usize::from(for_dark)];
                    set.loading = false;
                    set.loaded = false;
                    set.error = Some(message.clone());
                    if library.for_dark == for_dark {
                        library.loading = false;
                        library.loaded = false;
                        library.error = Some(message);
                    }
                });
                toast::error(crate::i18n::tr("WallpaperLoadFailed", "壁纸加载失败"));
                return;
            }
            let items = crate::store::chat_background::installed_from_response(result);
            // 回填「当前默认背景」缓存：清单里 is_default 的那张就是 TDLib 的默认背景。
            // 找不到时保留缓存不动（用户可能用的是本地壁纸，别把 updateDefaultBackground
            // 刚写进来的值清掉）。
            let default_view = items.iter().find(|item| item.is_default).cloned();
            crate::store::chat_background::store_installed(for_dark, items, None);
            if let Some(view) = default_view {
                crate::store::chat_background::set_default_background(for_dark, Some(view));
            }
            return;
        }
        if extra.starts_with("wallpaper_apply:") {
            let mut parts = extra.trim_start_matches("wallpaper_apply:").split(':');
            let for_dark = parts.next() == Some("true");
            let background_id = parts
                .next()
                .and_then(|id| id.parse::<i64>().ok())
                .unwrap_or(0);
            if failed {
                eprintln!("[wallpaper] 应用壁纸失败: {detail}");
                // 乐观应用失败：回滚到请求前缓存，并恢复原来的本地壁纸类型。
                let previous = self
                    .wallpaper_apply_previous
                    .take()
                    .filter(|(id, _, _, target)| *id == background_id && *target == for_dark);
                crate::store::chat_background::set_default_background(
                    for_dark,
                    previous.as_ref().and_then(|(_, view, _, _)| view.clone()),
                );
                if let Some((_, _, wallpaper, target)) = previous {
                    self.settings.set_wallpaper_kind(target, wallpaper);
                }
                toast::error(report(crate::i18n::tr_owned(
                    "own.appdata.failed_to_apply_wallpaper",
                )));
                return;
            }
            // 回包成功 = 服务端默认背景已经换成这张：先写本地默认背景缓存，再让
            // settings.wallpaper 回到 Default（否则聊天区仍按旧的自定义图片 / 纯色画，
            self.wallpaper_apply_previous = None;
            if let Some(view) = self.installed_background(background_id) {
                crate::store::chat_background::set_default_background(for_dark, Some(view));
            }
            self.settings
                .set_wallpaper_kind(for_dark, crate::settings::Wallpaper::Default);
            crate::store::chat_background::with_installed_mut(|library| {
                let set = &mut library.sets[usize::from(for_dark)];
                set.applied_id = background_id;
                set.loaded = false;
                if library.for_dark == for_dark {
                    library.applied_id = background_id;
                    library.loaded = false;
                }
            });
            toast::success(crate::i18n::tr(
                "WallpaperUpdated",
                "own.legacy.wallpaper_updated",
            ));
            return;
        }
        if let Some(rest) = extra.strip_prefix("wallpaper_local:") {
            let for_dark = rest.starts_with("true:");
            if failed {
                eprintln!("[wallpaper] 本地壁纸设置失败: {detail}");
                toast::error(report(crate::i18n::tr_owned(
                    "own.appdata.failed_to_apply_wallpaper",
                )));
                return;
            }
            let _ = for_dark;
            toast::success(crate::i18n::tr(
                "WallpaperUpdated",
                "own.legacy.wallpaper_updated",
            ));
            return;
        }
        if extra.starts_with("wallpaper_share:") {
            if failed {
                eprintln!("[wallpaper] 取壁纸链接失败: {detail}");
                toast::error(report(crate::i18n::tr_owned(
                    "own.appdata.couldn_t_get_wallpaper_link",
                )));
                return;
            }
            let url = result
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if url.is_empty() {
                toast::warning(crate::i18n::tr(
                    "WallpaperShareUnavailable",
                    "这个壁纸没有可分享的链接",
                ));
                return;
            }
            // on_p0_response 拿不到 egui Context：入队后由下一帧统一写剪贴板。
            self.clipboard_pending.push(url.to_string());
            toast::success(crate::i18n::tr("WallpaperShareCopied", "LinkCopied"));
            return;
        }
        if let Some(rest) = extra.strip_prefix("wallpaper_delete:default:") {
            // 「恢复默认」= deleteDefaultBackground。复用 wallpaper_delete 的路由，
            // 避免再往 on_p0_response 加一条跨范围前缀。
            let for_dark = rest == "true";
            if failed {
                eprintln!("[wallpaper] 恢复默认壁纸失败: {detail}");
                toast::error(report(crate::i18n::tr_owned(
                    "own.common.failed_to_restore_default_wallpaper",
                )));
                crate::store::chat_background::with_installed_mut(|library| {
                    library.sets[usize::from(for_dark)].loaded = false;
                    if library.for_dark == for_dark {
                        library.loaded = false;
                    }
                });
                return;
            }
            crate::store::chat_background::set_default_background(for_dark, None);
            crate::store::chat_background::with_installed_mut(|library| {
                let set = &mut library.sets[usize::from(for_dark)];
                set.applied_id = 0;
                set.loaded = false;
                if library.for_dark == for_dark {
                    library.applied_id = 0;
                    library.loaded = false;
                }
            });
            toast::success(crate::i18n::tr(
                "WallpaperResetDone",
                "own.common.default_wallpaper_restored",
            ));
            return;
        }
        if extra.starts_with("wallpaper_delete:") {
            if failed {
                eprintln!("[wallpaper] 删除已保存壁纸失败: {detail}");
                toast::error(report(crate::i18n::tr_owned(
                    "own.common.failed_to_delete_wallpaper",
                )));
                return;
            }
            crate::store::chat_background::with_installed_mut(|library| {
                // 清单变了：清掉 loaded，壁纸页下一帧会重新拉一份。
                for set in &mut library.sets {
                    set.loaded = false;
                    set.error = None;
                }
                library.loaded = false;
                library.error = None;
            });
            toast::success(crate::i18n::tr(
                "WallpaperDeleted",
                "own.common.wallpaper_deleted",
            ));
        }
    }
}
