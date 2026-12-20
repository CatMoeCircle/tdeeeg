//! egui-only rendering and eframe integration for the shared App business core.

use super::*;

use std::time::Duration;

#[cfg(test)]
use eframe::egui::Rect;
use eframe::egui::{self, Ui};

use crate::auth::AuthView;
use crate::theme::{self};
use crate::ui::components::avatars;
use crate::ui::layout::backdrop;
use crate::ui::layout::frost;
#[cfg(test)]
use crate::ui::pages::settings_page::SettingsPage;

impl App {
    /// Android：预建视频直出的 SurfaceTexture / OES 纹理（失败就继续走 CPU 路径）。
    #[cfg(target_os = "android")]
    fn setup_video_surface(&mut self, cc: &eframe::CreationContext<'_>) {
        let Some(gl) = cc.gl.clone() else {
            eprintln!("[oes] 没有 glow 上下文，视频直出不可用");
            return;
        };
        // 初始尺寸随便给一个：真正打开视频时会按分辨率重设默认缓冲尺寸。
        match crate::tdlib::media::android_surface::VideoSurface::create(&gl, 1920, 1080) {
            Ok(surface) => {
                crate::tdlib::media::android_surface::set_active(Some(std::sync::Arc::new(surface)))
            }
            Err(error) => eprintln!("[oes] 视频直出不可用：{error}"),
        }
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Android 返回键从 Java 主线程进来，要能在 UI 挂起时唤醒一帧。
        crate::app_lifecycle::set_ui_context(&cc.egui_ctx);
        let mut app = Self::new_headless();
        // Android：此刻主 GL 上下文是当前的，先把视频直出用的外部纹理建好。
        #[cfg(target_os = "android")]
        app.setup_video_surface(cc);
        // 当前主字体缺字时按字符调用系统字体 fallback；必须先于 theme::setup 注册，
        // 后者会安装中文主字体和内置 Apple Color Emoji 光栅化器。
        // Android 的 fontique 后端依赖已废弃的 /system/etc/fonts.xml，HyperOS 等
        // 新 ROM 上直接失效；改用按字符懒加载系统字体目录的 provider（缺什么才 mmap 什么）。
        #[cfg(target_os = "android")]
        cc.egui_ctx
            .add_font_provider(crate::android_fonts::font_provider());
        #[cfg(not(target_os = "android"))]
        cc.egui_ctx.add_font_provider(std::sync::Arc::new(
            egui_system_font_provider::SystemFontProvider::new(),
        ));

        // 无边框窗口下自己开亚克力；拿不到句柄或系统太老就退回纯白背景
        let mut theme = theme::setup(&cc.egui_ctx);
        let mut native_caption = false;
        // 标题栏 h-8 = 32px；DWM 报的 caption 高度在 150% 缩放下只有 ~23pt
        // 直接用会显得顶栏偏矮，这里以 32pt 为下限
        let mut title_bar_h = 32.0;
        let mut hwnd_handle: Option<isize> = None;
        let mut backdrop = crate::window::Backdrop::None;
        if let Some(hwnd) = crate::window::hwnd_from(cc) {
            hwnd_handle = Some(hwnd);
            let effects = crate::window::enable_acrylic(hwnd);
            theme.acrylic = effects.acrylic;
            backdrop = effects.backdrop;
            native_caption = effects.native_caption;
            if native_caption {
                // 让 DWM 画的原生按钮真正可点击，标题栏空白处走系统拖动
                crate::window::install_native_caption(hwnd);
                title_bar_h =
                    crate::window::caption_height(hwnd, cc.egui_ctx.pixels_per_point()).max(32.0);
            }
            theme::apply(&cc.egui_ctx, theme);
        } else {
            eprintln!("[acrylic] 未取到 HWND，使用纯白背景");
        }
        app.acrylic = theme.acrylic;
        app.theme = theme;
        app.native_caption = native_caption;
        app.title_bar_h = title_bar_h;
        app.hwnd = hwnd_handle;
        // HDR 视频专用的 wgpu 独立窗口只在首次遇到 HDR 帧时创建；这里仅登记主窗口。
        crate::tdlib::media::hdr_wgpu::set_parent_window(hwnd_handle.unwrap_or(0));
        app.backdrop = backdrop;
        app.apply_settings(&cc.egui_ctx);
        // 系统集成：窗口几何记忆、系统托盘、SMTC（平台差异在各自模块内处理）。
        app.init_system_integration(&cc.egui_ctx);
        app
    }

    fn splash_alpha(&mut self, now: std::time::Instant) -> Option<f32> {
        // 调试：TD_SPLASH_FADE_AT=0..1 把退场（圆形遮罩）冻结在指定进度，截图用
        if let Some(alpha) = fade_override() {
            return Some(alpha);
        }
        if self.splash_done {
            return None;
        }
        if self.view == AuthView::Splash {
            return Some(1.0);
        }
        if self.splash_fade_start.is_none()
            && self.splash_start.elapsed() >= crate::auth::SPLASH_MIN
        {
            self.splash_fade_start = Some(now);
        }
        match self.splash_fade_start {
            Some(start) => {
                let t = now.duration_since(start).as_secs_f32()
                    / crate::auth::SPLASH_FADE.as_secs_f32();
                let alpha = (1.0 - t).clamp(0.0, 1.0);
                if alpha <= 0.0 {
                    // 播完就彻底结束：splash_fade_start 置空后不能让它再满足
                    // 「elapsed >= SPLASH_MIN」而重新淡入（否则每帧重播开屏）
                    self.splash_done = true;
                    self.splash_fade_start = None;
                    None
                } else {
                    Some(alpha)
                }
            }
            // 还没播满最短展示时间：继续用开屏盖住目标页面
            None => Some(1.0),
        }
    }

    fn page_reveal(&mut self, now: std::time::Instant) -> f32 {
        // 只有「视图」切换（登录流程 ↔ 主界面）才做淡入；应用内路由
        // （对话 / 联系人 / 归档 / 设置 / 设置二级页）一律硬切。
        // 整页从 alpha 0 淡入 = 新页面先整块发白再慢慢长回来，用户看到的就是
        // 「切路由整页闪一下」
        // 也没有路由过渡，切换本来就是瞬时的。
        if self.reveal_key != Some(self.view) {
            let prev = self.reveal_key;
            self.reveal_key = Some(self.view);
            // 登录流程 → 主界面时开屏的圆形遮罩正在揭开，主界面再淡入一层就是
            // 「先整屏白一下再冒出来」的闪烁；这一段交给遮罩过渡。
            let entering_main_from_auth =
                self.view == AuthView::Main && prev.is_some_and(|view| view != AuthView::Main);
            self.reveal_start = if entering_main_from_auth {
                None
            } else {
                Some(now)
            };
        }
        let Some(start) = self.reveal_start else {
            return 1.0;
        };
        let total = reveal_ms();
        let t = (now.duration_since(start).as_secs_f32() * 1000.0 / total).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.reveal_start = None;
            return 1.0;
        }
        // ease-out cubic：一开始快、收尾平
        1.0 - (1.0 - t).powi(3)
    }

    pub(crate) fn apply_settings(&mut self, ctx: &egui::Context) {
        self.apply_settings_dark(ctx.system_theme() == Some(egui::Theme::Dark));
        // 语义色（外观 → 主题 → 语义色）先落进 theme，再由 apply() 铺到控件上。
        // 留空回落默认值（见 settings::appearance 的 success_color / warning_color / error_color）。
        theme::set_semantic(
            self.settings.appearance_extra.success_color(),
            self.settings.appearance_extra.warning_color(),
            self.settings.appearance_extra.error_color(),
        );
        theme::apply(ctx, self.theme);
    }
}

impl App {
    /// 是否用移动端形态的 Composer 表情 / 贴纸抽屉（图3：贴底圆角面板）。
    /// 窄窗（手机竖屏）和 Android 一律用抽屉；桌面宽窗仍走原来的浮层。
    pub(crate) fn mobile_picker_layout(&self, ctx: &egui::Context) -> bool {
        self.narrow_layout(ctx) || cfg!(target_os = "android")
    }

    /// 当前打开的是否是 Composer 的表情 / 贴纸 / GIF 选择器。
    pub(crate) fn composer_picker_open(&self) -> bool {
        matches!(
            self.emoji_picker.as_ref().map(|picker| picker.host),
            Some(crate::ui::overlays::emoji_picker::Host::Composer)
        )
    }

    /// App::ui 主体：每帧渲染与业务 tick。外层由 eframe::App::ui 包装停车逻辑
    ///（Android 后台音乐 worker，见 music_player::background）。
    fn ui_frame(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        // 帧起点：egui 的 request_repaint_after 是从「调用那一刻」起算的，必须用本帧
        // 真正开始的时间去扣已耗时。如果在 App::ui 中段才取基准，帧前半段的耗时仍会
        // 累加进下一帧周期，攒够一个 vsync 就整帧丢掉（安卓 60Hz 实测 ~54fps）。
        let frame_started = std::time::Instant::now();
        // 本帧是否被「点空白 / 关闭钮」关掉选择器（同帧输入条 toggle 用）；每帧开头清零。
        self.emoji_picker_closed_this_frame = false;
        // 移动端：输入框重新拿到焦点（用户点了输入条 / 从表情抽屉切回键盘）时收起选择器，
        // 让键盘（IME inset）接管底部空间，整个页面随键盘升起。
        if self.composer_picker_open() && self.mobile_picker_layout(ui.ctx()) {
            let field = ui.ctx().data(|data| {
                data.get_temp::<egui::Id>(crate::ui::pages::message::input::composer_field_key())
            });
            if field.is_some_and(|id| ui.ctx().memory(|memory| memory.has_focus(id))) {
                self.emoji_picker = None;
            }
        }
        // Android 从后台回来：把切后台时被停住的视频会话落到暂停态（见 app_lifecycle）。
        // 必须在任何 early-return 之前：冻结路径 / 查看器打开时都要先处理。
        if crate::app_lifecycle::take_resumed() {
            self.pause_media_after_background();
        }
        // Android 另存为：Kotlin 后台复制完成后回传结果，这里提示最终路径 / 失败原因。
        #[cfg(target_os = "android")]
        self.poll_android_save_results();
        // Android 系统返回键有两条入口：
        // 1. API 33+ 预测性返回（manifest 已 opt-in）经 Kotlin onBackInvoked callback → JNI
        //    request_back() 置标记并唤醒本帧；
        // 2. 没有走 OnBackInvokedCallback 的设备，NativeActivity 把 KEYCODE_BACK 交给 winit，
        //    winit 转成 egui 的 BrowserBack 键事件。
        // 两条入口都在这里按最上层页面逐级返回；根页面消费不了就结束 Activity。
        let system_back = crate::app_lifecycle::take_back_requested();
        #[cfg(target_os = "android")]
        let key_back = ui
            .ctx()
            .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack));
        #[cfg(not(target_os = "android"))]
        let key_back = false;
        if system_back || key_back {
            if !self.handle_android_back(ui.ctx()) {
                // 根页面返回 = 真正退出应用。不能只 finish Activity 就把 Rust 主线程留在
                // 进程里：winit 0.30 的 Android 事件循环进程内只能建一次，Activity 重建后
                // 新实例会一直白屏。这里先让 Java 侧同步 finish（超时保护），再走一遍退出
                // 清理，最后结束进程；下次点图标是全新进程，能正常重新初始化。
                #[cfg(target_os = "android")]
                {
                    crate::app_lifecycle::finish_activity_from_back();
                    eframe::App::on_exit(self, None);
                    eprintln!("[android] 根页面返回，结束进程");
                    std::process::exit(0);
                }
                #[cfg(not(target_os = "android"))]
                {
                    crate::app_lifecycle::finish_activity_from_back();
                }
            }
        }
        crate::app_lifecycle::set_back_available(self.back_available(ui.ctx()));
        // 窄窗单栏（手机竖屏 < 640pt）：列表 / 详情二选一；横屏平板与桌面保持两栏。
        let narrow = self.narrow_layout(ui.ctx());
        // 自己的文本头像底色只有一个来源：设置里的「头像底色」。每帧回填，
        // 保证在编辑资料页改色后，标题栏 / 侧栏 / 账户菜单下一帧就跟着变。
        self.profile.2 = self.settings.account_extra.avatar_accent as u8;
        // 视口焦点：通知页「窗口在前台时也通知」与高级页「效率模式」都要它。
        // 放在任何 early-return 之前，冻结路径那一帧也不会漏回填。
        self.window_focused = ui
            .ctx()
            .input(|input| input.viewport().focused.unwrap_or(true));
        // 视频性能探针（TD_MEDIA_PERF=1）：必须放在任何 early-return 之前，否则冻结路径
        // 与开屏路径的帧间隔会被漏掉，探针报的 p99 反而不准。未开启时只是一次分支。
        super::media::media_perf::on_frame();
        // 自动下载策略：本帧的开关快照放进 ctx，消息格子 / 查看器 / 播放器按它决定
        // 要不要拉整份文件（判定在 settings::auto_download）。
        let policy = self.auto_download_policy();
        crate::ui::components::auto_gate::install(ui.ctx(), policy);
        crate::ui::components::auto_gate::install_current(policy);
        // 钱包大卡展开时暂停贴纸动画：整片背景压在 50% 遮罩下，动画看不出来，
        // 停掉能省掉每帧的 TGS 渲染与纹理上传（拖拽帧预算很紧）。
        // 媒体浮层（播放器 / 查看器）整窗盖住主界面时同样暂停：背景要么压在遮罩下，
        // 要么根本不画（冻结路径），继续按 16ms 推进只是白烧 CPU 与纹理上传。
        crate::ui::components::sticker::set_animations_paused(
            self.profile_ui.wallet_open || self.overlay_covers_ui(),
        );
        // 毛玻璃渲染器每帧放进 ctx：设置页头 / 资料页顶栏 / 音乐覆盖层都从这里取。
        // 只在这里放一次，页面层不用关心它是谁插进来的（漏插就等于该页没有模糊）。
        let frost = self.frost.clone();
        ui.ctx()
            .data_mut(|d| d.insert_temp(frost::handle_id(), frost));
        // 系统集成：关闭到托盘 / 窗口几何记忆（必须在任何 early-return 之前）。
        self.system_integration_tick(ui.ctx());
        // 钱包大卡拖拽：冻结整窗（快照 + 浮层）。放在最前面——这一帧连 TDLib 更新、
        // 页面布局都不跑，只贴快照 + 画浮层，帧成本降到 1–2ms。
        if self.wallet_freeze(ui) {
            return;
        }
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            let p = ui.ctx().pointer_interact_pos();
            let latest = ui.ctx().pointer_latest_pos();
            let any = ui.ctx().input(|i| i.pointer.any_click());
            if any || latest.is_some() {
                eprintln!(
                    "[sender-debug] pointer={:?} latest={:?} ppp={} any_click={}",
                    p,
                    latest,
                    ui.ctx().pixels_per_point(),
                    any
                );
            }
        }
        // 双进程：后台客户端启动 / core 恢复的结果（每帧最多收一次，不阻塞）。
        self.poll_pending_client();
        // core 恢复状态机：到点才在后台发起重建，退避期间只跳过本帧（不 sleep）。
        self.tick_core_recovery();
        let backlog = self.pump_updates();
        if backlog {
            ui.ctx().request_repaint();
        }
        // 会话行缺认证 / 会员 / 论坛等字段：列表版本变了就按会话排队一次 getUser /
        // getSupergroup 回填（在渲染时 ensureUser / ensureSupergroup 的同一口径）。
        self.chat_meta_bootstrap();
        // AI 运行时：drain 引擎事件 / 宿主请求，节流落盘活动条现场。
        self.pump_ai(ui.ctx());
        // AI 会话管理弹窗（输入框会话钮打开；全局前景层）。
        self.ai_conversation_dialog_ui(ui);
        // 未接翻译键标记（设置 → 开发者选项 → 文案）：只在 debug 构建存在，
        // release 包编不进去，也不留任何运行时代码（H8 / H10）。
        #[cfg(debug_assertions)]
        {
            crate::i18n::debug::set_enabled(self.settings.net_extra.dev_i18n_marker);
            crate::ui::components::i18n_debug::show(ui.ctx());
            // 面板读完再清计数：下一帧统计的是「这一屏有几处」，而不是累计帧数。
            crate::i18n::debug::begin_frame();
        }
        // 私聊 AI 接管：活跃时间 / 到点生成 / 收模型回包。
        self.ai_takeover_tick(ui.ctx());
        if let Some((caption, text)) = self.take_pending_clipboard() {
            ui.ctx().copy_text(text);
            crate::ui::components::toast::success(format!("{caption} 已复制"));
        }
        // 消息媒体下载快照：视频 / 文件格子按它显示下载按钮、通用进度指示器、
        // 「已下载/总量」与暂停态。数据只在 UI 线程用，放 egui 临时数据，不进视图模型。
        crate::ui::pages::message::media::install_download_state(
            ui.ctx(),
            crate::ui::pages::message::media::DownloadUiState {
                progress: self.queue.download_progress_snapshot(),
                failed: self.queue.failed_download_snapshot(),
                style: self.settings.loading_style,
            },
        );
        // 头像贴图：收下后台解码结果（每帧一次）
        avatars::pump(ui.ctx());
        // 请求调度器：本帧按预算发出攒下的请求（首屏 / 补页 / 头像下载 / 资料页）
        let now_secs = ui.ctx().input(|i| i.time);
        // 多账户头像：账户切换页里每个已登录账户都要有本地副本（缺失时按需补下载）。
        // 必须在 pump_queue 之前：本帧排进去的请求同一帧就能发出去。
        self.ensure_account_avatars(now_secs);
        self.pump_queue(now_secs);
        // Mini App 宿主：同步子 WebView 位置 / 尺寸并执行待办事件。
        self.miniapp_frame(ui.ctx());
        // 音乐播放器：tick / 下载请求 / 事件处理（每帧一次）。
        self.tick_music_player();
        // TD_PROFILE 调试钩子：等首屏会话/联系人到位后再打开资料页（否则 id 查不到）
        if self.self_user_id.is_some() || !self.chats.sorted().is_empty() {
            // 用 clone 而不是 take：首屏第一帧的会话列表可能还没包含目标 id，
            // take 会把钩子直接丢掉（截图时表现为 TD_PROFILE=<id> 什么都没打开）。
            // `open_debug_profile` 解析成功后会自己清空。
            if let Some(value) = self.debug_profile.clone() {
                self.open_debug_profile(&value);
            }
            if let Some(chat_id) = self.debug_open_chat.take() {
                self.open_chat(chat_id);
            }
            #[cfg(feature = "demo")]
            if !self.demo_sticker_set_opened && std::env::var_os("TD_STICKER_SET_DEMO").is_some() {
                self.demo_sticker_set_opened = true;
                self.open_sticker_set(1);
            }
            // TD_GROUP_EDIT 调试钩子：必须等会话列表真的有数据再消费参数
            // （真实 TDLib 的 getMe 比 loadChats 先到，早取会查不到 chat 而丢掉参数）。
            if let Some(value) = take_debug_group_edit() {
                // 首屏只加载了一部分会话时目标 chat 可能还没到：放回去下一帧再试。
                if !self.open_debug_group_edit(&value) {
                    crate::app::set_debug_group_edit(value);
                }
            }
            // TD_COMMUNITY 调试钩子：等首屏数据到位后再打开示例社区弹窗（截图用）。
            if let Some(mode) = crate::app::community::take_debug_open() {
                crate::app::community::open_debug_community(&mode);
            }
        }
        // 本地配置自动保存：检测到改动后防抖 0.9s 落盘（调试主题覆盖时不写盘）
        self.tick_autosave();
        // 非视频壁纸时停掉后台解码线程（切走/换壁纸都要收）
        crate::ui::layout::backdrop::sync_video(&self.settings);
        // 开屏 / 登录请求进行中按动画帧率重绘；主界面空闲降到 5fps
        let now = std::time::Instant::now();
        // 调试 HUD 采样：帧间隔每帧推进，CPU / 内存 500ms 一次；debug_mode 关闭时
        // 一次系统调用都不发。
        self.perf.tick(
            now,
            ui.ctx().input(|i| i.stable_dt),
            self.settings.advanced.debug_mode,
        );
        self.auth.tick(now);
        // 登录页二维码链接迟迟不来（代理/网络不通）时按 5s 退避重试。
        self.tick_login_qr();
        // 示例数据构建：开屏停留到时后进主界面（之后由 splash_alpha 负责淡出）
        if self.demo_auto_splash
            && self.view == AuthView::Splash
            && self.splash_start.elapsed() >= DEMO_SPLASH
        {
            self.demo_auto_splash = false;
            self.view = AuthView::Main;
        }
        // 视图入场淡入进度（只有登录流程 ↔ 主界面；切路由是硬切，不参与）
        let page_reveal = self.page_reveal(now);
        // 登录流程/主界面切换时换 DWM 材质（Mica / Acrylic）
        self.sync_backdrop();
        // 媒体查看器（视频 / 图片）整窗铺满时，Win11 DWM 那圈 1px 边框会透出桌面，
        // 顶部看起来就是一条 1px 亮线；打开查看器期间染成查看器底色。
        if let Some(hwnd) = self.hwnd {
            let viewer_active = self.media_viewer_open || self.image_viewer_open;
            // 全屏判定同时看查看器自身的开关（点下去的当帧就生效，不等 winit 回传）
            // 和视口的真实全屏状态（系统层面改了也能跟上）。
            let viewer_fullscreen = viewer_active
                && (self.media_viewer_ui.fullscreen
                    || self.image_viewer_ui.fullscreen
                    || ui
                        .ctx()
                        .input(|input| input.viewport().fullscreen == Some(true)));
            crate::window::set_viewer_border(hwnd, viewer_active, viewer_fullscreen);
        }
        let animating = self.view == AuthView::Splash
            || matches!(
                self.view,
                AuthView::Code
                    | AuthView::Password
                    | AuthView::Register
                    | AuthView::EmailAddress
                    | AuthView::EmailCode
                    | AuthView::PasswordRecovery
            )
            || self.auth.is_pending()
            // 二维码等待态有加载环，保持 60fps 才不会一格一格跳
            || (self.view == AuthView::Login && self.auth.qr_link.is_empty())
            || self.splash_fade_start.is_some()
            || page_reveal < 1.0;
        // 消息正文的自绘选区不是 egui TextEdit；在控件处理输入前消费通用复制事件。
        crate::ui::pages::message::text_selection::handle_copy_shortcut(ui.ctx());
        let bridge_busy = self.render_ui_bridge(ui, self.content_card);
        // 文本选区：点正文以外的地方 / Esc 收起上一帧留下的选区。
        crate::ui::pages::message::text_selection::after_frame(ui.ctx());
        let music_busy = self
            .music_player
            .as_ref()
            .is_some_and(|player| player.wants_animation());
        // 贴纸动画：只有「本帧真的画出来并且还在播」的贴纸才驱动画帧。
        // 离屏贴纸不推进时钟也不要帧（见 components::sticker 的可见性门控），
        // 所以面板滚出可视区 / 消息滚出会话后会自动落回空闲档。
        // 贴纸自己会按「单张 60fps / 面板 30fps」给间隔，主循环直接沿用，
        // 否则面板里几十张贴纸还是被拉到 16ms 一帧。
        // 贴纸集详情网格有多张 TGS 同屏：固定 30fps，既不因为下载排队落到
        // 100ms 档，也不把整套贴纸拉到显示器刷新率逐帧光栅化。
        let sticker_interval = if self.sticker_set.wants_animation_frames() {
            Some(Duration::from_millis(33))
        } else {
            crate::ui::components::sticker::animation_frame_interval(ui.ctx())
        };
        // 帧率分档（空闲降帧）：
        // 1. 动画 / 有 API 请求在飞 / 本帧拉到新视频帧 → 一个显示帧：响应要尽快收，画面要跟手。
        //    这里按显示器刷新率换算（见 crate::pacing），高刷屏能真正跑到 120/144fps，
        //    不再被写死的 16ms 卡在 ~62fps；
        // 2. 视频会话还在播但本帧没拉到新帧 → 2 个显示帧：24/30fps 的源在一帧档上有一半以上
        //    是「没有新帧的空转全窗绘制」，白烧 UI 线程还挤掉解码余量；
        // 3. 只剩下载在排队 → 100ms：进度和占位图 10fps 足够。资料页一次会排
        //    几十个封面 / 贴纸下载，若还按 16ms 空转，UI 线程会被烤满（debug
        //    构建下就是「滚动特别卡」的直接来源）；
        // 4. 完全空闲 → 200ms，TDLib 推送照样会被收。
        let video_state = super::media::video_tick_state();
        let one_frame = crate::pacing::frame_interval(ui.ctx());
        let tier = if animating || bridge_busy || music_busy || self.wants_frames() {
            one_frame
        } else if let Some(interval) = sticker_interval {
            interval
        } else if video_state == 2 {
            one_frame
        } else if video_state == 1 {
            one_frame * 2
        } else if self.queue.has_downloads() {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(200)
        };
        // 高级 → 后台运行 → 效率模式：窗口在后台（视口无焦点）且没有动画 / 视频 / 音乐 / 桥接
        // 请求要喂帧时，把重绘周期放宽到 500ms（2fps）。TDLib 推送与下载照常收，
        // 回前台第一帧立刻恢复；播放音视频期间自动不降（与开关的说明一致）。
        let efficiency_bg = self.settings.net_extra.background_efficiency
            && !self.window_focused
            && !animating
            && !music_busy
            && !bridge_busy
            && !self.wants_frames()
            && video_state == 0
            && !self.overlay_covers_ui();
        let tier = if efficiency_bg {
            tier.max(Duration::from_millis(500))
        } else {
            tier
        };
        // 等待要扣掉本帧已经花掉的时间（request_repaint_after 从调用这一刻起算）：
        // 用帧起点算已耗时，下一帧的唤醒时刻才正好落在「本帧起点 + 一个显示帧」，
        // 不会每帧往后再漂一段、攒够一个 vsync 就整帧丢掉（见 pacing::next_frame_wait）。
        ui.ctx()
            .request_repaint_after(crate::pacing::next_frame_wait(
                tier,
                frame_started.elapsed(),
            ));
        super::media::media_perf::set_tier_ms(tier.as_secs_f64() * 1000.0);
        // 开屏淡出进度（授权态决定后至少播完 SPLASH_MIN）
        let splash_alpha = self.splash_alpha(now);
        // 壁纸解码/贴图上传等开屏（含圆形遮罩退场）完全结束再放行：启动阶段在后台
        // 解 2560 大图 + 主线程上传贴图，会把「窗口刚出来」的那几帧明显拖卡。
        crate::ui::layout::backdrop::set_ready(
            self.view == AuthView::Main && splash_alpha.is_none(),
        );
        // 开屏还在（含退场的圆形遮罩）时不做整页淡入：页面要完整画出来，
        // 由遮罩的洞口把它「揭开」，否则两套过渡会叠在一起。
        let reveal = if splash_alpha.is_some() {
            1.0
        } else {
            page_reveal
        };

        // 一次性打印尺寸，排查布局与窗口不一致
        if !self.logged_rect {
            self.logged_rect = true;
            let info = format!(
                "max_rect={:?}\nppp={}\ninner_rect={:?}\nmonitor={:?}\n",
                ui.max_rect(),
                ui.ctx().pixels_per_point(),
                ui.ctx().input(|i| i.viewport().inner_rect),
                ui.ctx().input(|i| i.viewport().monitor_size),
            );
            let _ = std::fs::write("layout.log", info);
        }

        // 媒体浮层（播放器 / 视频 / 图片查看器）整窗盖住主界面时：背景冻结。
        //
        // 这类浮层打开期间用户看不见后面那一整页（侧栏 + 会话列表 + 消息列表 + 头像 /
        // 毛玻璃），但它每帧仍要整页重排一遍，占掉的正是播放器最缺的主线程余量
        // （封面动画 / 进度条 / 视频帧）。浮层打开的第一帧正常画完背景并抓一张整窗快照，
        // 之后每帧只把快照贴回去：页面不再布局、不再绘制、不再上传贴图。
        //
        // `draw_snapshot` 是全窗 blit（禁裁剪 / 禁混合），会盖掉本帧此前画的一切，所以：
        // - 壳层不重画（快照里已经有它）；
        // - 标题栏挪到 blit **之后**画，按钮的 hover / 按下反馈才不会停在上一帧；
        // - 冻结帧里能显示出来的只有 Foreground 层的 Area（媒体 / 图片查看器都是）；
        //   `render_ui_bridge` 里将来若往 root 层画东西，冻结时会被快照吃掉。
        let ppp = ui.ctx().pixels_per_point();
        let (safe_left, safe_top, safe_right, safe_bottom) =
            crate::app_lifecycle::system_insets_points(ppp);
        let ime_visible = crate::app_lifecycle::ime_inset_points(ppp) > 0.5;
        // Android 竖屏窄布局：去掉应用顶部栏，内容卡片铺到屏幕顶边（状态栏图标后面）。
        // 状态栏位置不靠视口外的一条底色带留，而是把实际页面内容再往下留白 safe_top；
        // 桌面窄窗与 Android 横屏（平板 / 手机横屏）保持原来的顶部栏。
        let android_portrait_chrome = self.android_portrait_chrome_layout(ui.ctx(), narrow);

        let frozen = self.overlay_background_frozen(ui);
        if frozen {
            self.frost.draw_snapshot(ui.painter());
        } else {
            // 整窗毛玻璃底层：顶栏、侧栏都透出它。
            // 云母材质由 DWM 直接铺满整窗，不再叠半透明玻璃层——叠了就成了灰层，不是云母。
            crate::ui::layout::shell::paint_window_chrome(
                ui,
                &crate::ui::layout::shell::WindowChromeData {
                    mica: self.backdrop == crate::window::Backdrop::Mica,
                    acrylic: self.theme.acrylic,
                    sidebar_bg: self.theme.sidebar_bg(),
                },
            );
        }

        // 状态栏 / 刘海 / 挖孔：透明面板让出安全区。背景已经铺满全窗、系统栏本身也是透明的，
        // 不在状态栏位置盖一条纯色带；底部导航栏不在这里整体占位（见下方内容卡注释）。
        //
        // 这些面板无论 inset 是否为 0 都照常创建：egui 的 `Panel::show` 会给父 Ui 创建一个
        // 子 Ui、消耗一个自动 id。键盘 / 表情抽屉 / 系统 inset 变化时若面板跟着出现或消失，
        // 后面所有自动生成 id 的控件（含全部 TextEdit）整体错位，正在聚焦的输入框被 egui 的
        // 失焦兜底清掉焦点，输入法就「刚弹出又被收起」。高度为 0 也保留占位，保证 id 序列跨帧一致。
        egui::Panel::top("android_status_bar_safe")
            .resizable(false)
            // Android 竖屏无顶部栏形态下高度归 0（面板仍照常创建，保证自动 id 序列稳定）：
            // 内容卡片从窗口顶边铺起，状态栏的留白在卡片内部用 add_space 补上。
            .exact_size(if android_portrait_chrome {
                0.0
            } else {
                safe_top.max(0.0)
            })
            .show_separator_line(false)
            .frame(egui::Frame::new())
            .show(ui, |_| {});
        egui::Panel::left("android_left_cutout_safe")
            .resizable(false)
            .exact_size(safe_left.max(0.0))
            .show_separator_line(false)
            .frame(egui::Frame::new())
            .show(ui, |_| {});
        egui::Panel::right("android_right_cutout_safe")
            .resizable(false)
            .exact_size(safe_right.max(0.0))
            .show_separator_line(false)
            .frame(egui::Frame::new())
            .show(ui, |_| {});

        // 安卓媒体 / 图片查看器是真正的全屏模式：隐藏应用自己的顶部栏（TDEEEG 标题栏）；
        // 查看器顶部信息卡自己按系统状态栏 inset 定位（见 media_viewer::paint）。
        // Android 竖屏窄布局本身就没有应用顶部栏（状态 / 名称 / 故事下放到对话列表顶部）。
        let hide_title_bar = android_portrait_chrome
            || (cfg!(target_os = "android") && (self.media_viewer_open || self.image_viewer_open));
        if !hide_title_bar {
            self.title_bar(ui);
        }
        // 标题栏以下的整块区域：开屏（含淡出覆盖层）固定画在这里，
        // 不受后续面板/滚动区布局影响。
        let body_rect = ui.available_rect_before_wrap();

        // 非主界面（开屏 / 登录流程）不是内容卡片布局，没有下面的卡片留白：
        // 同样用系统状态栏高度给实际内容留出顶部安全边距。
        if android_portrait_chrome && self.view != AuthView::Main {
            ui.add_space(safe_top.max(0.0));
        }

        // 登录 / 开屏页面不是卡片布局：直接用透明面板把底部手势条 / 导航栏安全区让出来。
        // 键盘弹起时高度归 0 但面板仍然创建——和上面同理，避免登录页输入框（手机号 / 验证码 /
        // 密码）在键盘升起的下一帧因自动 id 错位丢焦点、键盘立刻收起。
        if self.view != AuthView::Main {
            let gesture_safe = if ime_visible { 0.0 } else { safe_bottom };
            egui::Panel::bottom("android_page_gesture_safe")
                .resizable(false)
                .exact_size(gesture_safe.max(0.0))
                .show_separator_line(false)
                .frame(egui::Frame::new())
                .show(ui, |_| {});
        }

        // 开屏：授权态还没稳定，先不显示登录页/业务界面（Booting 职责，这里做成开屏动画）
        if self.view == AuthView::Splash {
            self.draw_splash(ui, body_rect, now);
            self.draw_login_settings(ui);
            // 安全模式待确认面板（陌生私聊 / 风险文件）：画在 toast 之下、所有页面之上。
            self.show_confirm_gate(ui.ctx());
            crate::ui::components::toast::render(ui.ctx());
            return;
        }
        // 登录流程页面（手机号 / 验证码 / 两步验证）：整窗居中，不带侧边导航
        if self.view != AuthView::Main {
            ui.set_opacity(reveal);
            self.auth_page(ui);
            ui.set_opacity(1.0);
            if let Some(alpha) = splash_alpha {
                self.draw_splash_alpha(ui, body_rect, now, alpha);
            }
            self.draw_login_settings(ui);
            // 安全模式待确认面板（陌生私聊 / 风险文件）：画在 toast 之下、所有页面之上。
            self.show_confirm_gate(ui.ctx());
            crate::ui::components::toast::render(ui.ctx());
            return;
        }

        // 背景冻结（判定与快照见上方「媒体浮层整窗覆盖」）：快照和标题栏已经画好，
        // 这一帧只剩前景层。分组栏换页动画的重绘请求是在绘制中途产生的，冻结期间
        // 那段代码不跑，这里补一次，浮层关掉时动画不会停住。
        if frozen {
            if self.folder_swipe.is_animating() {
                ui.ctx().request_repaint();
            }
            self.foreground_layers(ui, body_rect, now, splash_alpha);
            return;
        }

        // 手机单栏：底部悬浮导航（聊天 / 联系人 / 设置）+ 整页左右滑动。
        // 宽屏仍是桌面左侧栏；窄窗进入详情页（会话 / 设置二级页 / 其他资料页）时
        // 导航让出整屏，返回交给各页页头 / 系统返回键。归档是从会话列表下拉出来的
        // 二级页：保留左栏列表页头（返回钮），但不再占底部导航。
        let mut mobile_slide: Option<crate::ui::layout::bottom_nav::PageSlide> = None;
        let narrow_detail: bool;
        let mut mobile_nav_visible = false;
        let mut mobile_nav_active = self.mobile_active_tab();
        let mut mobile_nav_panel_h = 0.0_f32;
        let mut mobile_fade_h = 0.0_f32;
        if narrow {
            let root_chrome = self.mobile_root_chrome_visible();
            let area_now = ui.available_rect_before_wrap();
            let nav_probe = crate::ui::layout::bottom_nav::layout(
                egui::Rect::from_min_size(area_now.min, egui::vec2(area_now.width(), 1.0)),
                crate::ui::bottom_safe_inset(ui.ctx(), ui.max_rect().bottom()),
            );
            mobile_nav_panel_h = nav_probe.panel_height;
            let nav_h = if root_chrome {
                nav_probe.panel_height
            } else {
                0.0
            };
            let page_rect = egui::Rect::from_min_max(
                area_now.min,
                egui::pos2(
                    area_now.right(),
                    (area_now.bottom() - nav_h).max(area_now.top()),
                ),
            );
            let active_before = self.mobile_active_tab();
            let chat_folders = self.mobile_chat_folders_for_swipe();
            let was_animating = self.mobile_pager.is_animating();
            let commit = if root_chrome {
                self.mobile_pager.update_with_nested(
                    ui.ctx(),
                    page_rect,
                    active_before,
                    chat_folders,
                )
            } else {
                // 详情页（打开会话 / 设置二级页 / 他人资料页）不认整页切换手势。
                self.mobile_pager.clear();
                None
            };
            if was_animating && !self.mobile_pager.is_animating() {
                self.finish_mobile_transition();
            }
            if let Some(target) = commit {
                self.commit_mobile_swipe(target);
            }
            // 手指滑向「个人资料」时提前装好目标页数据（不必等松手才准备）。
            if self.mobile_pager.drag_target()
                == Some(crate::ui::layout::bottom_nav::BottomNavRoute::Profile)
            {
                self.ensure_mobile_profile_ready();
            }
            let active_now = self.mobile_active_tab();
            if active_now == crate::ui::layout::bottom_nav::BottomNavRoute::Profile
                && self.profile_page.is_none()
            {
                self.ensure_mobile_profile_ready();
            }
            let pager_busy = self.mobile_pager.is_animating();
            mobile_nav_active = active_now;
            mobile_nav_visible = pager_busy || !self.narrow_detail_visible();
            narrow_detail = !pager_busy && self.narrow_detail_visible();
            if !narrow_detail {
                mobile_slide = self.mobile_pager.page_slide();
            }
            if mobile_nav_visible {
                mobile_fade_h = nav_h + crate::ui::layout::bottom_nav::FADE_EXTRA;
            }
        } else {
            self.mobile_pager.clear();
            narrow_detail = false;
            self.side_nav(ui);
        }

        // 内容区圆角卡片（rounded-tl-xl rounded-tr-xl rounded-br-xl
        // rounded-bl-sm mr-1 mb-1），会话列表和消息区共用这一张底
        let area = ui.available_rect_before_wrap();
        // 底部手势条 / 导航栏透明（Android edge-to-edge）：卡片与壁纸一直铺到窗口底边，
        // 可滚动内容也画进导航栏后面（最后一项的末尾留白、固定底部控件由各页面用
        // `ui::bottom_safe_inset` 自行避让），不再用整宽占位面板把内容整体顶上去——
        // 那样导航栏后面只会露出一条空白卡片底，看起来就是一条白色边距。
        let edge_bottom =
            !ime_visible && (safe_bottom > 0.5 || (narrow && mobile_nav_visible && !narrow_detail));
        // 宽屏保留桌面端的右侧 4pt 分栏缝与圆角卡片；窄屏单栏（手机竖屏 / 窄窗）
        // 是满宽页面，左右都没有边框或缝隙，顶部两角也随全宽卡片收成直角。
        let (card, card_corners) =
            crate::ui::content_card_geometry(area, narrow, edge_bottom, CONTENT_GAP);
        let wallpaper_on_card = backdrop::fullscreen_active(&self.settings);
        // 壁纸设为「铺满内容区」：整张卡片先铺壁纸，左右两栏、设置页都透出来。
        // 设置页也要铺：壁纸页的「全屏显示 / 遮罩 / 图片模糊」调的就是这一层，
        // 设置页不铺的话三个控件看起来全是死的（颜色变化不可见）。
        //
        // 铺壁纸时**不要再铺底色的白面**：媒体贴图的圆角抗锯齿边会和白面混在一起，
        // 深色壁纸下卡片外沿（尤其右上角）就多一圈发白的 1px 描边。底色的唯一作用
        // 是壁纸还没解码时给个不透明底，那时 media_texture 返回 None，paint 自己会铺。
        if wallpaper_on_card {
            // bleed 0：这张卡片下面直接是窗口透明层（没有白底可藏），
            // 媒体外扩的 1pt 会压在卡片圆角外侧，沿边多一条深色描边。
            backdrop::paint_with_bleed(ui, card, card_corners, &self.settings, 0.0);
        } else {
            crate::ui::layout::shell::paint_content_card(
                ui,
                card,
                card_corners,
                &self.settings,
                self.theme.content_bg(),
                false,
            );
        }
        // 设置页页头遮罩要知道背景是壁纸（是的话只压很薄一层，不盖掉壁纸）
        crate::ui::components::settings_kit::set_wallpaper_backdrop(ui.ctx(), wallpaper_on_card);
        // 资料页顶部渐隐带 / 页头遮罩要按同一张卡片取壁纸 uv（页面自己不去猜矩形）
        crate::ui::layout::backdrop::set_content_card(ui.ctx(), card);
        // 列表/消息内容不能画到卡片外面：右下 4px 缝和四个圆角缺口都要留干净
        let outer_clip = ui.clip_rect();
        ui.set_clip_rect(card.intersect(outer_clip));
        // 页头遮挡层要贴到卡片边缘，左栏拿不到这张卡片，先记下来
        self.content_card = card;
        // Android 竖屏无顶部栏：内容卡片 / 壁纸铺到窗口顶边（状态栏后面）；状态栏高度的
        // 留白不再在这里整体下推页面 —— 那样会把可滚动列表裁在状态栏下沿，状态栏后面
        // 只能是纯色卡片。留白改由各页面做进页头（对话列表）或内容起点（其他页面），
        // 列表行才能滚到状态栏后面透出来。
        // 切页淡入只作用在两栏内容上：底色卡片（含壁纸）已经是不透明的，
        // 内容从透明淡入时背后是卡片本身，不会透出亚克力模糊的残影。
        ui.set_opacity(reveal);
        // 屏幕底部悬浮导航盖在内容上：根页面滚动区末尾额外让出胶囊高度，
        // 最后一项能滚到胶囊上方；详情页 / 浮层保持 0。
        crate::ui::set_bottom_overlay_inset(
            ui.ctx(),
            if narrow && mobile_nav_visible && !narrow_detail {
                crate::ui::layout::bottom_nav::SCROLL_CLEARANCE
            } else {
                0.0
            },
        );
        if narrow {
            if self.route == Route::Archived
                && self.selected_chat.is_none()
                && self.profile_page.is_none()
                && !self.group_edit_active()
            {
                // 归档二级页：复用会话列表左栏组件（自带返回页头），不占底部导航。
                self.left_panel(ui, true);
            } else if narrow_detail {
                self.right_pane(ui, true);
            } else {
                self.render_mobile_root(ui, mobile_slide, mobile_fade_h);
            }
        } else {
            self.left_panel(ui, false);
            self.right_pane(ui, false);
        }
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] root right_pane returned");
        }
        ui.set_clip_rect(outer_clip);
        ui.set_opacity(1.0);
        crate::ui::set_bottom_overlay_inset(ui.ctx(), 0.0);

        // 底部悬浮导航：页面内容之后绘制（压住渐隐带与列表），全局浮层之前绘制
        // （下载面板 / 账户菜单 / 弹窗 / Toast 仍盖在它上面）。
        if narrow && mobile_nav_visible && !narrow_detail {
            let safe_for_nav = crate::ui::bottom_safe_inset(ui.ctx(), ui.max_rect().bottom());
            let strip = egui::Rect::from_min_max(
                egui::pos2(area.left(), area.bottom() - mobile_nav_panel_h),
                egui::pos2(area.right(), area.bottom()),
            );
            let layout = crate::ui::layout::bottom_nav::layout(strip, safe_for_nav);
            let mut nav_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("mobile_bottom_nav_overlay")
                    .max_rect(strip)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            let nav_clip = egui::Rect::from_min_max(
                egui::pos2(strip.left(), (strip.top() - 8.0).max(area.top())),
                strip.max,
            )
            .intersect(outer_clip);
            nav_ui.set_clip_rect(nav_clip);
            self.mobile_bottom_nav(&mut nav_ui, mobile_nav_active, &layout);
        }

        // 社区详情 / 设置弹窗：全局模态，盖在左右两栏之上、Toast 与下载面板之下。
        self.community_frame(ui);

        // 下载管理器：左下角悬浮面板，盖在当前页面之上
        if self.downloads_open {
            #[cfg(debug_assertions)]
            let snapshot =
                crate::ui::overlays::downloads::debug_demo_snapshot().unwrap_or_else(|| {
                    crate::ui::overlays::downloads::DownloadsSnapshot::from_value(
                        &self.queue.snapshot(),
                    )
                });
            #[cfg(not(debug_assertions))]
            let snapshot = crate::ui::overlays::downloads::DownloadsSnapshot::from_value(
                &self.queue.snapshot(),
            );
            let outcome = crate::ui::overlays::downloads::panel(
                ui,
                &snapshot,
                self.clock,
                &mut self.downloads_menu,
            );
            if outcome.close {
                self.downloads_open = false;
                self.downloads_menu.close();
            }
            self.handle_download_actions(outcome.actions);
        }

        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] root clip opacity reset");
        }

        // 分组栏高亮 / 对话列表换页的动画进行中：帧尾补一次立即重绘。
        // 点击分组栏、滚到顶/底切组都是在绘制中途才创建动画的，
        // FolderSwipe::update 开头那次 request_repaint 已经赶不上本帧；
        // 不补这一下就只能等主界面空闲重绘的 200ms，0.3s 的高亮滑动基本看不见。
        if self.folder_swipe.is_animating() {
            ui.ctx().request_repaint();
        }
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] root folder stage");
        }

        // 浮层打开的第一帧：背景已经画完、浮层本身还没提交，顺手抓一张整窗快照；
        // 下一帧起就走上面的冻结分支（只贴快照）。
        if self.overlay_covers_ui() {
            self.frost.capture_snapshot(ui.painter());
        }
        // 前景层（spinner / 开屏淡出 / 登录设置 / 音乐覆盖层 / 故事 / Toast）：
        // 背景冻结路径与正常路径共用这一段。
        self.foreground_layers(ui, body_rect, now, splash_alpha);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        // Android 输入法桥：Kotlin InputConnection 提交的文本 / 预编辑 / 退格在绘制前
        // 注入本帧 egui 输入，页面里的 TextEdit 才能收到（桌面 no-op）。
        crate::app_lifecycle::inject_android_ime_events(ui.ctx());
        // Android：取回上一帧停放在停车位里的音乐播放器（后台 worker 用完会交还，这里会等它）。
        // 桌面 / 其它平台 unpark_music_player 原样返回，等于什么都不做。
        self.music_player =
            crate::ui::pages::music_player::unpark_music_player(self.music_player.take());
        // 帧尾（含任何 early-return）由守卫把播放器放回停车位：UI 线程停帧进入后台后，
        // 后台音乐 worker 才能拿到它继续 tick / 响应系统媒体控制。
        let _park = crate::ui::pages::music_player::MusicParkGuard::new(&mut self.music_player);
        // 系统栏图标明暗：媒体查看器全屏浮层 / 深色主题用浅色图标，其余跟浅色主题；
        // 只在状态变化时走一次 JNI（桌面 no-op）。
        let viewer_open = self.media_viewer_open || self.image_viewer_open;
        crate::app_lifecycle::sync_system_bar_appearance(viewer_open || crate::theme::is_dark());
        // 视频查看器控制 UI 显隐 → Android 顶部状态栏联动；退出查看器时顺带恢复屏幕方向。
        crate::app_lifecycle::sync_video_viewer_status_bar(
            self.video_viewer_open(),
            self.media_viewer_ui.ui_visible,
        );
        // Android 15+（targetSdk 35 强制 edge-to-edge）：winit 不转发 InsetsChanged，也不转发
        // IME inset，由 TdeeegActivity 通过 JNI 报上来。这里先把输入法高度、以及移动端
        // 表情 / 贴纸抽屉的高度整块让出来——整个页面（含标题栏 / 输入条）跟着升到键盘或抽屉
        // 上方，不再是键盘盖住输入条。状态栏 / 导航栏本身透明，背景由 ui_frame 铺到屏幕边缘，
        // 只有交互内容避让安全区（见 ui_frame 的 inset 处理）。
        let ppp = ui.ctx().pixels_per_point();
        let ime_bottom = crate::app_lifecycle::ime_reserved_points(ppp);
        let mobile_picker = self.mobile_picker_layout(ui.ctx()) && self.composer_picker_open();
        let viewport_h = ui.ctx().viewport_rect().height();
        let picker_height = if mobile_picker {
            crate::ui::overlays::emoji_picker::mobile_sheet_height(viewport_h, ime_bottom)
        } else {
            0.0
        };
        let bottom_reserve = (ime_bottom + picker_height).max(0.0);
        // 同上：高度为 0 时也必须创建面板占住那一个自动 id。否则键盘弹起的下一帧面板第一次
        // 出现，整页控件的自动 id 全部 +1，聚焦中的 TextEdit 被当成「控件已消失」清掉焦点，
        // egui-winit 随即 set_ime_allowed(false) 收起软键盘——表现就是点输入框后键盘闪现一下。
        show_ime_inset_panel(ui, bottom_reserve);
        self.ui_frame(ui, frame);
        // 所有 TextEdit 通用：键盘已被系统收起（IME inset 为 0）时，点中输入框重新请求
        // 软键盘；键盘已显示时重复点击不重复请求，并抑制 egui 本帧的 IME interrupt
        // （否则 egui-winit 会 hide+show，键盘重复打开 / 闪一下）。桌面 no-op。
        crate::app_lifecycle::handle_text_press_ime(ui.ctx());
        // 帧尾同步输入法桥的焦点：TextEdit 新聚焦时让 ImeBridgeView 成为 IME 编辑目标并
        // 弹键盘；失焦时收起键盘、清掉桥焦点并丢弃残留输入。桌面 no-op。
        crate::app_lifecycle::sync_ime_bridge(ui.ctx());
    }

    /// 帧尾平台输出钩子（Android）：点中聚焦输入框的那一帧，清掉 egui 的 IME 中断标记，
    /// 避免 egui-winit 对已显示的键盘执行 hideSoftInput + showSoftInput（重复打开）。
    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        #[cfg(target_os = "android")]
        {
            if crate::app_lifecycle::take_ime_press_interrupt(ctx) {
                if let Some(ime) = output.platform_output.ime.as_mut() {
                    ime.should_interrupt_composition = false;
                }
            }
            // 键盘已显示但聚焦输入框这一帧被滚出可视区（TextEdit 不再写 IMEOutput）时，
            // 沿用上一帧的 IME 输出，避免 egui-winit 把刚弹出的键盘收起（闪一下就消失）。
            // 页面里的 `keep_focused_input_above_keyboard` 已请求把它滚回键盘上方，
            // 滚动生效、输入框重新可见后自动结束。
            crate::app_lifecycle::keep_ime_output(ctx, output);
            // egui-winit 在 Android 上没有系统剪贴板后端，只写进程内回退字符串；
            // 帧尾把本轮复制命令同步给系统 ClipboardManager（同时保留命令更新回退剪贴板）。
            crate::app_lifecycle::write_android_clipboard(&output.platform_output.commands);
        }
        #[cfg(not(target_os = "android"))]
        let _ = (ctx, output);
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        self.save_reading_position();
        // 系统集成退出清理：SMTC 会话 / 托盘图标 / 窗口几何兜底。
        crate::smtc::shutdown();
        // 音乐播放器的后台接管（Android）：释放停在停车位里的播放器并停掉后台 worker。
        crate::ui::pages::music_player::shutdown_background();
        crate::tray::shutdown();
        crate::window_state::flush();
        self.stop_media();
        self.stop_note_media();
        crate::tdlib::media::hdr_wgpu::shutdown();
        // 退出兜底：还在防抖窗口里的改动同步写盘
        self.flush_autosave();
        // 双进程：发 SHUTDOWN 让 core 优雅退出（幂等，main 收尾时还会再调一次；
        // Secondary 没有窗口，走不到这里）。
        #[cfg(feature = "dual-process")]
        crate::ipc::shutdown_shared();
        // GL 资源必须在上下文仍 current 时释放（crate 的 teardown 契约）
        if let Some(gl) = gl {
            self.frost.destroy(gl);
            // 3D 钻石渲染器（thread_local 缓存）也必须在上下文仍 current 时释放
            crate::ui::components::diamond_gl::destroy(gl);
            crate::ui::components::star3d_gl::destroy(gl);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // eframe 默认清屏色是半透明深灰 (12,12,12,180)，那层灰同样会把
        // DWM 的亚克力模糊盖住。亚克力模式必须清成全透明，让模糊真正透上来；
        // 非亚克力平台退回不透明白色兜底。
        if self.theme.acrylic {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            theme::window_bg().to_normalized_gamma_f32()
        }
    }
}

/// 底部输入法 / 表情抽屉留白面板：高度为 0 时也照常创建（见 `App::ui` 调用处说明）。
fn show_ime_inset_panel(ui: &mut Ui, height: f32) {
    egui::Panel::bottom("android_ime_or_picker_inset")
        .resizable(false)
        .exact_size(height.max(0.0))
        .show_separator_line(false)
        .frame(egui::Frame::new())
        .show(ui, |_| {});
}

impl App {
    /// 主界面之上的前景层。
    ///
    /// 正常路径与「背景冻结」路径共用：冻结时页面不重排，但浮层、Toast、
    /// 开屏淡出这些必须照常画（它们就是用户此刻看到的东西）。
    fn foreground_layers(
        &mut self,
        ui: &mut Ui,
        body_rect: egui::Rect,
        now: std::time::Instant,
        splash_alpha: Option<f32>,
    ) {
        // 启动加载指示器（统一 spinner，0.7s 后消失）
        if let Some(until) = self.spinner_until {
            if std::time::Instant::now() < until {
                crate::ui::layout::shell::startup_spinner(ui);
            } else {
                self.spinner_until = None;
            }
        }

        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] root spinner stage");
        }
        // 授权态刚决定时，开屏在业务界面之上淡出（固定整块正文区域）
        if let Some(alpha) = splash_alpha {
            self.draw_splash_alpha(ui, body_rect, now, alpha);
        }
        self.draw_login_settings(ui);
        // 插入日期弹窗（格式条的日历按钮）：选完时间点后再落日期实体。
        if self.date_picker_open {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let ctx = ui.ctx().clone();
            if let Some(action) = crate::ui::pages::message::date_time_dialog::panel(
                &ctx,
                &mut self.date_picker_draft,
                now,
            ) {
                self.date_picker_open = false;
                self.handle_date_picker_action(action);
            }
        }
        // 「查看壁纸」全屏预览 + 移除确认：整窗覆盖层，放在背景冻结路径也走得到的
        // 前景层里（否则浮层打开、主界面冻结之后，它就再也不会被画出来）。
        self.wallpaper_preview_frame(ui.ctx());
        self.wallpaper_remove_frame(ui.ctx());
        // 音乐覆盖层最后绘制：Frost 先抓完整窗口背景，Modal 再挡住输入。
        if let Some(player) = self.music_player.as_mut() {
            if player.overlay_open {
                let events = crate::ui::pages::music_player::show_overlay(ui, player);
                for event in events {
                    self.handle_music_player_event(event);
                }
            }
        }
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] root login settings stage");
        }
        // 故事（Stories）播放器覆盖层：全屏黑底 + 手机框，挂在所有面板之上、
        // Toast 之下；内部同时消费「头像环 / 更多动态横条」登记的待打开会话与调试钩子。
        // 故事播放器是整窗覆盖层
        // 不能直接画在内容区 ui 上（会被侧栏/标题栏裁掉）：用 Foreground Area 铺到整窗。
        let story_ctx = ui.ctx().clone();
        egui::Area::new(egui::Id::unique("story_viewer_overlay"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(0.0, 0.0))
            .interactable(true)
            .show(&story_ctx, |overlay_ui| {
                self.story_frame(overlay_ui);
            });
        // 全局 Toast 宿主（在所有面板之后绘制，浮在最上层）
        // 安全模式待确认面板（陌生私聊 / 风险文件）：画在 toast 之下、所有页面之上。
        self.show_confirm_gate(ui.ctx());
        crate::ui::components::toast::render(ui.ctx());

        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] root toast stage");
        }
    }
}

#[cfg(test)]
mod chat_list_entry_tests {
    use super::*;
    use crate::ui::pages::music_player::{AudioBackend, AudioError, MusicPlayerState, MusicTrack};
    use std::time::Duration;

    /// rodio 后端替身：无头测试里只关心播放器「有当前曲目」，不真的解码音频。
    struct NullAudio;

    impl AudioBackend for NullAudio {
        fn load(
            &mut self,
            _path: &std::path::Path,
            _start: Duration,
            _volume: f32,
        ) -> Result<Duration, AudioError> {
            Err(AudioError::new("load", "测试后端"))
        }
        fn resume(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn pause(&mut self) {}
        fn stop(&mut self) {}
        fn seek(&mut self, _position: Duration) -> Result<(), AudioError> {
            Ok(())
        }
        fn set_volume(&mut self, _volume: f32) {}
        fn position(&self) -> Duration {
            Duration::ZERO
        }
        fn is_finished(&self) -> bool {
            false
        }
    }

    fn fixture_chats(app: &mut App, rows: i64) {
        app.mock = false;
        app.route = Route::Chats;
        for i in 0..rows {
            let order = (rows - i) * 1000;
            assert!(app.chats.insert_from_json(
                &serde_json::json!({
                    "@type": "chat",
                    "id": 1000 + i,
                    "title": format!("Fixture {i:02}"),
                    "unread_count": 0,
                    "last_read_inbox_message_id": 0,
                    "positions": [{
                        "list": { "@type": "chatListMain" },
                        "order": order,
                        "is_pinned": false
                    }],
                    "type": { "@type": "chatTypePrivate", "user_id": 42 },
                    "last_message": {
                        "date": 1_700_000_000,
                        "is_outgoing": false,
                        "sender_id": { "@type": "messageSenderUser", "user_id": 42 },
                        "content": {
                            "@type": "messageText",
                            "text": { "@type": "formattedText", "text": "hi", "entities": [] }
                        }
                    }
                }),
                &app.users
            ));
        }
    }

    fn fixture_player(app: &mut App) {
        let mut player = MusicPlayerState::new(Box::new(NullAudio));
        player.playlist = vec![MusicTrack::new(
            1,
            1,
            "Never ending",
            "HFHW",
            Duration::from_secs(180),
            0,
        )];
        player.index = Some(0);
        player.duration = Duration::from_secs(180);
        player.position = Duration::from_secs(60);
        app.music_player = Some(player);
    }

    fn render_list(app: &mut App, ctx: &egui::Context) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 640.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.chat_list_body(ui));
            },
        );
        output.textures_delta.clear();
        output
    }

    fn flatten<'a>(shape: &'a egui::Shape, out: &mut Vec<&'a egui::Shape>) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    flatten(shape, out);
                }
            }
            _ => out.push(shape),
        }
    }

    /// 摊平一帧的形状，保持绘制顺序（形状 + 裁剪矩形）。
    fn ordered_shapes(output: &egui::FullOutput) -> Vec<(&egui::Shape, egui::Rect)> {
        let mut out = Vec::new();
        for clipped in &output.shapes {
            let mut shapes = Vec::new();
            flatten(&clipped.shape, &mut shapes);
            for shape in shapes {
                out.push((shape, clipped.clip_rect));
            }
        }
        out
    }

    /// 列表顶部卡片（音乐条）的填充矩形：glass_surface + 12 圆角 + 整栏宽。
    fn top_card_rect(output: &egui::FullOutput) -> egui::Rect {
        let glass = theme::glass_surface();
        let mut found = None;
        for clipped in &output.shapes {
            let mut shapes = Vec::new();
            flatten(&clipped.shape, &mut shapes);
            for shape in shapes {
                if let egui::Shape::Rect(rect) = shape {
                    if rect.fill == glass
                        && rect.corner_radius.nw == 12
                        && rect.rect.width() > 100.0
                        && rect.rect.height() > 20.0
                    {
                        found = Some(rect.rect);
                    }
                }
            }
        }
        found.expect("列表顶部卡片没有画出来")
    }

    /// 这些会话标题文字实际可见的那一段（形状矩形 ∩ 裁剪矩形）。
    fn visible_row_titles(output: &egui::FullOutput, needles: &[String]) -> Vec<(String, f32)> {
        let mut rows = Vec::new();
        for clipped in &output.shapes {
            let mut shapes = Vec::new();
            flatten(&clipped.shape, &mut shapes);
            for shape in shapes {
                let egui::Shape::Text(text) = shape else {
                    continue;
                };
                let value = text.galley.job.text.trim();
                if !needles
                    .iter()
                    .any(|needle| value.starts_with(needle.as_str()))
                {
                    continue;
                }
                let visible = text.visual_bounding_rect().intersect(clipped.clip_rect);
                if visible.height() > 0.5 {
                    rows.push((value.to_owned(), visible.top()));
                }
            }
        }
        rows
    }

    /// 但卡片槽位的背景遮罩和卡片本身都画在行之后，行不会露在音乐条身上。
    ///
    /// TD_LIST_SCROLL 把列表预置到 160pt 的滚动位置——等价于用户往下滚几行；没有这个钩子时
    /// 首行还停在卡片下方，看不出问题。
    #[test]
    fn scrolled_rows_never_paint_over_the_music_card() {
        let mut app = App::new_headless();
        app.close_topic_panel();
        fixture_chats(&mut app, 30);
        fixture_player(&mut app);
        // 无头渲染不经过 App::ui，页头毛玻璃和卡片遮罩的几何来源（内容卡片矩形）在这里补上。
        app.content_card = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 640.0));

        std::env::set_var("TD_LIST_SCROLL", "160");
        let ctx = egui::Context::default();
        let _ = render_list(&mut app, &ctx);
        let output = render_list(&mut app, &ctx);
        std::env::remove_var("TD_LIST_SCROLL");

        let card = top_card_rect(&output);
        let shapes = ordered_shapes(&output);
        let needles: Vec<String> = (0..4).map(|i| format!("Fixture {i:02}")).collect();
        let rows = visible_row_titles(&output, &needles);
        assert!(!rows.is_empty(), "预置滚动后首屏应能看到会话行");
        // 行确实钻到卡片下沿之上：页头毛玻璃抓帧才有真实内容可糊。
        assert!(
            rows.iter().any(|(_, top)| *top < card.bottom() - 0.5),
            "滚动后的行仍被裁在卡片下沿之下：页头玻璃背后没有内容可糊"
        );
        // 顶部音乐卡使用「铺满槽位」的玻璃卡：亚克力底不再叠额外的底色带，避免亮度变化
        // 和圆角外露白条。卡片铺满槽位，并画在所有列表行之后。
        let row_indices: Vec<usize> = shapes
            .iter()
            .enumerate()
            .filter_map(|(index, (shape, _))| match shape {
                egui::Shape::Text(text)
                    if needles
                        .iter()
                        .any(|needle| text.galley.job.text.trim().starts_with(needle.as_str())) =>
                {
                    Some(index)
                }
                _ => None,
            })
            .collect();
        let last_row = row_indices.iter().copied().max().unwrap_or(0);
        let card_index = shapes
            .iter()
            .position(|(shape, _)| matches!(shape, egui::Shape::Rect(rect) if rect.rect == card))
            .expect("卡片序号");
        assert!(
            card_index > last_row,
            "卡片必须画在列表行之后：{card_index} <= {last_row}"
        );
        // 落在卡片范围内的行文字必须由更晚绘制的卡片覆盖（玻璃卡约 93% 不透明，叠在行后足够）。
        for index in row_indices {
            let (shape, clip) = shapes[index];
            let egui::Shape::Text(text) = shape else {
                continue;
            };
            let visible = text.visual_bounding_rect().intersect(clip);
            if visible.intersect(card).height() <= 0.5 {
                continue;
            }
            assert!(
                card_index > index,
                "卡片内行文字露出来了：行 {index} 画在卡片 {card_index} 之后"
            );
        }
    }

    /// 媒体浮层（播放器 / 视频 / 图片查看器）打开时，后面的主界面进入空闲（冻结）状态。
    #[test]
    fn media_overlay_covers_ui_for_background_idle() {
        let mut app = App::new_headless();
        fixture_player(&mut app);
        assert!(!app.overlay_covers_ui(), "没有打开浮层时不该冻结背景");

        if let Some(player) = app.music_player.as_mut() {
            player.overlay_open = true;
        }
        assert!(app.overlay_covers_ui(), "音乐播放器面板是整窗覆盖层");

        if let Some(player) = app.music_player.as_mut() {
            player.close_overlay();
        }
        assert!(!app.overlay_covers_ui());
        app.image_viewer_open = true;
        assert!(app.overlay_covers_ui(), "图片查看器同样是整窗覆盖层");
        app.image_viewer_open = false;
        app.media_viewer_open = true;
        assert!(app.overlay_covers_ui(), "视频查看器同样是整窗覆盖层");
    }

    /// 分组栏用到的多标签夹具（未读汇总只在标签 > 1 时才画 / 算）。
    fn fixture_folder_tabs(app: &mut App) {
        use crate::data::chat_list::FolderTab;
        use crate::data::icons::Icon;
        use crate::data::text::FolderSource;
        app.folder_tabs = vec![
            FolderTab {
                name: "所有聊天".to_string(),
                icon: Icon::Chat,
                source: FolderSource::Main,
            },
            FolderTab {
                name: "未读".to_string(),
                icon: Icon::BellRing,
                source: FolderSource::Folder(1),
            },
            FolderTab {
                name: "群组".to_string(),
                icon: Icon::Users,
                source: FolderSource::Folder(2),
            },
            FolderTab {
                name: "频道".to_string(),
                icon: Icon::Megaphone,
                source: FolderSource::Folder(3),
            },
        ];
    }

    /// 会话列表每帧成本基准（手动跑）：
    /// `TD_PERF=1 cargo test --release --lib bench_chat_list_frame_cost -- --nocapture`
    ///
    #[test]
    fn bench_chat_list_frame_cost() {
        if std::env::var_os("TD_PERF").is_none() {
            return;
        }
        for rows in [200i64, 1000, 4000] {
            let mut app = App::new_headless();
            app.close_topic_panel();
            fixture_chats(&mut app, rows);
            fixture_folder_tabs(&mut app);
            let ctx = egui::Context::default();
            for _ in 0..3 {
                let _ = render_list(&mut app, &ctx);
            }
            let frames = 20u32;
            let start = std::time::Instant::now();
            for _ in 0..frames {
                let _ = render_list(&mut app, &ctx);
            }
            let cached = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;

            let start = std::time::Instant::now();
            for _ in 0..frames {
                // 清空组件状态 = 未读汇总每帧整表重算（改前的行为）。
                app.chat_list_ui = Default::default();
                let _ = render_list(&mut app, &ctx);
            }
            let uncached = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
            eprintln!(
                "[bench] chats={rows:5} cached={cached:.2} ms/frame  uncached={uncached:.2} ms/frame"
            );
        }
    }
}

#[cfg(test)]
mod ime_focus_tests {
    use super::*;

    /// 键盘弹起 / 收起时底部留白高度变化（0 ↔ 300），只要面板本身始终创建，
    /// 聚焦的 TextEdit 自动 id 就不变、焦点不丢（修复「点输入框键盘闪现即关闭」）。
    #[test]
    fn ime_inset_panel_height_changes_keep_text_edit_focus() {
        let ctx = egui::Context::default();
        let mut text = String::new();
        let mut run = |height: f32, events: Vec<egui::Event>, rect_out: &mut Rect| -> bool {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(390.0, 780.0),
                )),
                events,
                ..Default::default()
            };
            let mut focused = false;
            let mut out = ctx.run_ui(raw, |ui| {
                show_ime_inset_panel(ui, height);
                let resp = ui.add(egui::TextEdit::singleline(&mut text));
                *rect_out = resp.rect;
                focused = ui.ctx().memory(|memory| memory.has_focus(resp.id));
            });
            out.textures_delta.clear();
            focused
        };
        let mut rect = Rect::NOTHING;
        assert!(!run(0.0, vec![], &mut rect));
        let press = vec![egui::Event::PointerButton {
            pos: rect.center(),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }];
        assert!(run(0.0, press, &mut rect), "点输入框后应获得焦点");
        assert!(
            run(300.0, vec![], &mut rect),
            "键盘升起（留白面板从 0 变高）后焦点仍在，键盘不会立刻收起"
        );
        assert!(run(300.0, vec![], &mut rect), "保持聚焦");
        assert!(
            run(0.0, vec![], &mut rect),
            "键盘收起（高度回到 0）后焦点仍在"
        );
    }
}

#[cfg(test)]
mod route_fade_tests {
    use super::*;

    /// 只有视图切换才淡入：route / settings_page 变化不进淡入 key，点导航不会让
    /// 整页从 alpha 0 重新淡入。
    #[test]
    fn route_switch_does_not_restart_page_fade() {
        let mut app = App::new_headless();
        let now = std::time::Instant::now();
        app.view = AuthView::Main;
        // 首帧先建立 key，然后假装上一次淡入已经结束
        let _ = app.page_reveal(now);
        app.reveal_start = None;
        assert_eq!(app.page_reveal(now), 1.0, "首帧稳定后应该是全不透明");

        // 切路由：不重开淡入
        app.route = Route::Contacts;
        assert_eq!(app.page_reveal(now), 1.0, "切到联系人不能重开淡入");
        app.route = Route::Settings;
        app.settings_page = SettingsPage::Appearance;
        assert_eq!(app.page_reveal(now), 1.0, "设置二级页同样硬切");

        // 视图切换（登录流程之间）仍然保留淡入
        app.view = AuthView::Login;
        assert!(app.page_reveal(now) < 1.0, "视图切换仍应淡入");
    }

    fn reading_fixture(app: &mut App, chat_id: i64) {
        app.mock = false;
        app.route = Route::Chats;
        assert!(app.chats.insert_from_json(
            &serde_json::json!({
                "@type": "chat", "id": chat_id, "title": "Reading regression",
                "type": {"@type": "chatTypePrivate", "user_id": 42},
                "unread_count": 0, "last_read_inbox_message_id": 0
            }),
            &app.users
        ));
        app.messages = (1..=40).map(|id| {
            crate::store::message::message_from_json(&serde_json::json!({
                "@type": "message", "id": id, "chat_id": chat_id,
                "date": 1700000000 + id * 600,
                "sender_id": {"@type": "messageSenderUser", "user_id": 42},
                "content": {"@type": "messageText", "text": {
                    "@type": "formattedText", "text": "READING_LAYOUT_REGRESSION", "entities": []
                }}
            }), &app.users)
        }).collect();
        assert_eq!(app.messages[0].text, "READING_LAYOUT_REGRESSION");
        app.messages_loaded = true;
        app.history.has_more = false;
        app.history.pending = false;
    }

    fn reading_frame(app: &mut App, ctx: &egui::Context) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(760.0, 640.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.message_view_body(ui));
            },
        );
        output.textures_delta.clear();
        output
    }

    fn settle_reading(app: &mut App, ctx: &egui::Context) {
        for _ in 0..24 {
            let _ = reading_frame(app, ctx);
            if !app.message_detail.initial_pending {
                return;
            }
        }
        panic!("initial reading layout did not converge within 24 frames");
    }

    #[test]
    fn initial_reading_layout_is_hidden_until_first_page_arrives() {
        let mut app = App::new_headless();
        let ctx = egui::Context::default();
        let chat_id = -900000001;
        app.open_chat(chat_id);
        reading_fixture(&mut app, chat_id);
        // 首屏回包还没到：消息为空、messages_loaded=false，骨架屏挡住空态。
        app.messages.clear();
        app.messages_loaded = false;
        app.history.pending = true;
        for _ in 0..5 {
            let output = reading_frame(&mut app, &ctx);
            assert!(app.message_detail.initial_pending);
            assert_eq!(app.message_detail.initial_layouts, 0);
            assert!(app.message_detail.reading_position.is_none());
            assert!(
                !output.shapes.iter().any(|shape| match &shape.shape {
                    egui::Shape::Text(text) =>
                        text.galley.job.text.contains("READING_LAYOUT_REGRESSION"),
                    _ => false,
                }),
                "message text must not be painted during hidden layout"
            );
        }
        // 空会话回包落定：揭示空态，不再靠「内容高度连续稳定」才收尾。
        app.history.pending = false;
        app.messages_loaded = true;
        for _ in 0..3 {
            let _ = reading_frame(&mut app, &ctx);
        }
        assert!(
            !app.message_detail.initial_pending,
            "空会话回包落定后要在 1-2 帧内揭示"
        );
    }

    #[test]
    fn initial_reading_anchor_settles_before_reveal() {
        let mut app = App::new_headless();
        let ctx = egui::Context::default();
        app.open_chat(-900000002);
        reading_fixture(&mut app, -900000002);
        app.message_detail.initial_position =
            Some(super::super::reading_position::SavedReadingPosition {
                message_id: 20,
                offset: 12.0,
                bottom: false,
                read_inbox_max_id: 0,
            });
        app.message_detail.force_bottom = false;
        app.message_detail.at_bottom = false;
        let _ = reading_frame(&mut app, &ctx);
        assert!(
            app.message_detail.initial_pending,
            "one measurement is not convergence"
        );
        settle_reading(&mut app, &ctx);
        assert!(!app.message_detail.at_bottom);
        assert!(app.history.has_more_newer);
        let settled_offset = app.message_detail.scroll_offset;
        let _ = reading_frame(&mut app, &ctx);
        assert!(
            (app.message_detail.scroll_offset - settled_offset).abs() <= 1.0,
            "revealing the viewport must not move its settled anchor"
        );
        let position = app.message_detail.reading_position.unwrap();
        assert_eq!(position.message_id, 20);
        assert!(
            (position.offset - 12.0).abs() <= 1.0,
            "restored offset {}",
            position.offset
        );
    }

    /// 首屏定位目标画出后立即揭示，不再等后台 auto-fill 补页结束 / 内容高度稳定。
    /// 揭示那一帧不能把已经定位好的阅读位置挪走。
    #[test]
    fn initial_reading_anchor_reveals_without_waiting_background_fill() {
        let mut app = App::new_headless();
        let ctx = egui::Context::default();
        let chat_id = -900000004;
        app.open_chat(chat_id);
        reading_fixture(&mut app, chat_id);
        app.message_detail.initial_position =
            Some(super::super::reading_position::SavedReadingPosition {
                message_id: 20,
                offset: 12.0,
                bottom: false,
                read_inbox_max_id: 0,
            });
        app.message_detail.force_bottom = false;
        app.message_detail.at_bottom = false;
        // 首屏短页合并后 auto-fill 仍在后台跑：pending 不能被当成「还没准备好」。
        app.history.pending = true;
        let mut frames = 0;
        while app.message_detail.initial_pending {
            assert!(frames < 4, "揭示不应等待后台补页结束（已等 {frames} 帧）");
            let _ = reading_frame(&mut app, &ctx);
            frames += 1;
        }
        assert!(app.history.pending, "后台补页仍在飞时也允许揭示");
        // 揭示后的第一帧会补上历史 sentinel 并做锚点补偿。阅读锚点可能从目标行
        // 换成「顶部露出的上一行」（同一视觉位置的不同表示），所以直接测目标行
        // 的屏幕位置：揭示前后不能移动。
        let revealed_top = app
            .message_detail
            .rows
            .message_rect(20)
            .expect("定位目标行要画在视口里")
            .top();
        let _ = reading_frame(&mut app, &ctx);
        let _ = reading_frame(&mut app, &ctx);
        let settled_top = app
            .message_detail
            .rows
            .message_rect(20)
            .expect("定位目标行要画在视口里")
            .top();
        assert!(
            (settled_top - revealed_top).abs() <= 5.0,
            "揭示后目标行移动了：{revealed_top} -> {settled_top}"
        );
        assert!(app.message_detail.reading_position.is_some());
        assert!(!app.message_detail.at_bottom, "不能把阅读位置拽到底部");
    }

    /// 首屏只回 1 条（本地缓存短页）：立即显示，不对同一 anchor 退避重发；
    /// auto-fill 的 `history.pending` 仍在飞也不能把 `initial_pending` 挂住。
    #[test]
    fn short_first_page_reveals_immediately_while_auto_fill_runs() {
        let mut app = App::new_headless();
        let ctx = egui::Context::default();
        let chat_id = -900000012;
        app.open_chat(chat_id);
        reading_fixture(&mut app, chat_id);
        // 恢复成「刚打开、首屏还没回」的状态：骨架屏，空消息。
        app.messages.clear();
        app.messages_loaded = false;
        app.history.has_more = true;
        app.history.pending = true;
        app.message_detail.initial_pending = true;
        app.message_detail.initial_position = None;
        app.message_detail.pending_unread = false;
        app.message_detail.force_bottom = true;
        // open_chat 发出的首屏请求：回一条本地缓存短页。
        let key = app
            .queue
            .snapshot()
            .get("pending")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .filter_map(|item| item["key"].as_str())
                    .find(|key| key.starts_with(&format!("chat_history:{chat_id}:")))
                    .map(str::to_owned)
            })
            .expect("首屏 getChatHistory 请求");
        // 取出并完成首屏之前的请求，下面只观察短页回包后新排的 auto-fill。
        for request in app.queue.drain(0.0, 1024) {
            if let Some(done_key) = request.value().get("@extra").and_then(Value::as_str) {
                app.queue.done(done_key);
            }
        }
        app.handle_update(serde_json::json!({
            "@type": "messages",
            "@extra": key,
            "messages": [{
                "@type": "message",
                "id": 1000,
                "chat_id": chat_id,
                "date": 1_700_000_000,
                "sender_id": { "@type": "messageSenderUser", "user_id": 42 },
                "content": { "@type": "messageText", "text": {
                    "@type": "formattedText", "text": "SHORT_PAGE_REGRESSION", "entities": []
                }}
            }],
            "total_count": 1
        }));
        assert_eq!(app.messages.len(), 1, "短页立即并入窗口");
        assert!(app.messages_loaded);
        assert!(app.history.pending, "短页合并后 auto-fill 接管后台补页");
        assert!(app.message_detail.initial_pending);
        for _ in 0..3 {
            let _ = reading_frame(&mut app, &ctx);
        }
        assert!(
            !app.message_detail.initial_pending,
            "首屏短页要在 1-2 帧内揭示，不能等后台补页结束"
        );
        assert!(app.history.pending, "揭示时后台 auto-fill 仍可继续");
        let output = reading_frame(&mut app, &ctx);
        assert!(
            output.shapes.iter().any(|shape| match &shape.shape {
                egui::Shape::Text(text) => text.galley.job.text.contains("SHORT_PAGE_REGRESSION"),
                _ => false,
            }),
            "短页消息要立即画出来"
        );
        let requests = app.queue.drain(0.0, 1024);
        let history: Vec<&Value> = requests
            .iter()
            .map(|request| request.value())
            .filter(|request| {
                request.get("@type").and_then(Value::as_str) == Some("getChatHistory")
            })
            .collect();
        assert_eq!(history.len(), 1, "只应继续补一页：{history:?}");
        assert_eq!(
            history[0].get("from_message_id").and_then(Value::as_i64),
            Some(1000),
            "补页要从新的最旧一条继续：{history:?}"
        );
        assert!(
            !history.iter().any(|request| {
                request.get("from_message_id").and_then(Value::as_i64) == Some(0)
            }),
            "首屏短页不能退避重发同一 anchor：{history:?}"
        );
    }

    #[test]
    fn top_stack_and_composer_are_reserved_as_scroll_padding() {
        let mut app = App::new_headless();
        let ctx = egui::Context::default();
        let chat_id = -900000009;
        app.open_chat(chat_id);
        reading_fixture(&mut app, chat_id);
        // demo 的 open_chat 会灌入两条置顶消息（截图夹具）；本测试断言只有页头的顶部栈。
        app.pinned = Default::default();
        app.history.has_more = false;
        settle_reading(&mut app, &ctx);
        // 顶部栈（测试会话没有置顶卡 / 话题栏，只有页头浮层带）折算成内容顶部留白。
        // 期望值跟 header::BAND_H 走，改动页头留白不用再手改这个魔数。
        let band = crate::ui::pages::message::header::BAND_H;
        let top = app.message_detail.top_inset;
        assert!(
            (band - 2.0..=band + 6.0).contains(&top),
            "top inset {top}, band {band}"
        );
        // 贴底时最后一条消息停在输入条上沿：内容底部留白 = 输入条带高。
        assert!(
            (app.message_detail.max_scroll - app.message_detail.scroll_offset).abs() <= 1.0,
            "fixture must settle at the bottom"
        );
        let last = app.messages.last().map(|message| message.id).unwrap();
        let rect = app
            .message_detail
            .rows
            .message_rect(last)
            .expect("last message row must be drawn at the bottom");
        // 视口 640pt、输入条带 72pt（10 + 52 + 10）+ 列表底部呼吸留白（LIST_PAD_BOTTOM）
        // + 行间距：贴底时最后一行停在输入条上沿再往上一个留白的位置。
        let gap = 640.0 - rect.bottom();
        let pad = crate::ui::pages::message::LIST_PAD_BOTTOM as f32;
        assert!(
            (72.0 + pad - 2.0..=72.0 + pad + 16.0).contains(&gap),
            "last row must stop above the composer, gap {gap}"
        );
    }

    #[test]
    fn reopening_same_chat_does_not_inherit_previous_scroll_state() {
        let mut app = App::new_headless();
        let ctx = egui::Context::default();
        let chat_id = -900000003;
        app.open_chat(chat_id);
        reading_fixture(&mut app, chat_id);
        app.message_detail.initial_position =
            Some(super::super::reading_position::SavedReadingPosition {
                message_id: 4,
                offset: 0.0,
                bottom: false,
                read_inbox_max_id: 0,
            });
        app.message_detail.force_bottom = false;
        app.message_detail.at_bottom = false;
        settle_reading(&mut app, &ctx);
        assert!(app.message_detail.scroll_offset < app.message_detail.max_scroll - 100.0);
        let generation = app.history.generation;
        // Do not persist the test fixture into an actual account directory.
        app.selected_chat = None;
        app.open_chat(chat_id);
        assert_ne!(app.history.generation, generation);
        assert!(app.message_detail.reading_position.is_none());
        reading_fixture(&mut app, chat_id);
        settle_reading(&mut app, &ctx);
        assert!(
            (app.message_detail.max_scroll - app.message_detail.scroll_offset).abs() <= 1.0,
            "fresh open must settle at bottom rather than inherit the old offset"
        );
    }

    /// 未读边界整窗切片落地后：消息流定位到第一条未读并清掉 pending_unread，
    /// 后续帧不再被反复全量绘制 / 读上报卡住，也不会顺手发 chat_history 逐页补。
    #[test]
    fn unread_boundary_slice_lands_on_first_unread_without_path_loading() {
        let mut app = App::new_headless();
        let ctx = egui::Context::default();
        let chat_id = -900000010;
        app.open_chat(chat_id);
        reading_fixture(&mut app, chat_id);
        let message_json = |id: i64| {
            serde_json::json!({
                "@type": "message", "id": id, "chat_id": chat_id,
                "date": 1_700_000_000 + id,
                "sender_id": { "@type": "messageSenderUser", "user_id": 42 },
                "content": { "@type": "messageText", "text": {
                    "@type": "formattedText", "text": format!("m{id}"), "entities": []
                }}
            })
        };
        assert!(app.chats.insert_from_json(
            &serde_json::json!({
                "@type": "chat", "id": chat_id, "title": "Unread slice",
                "type": { "@type": "chatTypePrivate", "user_id": 42 },
                "unread_count": 500,
                "last_read_inbox_message_id": 500,
                "last_message": {
                    "id": 1000,
                    "date": 1_700_000_000,
                    "is_outgoing": false,
                    "sender_id": { "@type": "messageSenderUser", "user_id": 42 },
                    "content": { "@type": "messageText", "text": {
                        "@type": "formattedText", "text": "latest", "entities": []
                    }}
                }
            }),
            &app.users
        ));
        app.messages = (100..=140)
            .map(|id| crate::store::message::message_from_json(&message_json(id), &app.users))
            .collect();
        app.messages_loaded = true;
        app.history = super::super::HistoryPaging {
            anchor: 100,
            has_more: true,
            newest: 140,
            has_more_newer: true,
            generation: app.history.generation,
            ..Default::default()
        };
        app.message_detail.initial_pending = false;
        app.message_detail.initial_position = None;
        app.message_detail.pending_unread = false;
        app.message_detail.force_bottom = false;
        app.message_detail.at_bottom = false;
        // 清掉 open_chat / 夹具留下的队列请求，后续只观察这次跳转新发的请求。
        let drained = app.queue.drain(0.0, 1024);
        for request in &drained {
            if let Some(key) = request.value().get("@extra").and_then(Value::as_str) {
                app.queue.done(key);
            }
        }

        app.jump_to_bottom(Some(130));
        let snapshot = app.queue.snapshot();
        let key = snapshot["pending"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .filter_map(|item| item["key"].as_str())
                    .find(|key| key.starts_with("slice_jump:"))
            })
            .map(str::to_owned)
            .expect("unread boundary slice request");
        assert!(
            key.contains(":u:"),
            "old window before unread -> unread slice: {key}"
        );
        let response: Vec<Value> = (481..=520).map(&message_json).collect();
        app.handle_update(serde_json::json!({
            "@type": "messages",
            "@extra": key,
            "messages": response,
            "total_count": response.len()
        }));
        for _ in 0..4 {
            let _ = reading_frame(&mut app, &ctx);
        }
        let ids: Vec<i64> = app.messages.iter().map(|message| message.id).collect();
        assert_eq!(ids, (481..=520).collect::<Vec<_>>());
        assert_eq!(
            app.message_detail
                .jump_state
                .unread
                .map(|marker| marker.before_message_id),
            Some(501)
        );
        assert!(
            !app.message_detail.pending_unread,
            "第一条未读已经定位到，等待状态必须收敛"
        );
        assert!(
            app.message_detail.max_scroll - app.message_detail.scroll_offset > 24.0,
            "应停在未读边界附近而不是被拽到底部：offset={} max={} at_bottom={} force={}",
            app.message_detail.scroll_offset,
            app.message_detail.max_scroll,
            app.message_detail.at_bottom,
            app.message_detail.force_bottom,
        );
        let pending: Vec<String> = app
            .queue
            .snapshot()
            .get("pending")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["key"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            !pending.iter().any(|key| key.starts_with("chat_history:")),
            "未读边界定位后不能沿路径逐页补：{pending:?}"
        );

        // 再点一次置底：窗口已含未读（520 > 500），应直接整窗跳最新页并贴底，
        // 中间 521..960 仍然保持未加载，也不会因为首帧旧偏移发 older / newer 补页。
        let drained = app.queue.drain(0.0, 1024);
        for request in &drained {
            if let Some(done_key) = request.value().get("@extra").and_then(Value::as_str) {
                app.queue.done(done_key);
            }
        }
        app.jump_to_bottom(Some(515));
        let latest_key = app
            .queue
            .snapshot()
            .get("pending")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .filter_map(|item| item["key"].as_str())
                    .find(|key| key.starts_with("slice_jump:"))
            })
            .map(str::to_owned)
            .expect("latest slice request");
        assert!(
            latest_key.contains(":l:"),
            "窗口已含未读，应直接请求最新页：{latest_key}"
        );
        let latest: Vec<Value> = (961..=1000).map(&message_json).collect();
        app.handle_update(serde_json::json!({
            "@type": "messages",
            "@extra": latest_key,
            "messages": latest,
            "total_count": latest.len()
        }));
        for _ in 0..8 {
            let _ = reading_frame(&mut app, &ctx);
        }
        let ids: Vec<i64> = app.messages.iter().map(|message| message.id).collect();
        assert_eq!(ids, (961..=1000).collect::<Vec<_>>());
        assert!(!app.history.has_more_newer);
        assert!(
            app.message_detail.at_bottom,
            "最新页落地后要停在底部（offset={} max={}）",
            app.message_detail.scroll_offset, app.message_detail.max_scroll
        );
        let pending: Vec<String> = app
            .queue
            .snapshot()
            .get("pending")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["key"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            !pending.iter().any(|key| key.starts_with("chat_history:")),
            "跳最新页不能顺手加载中间页：{pending:?}"
        );
    }

    /// 同会话跳到已加载的消息：不能一帧瞬移，应跨多帧缓动，且速度先增后减。
    #[test]
    fn same_chat_message_jump_uses_eased_scroll() {
        let mut app = App::new_headless();
        let ctx = egui::Context::default();
        let chat_id = -900000021;
        app.open_chat(chat_id);
        reading_fixture(&mut app, chat_id);
        settle_reading(&mut app, &ctx);
        for _ in 0..10 {
            let _ = reading_frame(&mut app, &ctx);
        }
        let before = app.message_detail.scroll_offset;
        assert!(before > 150.0, "夹具要先停在底部：{before}");

        app.jump_to_message(5);
        let mut offsets = Vec::new();
        let mut saw_motion = false;
        for _ in 0..120 {
            let _ = reading_frame(&mut app, &ctx);
            offsets.push(app.message_detail.scroll_offset);
            let moving = app.message_detail.jump_state.scroll_motion.is_some();
            if moving {
                saw_motion = true;
            }
            if saw_motion && !moving {
                break;
            }
        }
        assert!(saw_motion, "跳转应该有缓动状态，不能直接瞬移");
        assert!(offsets.len() >= 6, "缓动应跨多帧：{offsets:?}");
        assert!(
            (offsets[0] - before).abs() <= 1.0,
            "第一帧不能已经落位：before={before} first={}",
            offsets[0]
        );
        for pair in offsets.windows(2) {
            assert!(
                pair[1] <= pair[0] + 0.5,
                "向上跳转的偏移不能回弹：{pair:?}"
            );
        }
        let end = *offsets.last().expect("frames");
        assert!(end < before - 100.0, "最终要滚到消息 5 附近：end={end}");
        let steps: Vec<f32> = offsets
            .windows(2)
            .map(|pair| (pair[0] - pair[1]).abs())
            .collect();
        let first = steps[0];
        let peak = steps.iter().copied().fold(0.0f32, f32::max);
        let last = steps[steps.len() - 1];
        assert!(
            peak > first * 2.0,
            "要加速起步而不是匀速：first={first} peak={peak}"
        );
        assert!(peak > last * 2.0, "收尾要减速：steps={steps:?}");
        assert_eq!(
            app.message_detail.jump_state.highlight_message,
            Some(5),
            "滚动途中不能把目标高亮提前耗完"
        );
        let landed = app.message_detail.scroll_offset;
        for _ in 0..5 {
            let _ = reading_frame(&mut app, &ctx);
        }
        assert!(
            (app.message_detail.scroll_offset - landed).abs() < 2.0,
            "落位后不能又被锚定补偿拽走：landed={landed} now={}",
            app.message_detail.scroll_offset
        );
    }

    /// 置底同样走缓动，并且最终仍要真正贴到底、清掉 force_bottom。
    #[test]
    fn jump_to_bottom_eases_and_still_settles_at_end() {
        let mut app = App::new_headless();
        let ctx = egui::Context::default();
        let chat_id = -900000022;
        app.open_chat(chat_id);
        reading_fixture(&mut app, chat_id);
        settle_reading(&mut app, &ctx);
        for _ in 0..10 {
            let _ = reading_frame(&mut app, &ctx);
        }
        app.jump_to_message(1);
        for _ in 0..120 {
            let _ = reading_frame(&mut app, &ctx);
            if app.message_detail.jump_state.scroll_motion.is_none() {
                break;
            }
        }
        for _ in 0..5 {
            let _ = reading_frame(&mut app, &ctx);
        }
        let before = app.message_detail.scroll_offset;
        assert!(before < 100.0, "先到消息 1 附近：{before}");
        assert!(app.message_detail.max_scroll > before + 100.0);

        app.jump_to_bottom(Some(40));
        let mut offsets = Vec::new();
        let mut saw_motion = false;
        for _ in 0..120 {
            let _ = reading_frame(&mut app, &ctx);
            offsets.push(app.message_detail.scroll_offset);
            let moving = app.message_detail.jump_state.scroll_motion.is_some();
            if moving {
                saw_motion = true;
            }
            if saw_motion && !moving && !app.message_detail.force_bottom {
                break;
            }
        }
        assert!(saw_motion, "置底应该有缓动状态");
        assert!(offsets.len() >= 6, "置底缓动应跨多帧：{offsets:?}");
        for pair in offsets.windows(2) {
            assert!(pair[1] >= pair[0] - 0.5, "向下置底不能回弹：{pair:?}");
        }
        let end = *offsets.last().expect("frames");
        let max = app.message_detail.max_scroll;
        assert!(
            (max - end).abs() < 1.0,
            "最后必须贴到底：end={end} max={max}"
        );
        assert!(app.message_detail.at_bottom);
        assert!(!app.message_detail.force_bottom, "force_bottom 要收敛清掉");
        let steps: Vec<f32> = offsets.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let first = steps[0];
        let peak = steps.iter().copied().fold(0.0f32, f32::max);
        let last = steps[steps.len() - 1];
        assert!(peak > first * 2.0, "置底也要加速起步：first={first} peak={peak}");
        assert!(peak > last * 2.0, "置底收尾要减速：steps={steps:?}");
        for _ in 0..5 {
            let _ = reading_frame(&mut app, &ctx);
        }
        assert!(app.message_detail.at_bottom, "静置几帧后仍应贴底");
        assert!(
            (app.message_detail.max_scroll - app.message_detail.scroll_offset).abs() < 1.0,
            "静置后不能漂离底部"
        );
    }
}
