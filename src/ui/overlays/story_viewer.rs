//! 全屏 Story 播放器覆盖层。
//!
//! 结构（几何，px 当 pt）：
//! - 全屏遮罩：bg-black/85，点空白关闭；
//! - 手机框：宽 min(400, 94vw, (86vh-56)*720/1280)，固定 9:16、圆角 10、黑底；
//! - 顶部分段进度条：top 8、左右 10、段间 4、高 2.5、圆角、白 25% 轨道 + 白色进度；
//! - 顶栏：top 20、左右 10，36 头像 + 13pt 名称 + 11pt 时间/LIVE 徽标 + 静音(仅视频) + 更多；
//! - 媒体区：照片/视频封面纵向铺满（视频先按静态帧）；
//! - 底部文案：黑色渐变 + 13pt 白字，折叠两行 + 「显示更多」；
//! - 播放器外：左上关闭按钮（36、白 10% 底）、左右导航箭头（40、仅多条时）；
//! - 手机框下方互动胶囊（#2a2a2a/95）：自己的故事=观看数+反应+删除；频道=观看数+分享+
//!   反应；他人的可回复故事=回复输入框；直播=消息输入+反应。
//!
//! 交互：点按左右 35% 切换、按住 220ms 暂停、Esc 关闭、
//! ←/→/空格 切换、M 静音；另按需求补了下滑关闭（当前只忽略拖动）。
//!
//! 依赖注入：播放列表由 App 从 store::stories 填好，本模块不请求 TDLib；
//! 复杂动作（回复/转发/删除/反应/分享/观看者）没有数据接口，输出 Action 由 App 处理，
//! App 侧未接的动作会 toast「未接入」。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::store::models::AvatarPhoto;
use crate::store::stories::{self as story_store, StoryItem, StoryKind};
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::telegram_symbols::{self, Symbol};
use crate::ui::components::widgets;

/// 照片故事自动播放时长。
const PHOTO_DURATION_SECS: f32 = 5.0;
/// 判定「按住暂停」的时长。
const HOLD_MS: u128 = 220;
/// 点按判定的位移容差。
const HOLD_SLOP: f32 = 8.0;
/// 手机框 9:16。
const PHONE_RATIO: f32 = 720.0 / 1280.0;
/// 手机框圆角。
const PHONE_RADIUS: f32 = 10.0;
/// 底栏与手机框间距。
const BAR_GAP: f32 = 6.0;
/// 下滑关闭阈值（pt）。
const SWIPE_CLOSE: f32 = 80.0;
/// 加载扫光的循环周期（秒）。
const SHIMMER_PERIOD: f32 = 1.6;

/// 播放器发布者信息（一个播放列表只属于一个会话）。
#[derive(Debug, Clone, Default)]
pub struct StoryPoster {
    pub chat_id: i64,
    pub title: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    /// 自己发布的故事（互动栏显示观看数 / 删除）
    pub is_self: bool,
    /// Bot 故事：不显示互动栏
    pub is_bot: bool,
    /// 频道 / 超级群：互动栏显示观看数 + 分享
    pub is_channel_or_group: bool,
    /// 发布者公开用户名（不含 @）：getInternalLink 现算故事链接的唯一输入。
    ///
    /// 没有它就没有可分享的链接，此时**不渲染**「复制链接」
    /// （不是禁用、不是点了才报错）。判定由数据层给出，这里只照着画。
    pub username: Option<String>,
}

/// 播放器动作（App 负责业务接线）。
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Close,
    /// 当前显示到第 index 条（App 标记已看、更新圆环）
    Viewed {
        chat_id: i64,
        story_id: i32,
    },
    ToggleMute,
    CopyCaption(String),
    /// 复制故事链接：getInternalLink(internalLinkTypeStory) 现算 https 链接。
    CopyLink {
        story_id: i32,
    },
    /// 删除当前故事（deleteStory + 乐观移除）
    Delete(i32),
    /// 回复当前故事（sendMessage + inputMessageReplyToStory）
    Reply {
        story_id: i32,
        text: String,
    },
    /// 设置 / 取消反应：emoji 为 None 表示取消（setStoryReaction 的 reaction_type = null）。
    ///
    /// 传「期望的最终状态」而不是「取反」：UI 知道当前点的是哪个 emoji，
    /// 再点同一个才是取消（按当前选中项判等）。
    React {
        story_id: i32,
        emoji: Option<String>,
    },
    /// 分享：打开「发送给…」会话选择器（sendMessage + inputMessageStory）。
    Share {
        story_id: i32,
    },
    /// 分享弹窗里选定的目标会话。
    ShareTo {
        chat_id: i64,
        story_id: i32,
    },
    /// 观看者列表（getStoryInteractions 第一页）。
    Viewers {
        story_id: i32,
    },
    /// 观看者列表翻页（next_offset）。
    ViewersMore {
        story_id: i32,
    },
    /// 关闭观看者弹窗（不能复用 Close：那会关掉整个播放器）。
    CloseViewers,
    /// 关闭分享弹窗。
    CloseShare,
    /// 打开链接（区域外链 / 文案信息里的链接实体）。
    OpenLink {
        url: String,
    },
    /// 点击故事区域贴纸（指向某条消息）：跳到对应会话并定位消息。
    OpenArea {
        chat_id: i64,
        message_id: i64,
    },
    /// 点击故事区域贴纸（外链）：打开链接。
    OpenAreaLink {
        url: String,
    },
    /// 保存当前故事的图片 / 视频到下载目录。
    SaveMedia {
        story_id: i32,
    },
    /// 切换「发布到主页」状态。
    TogglePosted {
        story_id: i32,
    },
}

/// 一张解码后的媒体贴图缓存。
#[derive(Default)]
struct MediaTexture {
    path: Option<PathBuf>,
    texture: Option<egui::TextureHandle>,
    size: [u32; 2],
    /// 已上屏的尺寸档下标（None = 只有 minithumbnail / 还没出图）
    tier: Option<i32>,
}

/// 故事反应的 emoji。
///
/// 只用一个 emoji：故事反应不支持选择器，爱心按钮点一次就是它。
pub const STORY_REACTION_EMOJI: &str = "❤";

/// 观看者弹窗里的一个人（App 已把 actor_id 解成名字 / 头像 / 时间文案）。
#[derive(Debug, Clone, Default)]
pub struct ViewerRow {
    pub name: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    /// 相对时间（App 用 store::stories::story_relative_time 算好）
    pub time: String,
    /// 这次互动带的反应 emoji（有反应的观看者右侧画红心）
    pub reaction: Option<String>,
}

/// 观看者弹窗状态（TDLib getStoryInteractions 的一页）。
#[derive(Debug, Clone, Default)]
pub struct ViewersState {
    pub story_id: i32,
    pub rows: Vec<ViewerRow>,
    /// 总互动数（「N 次浏览」口径与服务端一致）
    pub total: i32,
    /// 下一页游标：空串 = 没有更多
    pub next_offset: String,
    /// 正在拉下一页（列表底部画加载）
    pub loading: bool,
    /// 免费用户看过期故事只能看到反应数、看不到名单。
    /// TDLib 侧暂时拿不到这个标记，先留字段给后续接 error 分支用。
    pub limited: bool,
}

/// 分享弹窗里的一个目标会话。
#[derive(Debug, Clone, Default)]
pub struct ShareTarget {
    pub chat_id: i64,
    pub title: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
}

/// 分享故事弹窗状态（ChooseChatsPopup 的分享模式最小版）。
#[derive(Debug, Clone, Default)]
pub struct ShareState {
    pub story_id: i32,
    pub query: String,
    pub targets: Vec<ShareTarget>,
}

/// App 送进来的流式视频状态（视频故事）。
///
/// 视频由 App 用 `MediaSession`（TDLib Range 流 + GStreamer）解码并上传成贴图，
/// UI 只负责把最新一帧铺进手机框、首帧前继续画封面，外加转圈与下载百分比。
/// 照片 / 直播 / 没有文件信息的故事传 `None`，播放器退回「封面 + 固定时长」。
pub struct MediaView<'a> {
    pub texture: Option<&'a egui::TextureHandle>,
    pub size: [u32; 2],
    /// 首帧还没到 / 正在缓冲
    pub buffering: bool,
    /// TDLib 已下载百分比 0..100（未知为 None）
    pub load_percent: Option<i32>,
}

/// 一次鼠标/触摸按下（判断点按切换 / 按住暂停 / 下滑关闭）。
#[derive(Debug, Clone, Copy)]
struct DragState {
    start: Pos2,
    started: Instant,
    hold: bool,
}

/// 播放器状态（App 持有；索引 / 进度都在这里，切换只改状态）。
#[derive(Default)]
pub struct ViewerSession {
    pub open: bool,
    pub poster: StoryPoster,
    pub items: Vec<StoryItem>,
    pub index: usize,
    /// 当前条目播放进度 0..1
    pub progress: f32,
    pub paused: bool,
    pub muted: bool,
    pub menu_open: bool,
    /// 右键菜单的打开位置（None = 从右上角「更多」按钮下方展开）。
    pub menu_at: Option<Pos2>,
    pub caption_expanded: bool,
    pub reply_text: String,
    pub live_reply: String,
    /// 有弹窗（观看者 / 分享）盖在播放器上：暂停计时与视频播放。
    ///
    /// 有弹窗盖住播放器时暂停：不暂停的话，看名单的这几秒里故事会自己翻页。
    pub suspended: bool,
    /// 观看者弹窗（None = 没打开）。
    pub viewers: Option<ViewersState>,
    /// 分享到会话的弹窗（None = 没打开）。
    pub share: Option<ShareState>,
    drag: Option<DragState>,
    /// 帧间隔：首帧 / 切条后从 0 开始
    last_tick: Option<Instant>,
    media: HashMap<i32, MediaTexture>,
}

impl ViewerSession {
    /// 打开播放器：start 超界时收敛到末条。
    pub fn open(&mut self, poster: StoryPoster, items: Vec<StoryItem>, start: usize) {
        if items.is_empty() {
            return;
        }
        self.open = true;
        self.poster = poster;
        self.items = items;
        self.index = start.min(self.items.len() - 1);
        self.progress = 0.0;
        self.paused = false;
        self.menu_open = false;
        self.menu_at = None;
        self.caption_expanded = false;
        self.reply_text.clear();
        self.live_reply.clear();
        self.drag = None;
        self.suspended = false;
        self.viewers = None;
        self.share = None;
        self.last_tick = Some(Instant::now());
        self.media.clear();
    }

    /// 关闭播放器。
    pub fn close(&mut self) {
        self.open = false;
        self.media.clear();
        self.last_tick = None;
        self.drag = None;
        self.menu_open = false;
        self.menu_at = None;
        self.suspended = false;
        self.viewers = None;
        self.share = None;
    }

    pub fn current(&self) -> Option<&StoryItem> {
        self.items.get(self.index)
    }

    /// 切到指定下标（重置进度 / 折叠文案 / 清空回复）。
    fn select(&mut self, index: usize) {
        if index >= self.items.len() {
            return;
        }
        self.index = index;
        self.progress = 0.0;
        // 切条时弹窗属于上一条：关掉，否则名单 / 分享目标会错位到新故事上。
        self.viewers = None;
        self.share = None;
        self.suspended = false;
        self.caption_expanded = false;
        self.menu_at = None;
        self.reply_text.clear();
        self.live_reply.clear();
        self.last_tick = Some(Instant::now());
    }

    /// 下一条；已经在最后一条时返回 false（goNext 会关闭播放器）。
    pub fn advance(&mut self) -> bool {
        if self.index + 1 >= self.items.len() {
            return false;
        }
        self.select(self.index + 1);
        true
    }

    /// 上一条 / 重播当前（goPrev：照片进度 > 15% 或视频已播 > 1.5s 先重播）。
    fn rewind(&mut self) {
        let kind = self.items.get(self.index).map(|item| item.kind);
        match kind {
            Some(StoryKind::Photo) if self.progress > 0.15 => {
                self.progress = 0.0;
                self.last_tick = Some(Instant::now());
                return;
            }
            Some(StoryKind::Video) if self.index == 0 => {
                self.progress = 0.0;
                self.last_tick = Some(Instant::now());
                return;
            }
            _ => {}
        }
        if self.index == 0 {
            self.progress = 0.0;
            self.last_tick = Some(Instant::now());
        } else {
            self.select(self.index - 1);
        }
    }
}

/// 画播放器覆盖层，返回这一帧产生的动作。
///
/// `stream` 是 App 当前视频故事的流式会话（照片 / 直播 / 无文件信息时传 `None`）。
pub fn show(
    ui: &mut Ui,
    session: &mut ViewerSession,
    stream: Option<&MediaView<'_>>,
) -> Vec<Action> {
    let mut actions = Vec::new();
    if !session.open {
        return actions;
    }
    // 弹窗（观看者 / 分享）打开时整层让路：点弹窗外不翻条、不关播放器，
    // 进度也停住。弹窗自己画在最上面。
    let modal_open = session.viewers.is_some() || session.share.is_some();
    session.suspended = modal_open;
    let screen = ui.ctx().viewport_rect();
    // Android edge-to-edge：窗口铺满全屏、系统栏透明，外层控件（关闭钮 / 导航箭头）和
    // 手机框都要落在状态栏与手势条之间，不能再贴屏幕顶边（关闭钮会压住状态栏 / 顶部栏）。
    // 桌面 insets 为 0，safe 与 screen 相同，布局不变。
    let safe = crate::ui::safe_area_rect(ui.ctx(), screen);
    let ctx = ui.ctx().clone();
    // 帧间隔：切条/长按恢复后从 0 起算，避免一帧跳一大段进度。
    let now = Instant::now();
    let dt = session
        .last_tick
        .map(|last| (now - last).as_secs_f32().clamp(0.0, 0.1))
        .unwrap_or(0.0);
    session.last_tick = Some(now);

    // ── 键盘（每个键只消费一次，与 media_viewer 一致）───────────────
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        actions.push(Action::Close);
    }
    // 回复输入框聚焦时不抢方向键 / 空格 / M（否则打不了字），Esc 仍可关闭。
    let text_focused = ui.memory(|memory| memory.focused().is_some());
    if !text_focused {
        let can_switch = session.items.len() > 1;
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight))
            || ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Space))
        {
            if can_switch {
                if session.advance() {
                    if let Some(item) = session.current() {
                        actions.push(Action::Viewed {
                            chat_id: session.poster.chat_id,
                            story_id: item.story_id,
                        });
                    }
                } else {
                    actions.push(Action::Close);
                }
            }
        }
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
            if can_switch {
                session.rewind();
                if let Some(item) = session.current() {
                    actions.push(Action::Viewed {
                        chat_id: session.poster.chat_id,
                        story_id: item.story_id,
                    });
                }
            }
        }
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::M)) {
            actions.push(Action::ToggleMute);
        }
    }

    // ── 播放进度（照片 5s / 视频按时长；直播与不支持内容停留）────────
    let current = session.current().cloned().unwrap_or_default();
    // 视频接了流式会话时，进度由 App 每帧按播放位置写回，这里不再自增（也就不用
    // 猜时长）；照片 / 没有会话的视频仍按固定时长推进。
    let streaming_video = stream.is_some() && current.kind == StoryKind::Video;
    if !session.paused && !modal_open {
        match current.kind {
            StoryKind::Photo => session.progress += dt / PHOTO_DURATION_SECS,
            StoryKind::Video if !streaming_video => {
                let duration = current.duration.max(1.0);
                session.progress += dt / duration;
            }
            _ => {}
        }
        if session.progress >= 1.0 && !streaming_video {
            session.progress = 1.0;
            if session.items.len() > 1 && session.advance() {
                if let Some(item) = session.current() {
                    actions.push(Action::Viewed {
                        chat_id: session.poster.chat_id,
                        story_id: item.story_id,
                    });
                }
            } else {
                actions.push(Action::Close);
            }
        }
    }
    let current = session.current().cloned().unwrap_or_default();
    let poster = session.poster.clone();

    // ── 布局──────────────────
    let bar_kind = bar_kind_of(&poster, &current);
    let bar_h = match bar_kind {
        BarKind::None => 0.0,
        BarKind::Reply | BarKind::Live => 48.0,
        BarKind::My | BarKind::Channel => 52.0,
    };
    let gap = if bar_h > 0.0 { BAR_GAP } else { 0.0 };
    let max_phone_w = 400.0_f32
        .min(safe.width() * 0.94)
        .min(((safe.height() * 0.86 - 56.0) * PHONE_RATIO).max(120.0));
    let phone_w = max_phone_w;
    let phone_h = phone_w / PHONE_RATIO;
    let total_h = phone_h + gap + bar_h;
    let column_top = safe.center().y - total_h * 0.5;
    let phone = Rect::from_min_size(
        Pos2::new(safe.center().x - phone_w * 0.5, column_top),
        Vec2::new(phone_w, phone_h),
    );
    let bar = if bar_h > 0.0 {
        Some(Rect::from_min_size(
            Pos2::new(phone.left(), phone.bottom() + gap),
            Vec2::new(phone_w, bar_h),
        ))
    } else {
        None
    };
    // 顶栏按钮 / 更多菜单矩形：指针手势要先知道哪些区域不算「点按切换」。
    let top_y = phone.top() + 20.0;
    let avatar_rect = Rect::from_min_size(Pos2::new(phone.left() + 10.0, top_y), Vec2::splat(36.0));
    let more_rect = Rect::from_min_size(
        Pos2::new(phone.right() - 10.0 - 32.0, top_y + 2.0),
        Vec2::splat(32.0),
    );
    let mute_rect = if current.kind == StoryKind::Video && !current.animation {
        Some(Rect::from_min_size(
            Pos2::new(more_rect.left() - 10.0 - 32.0, top_y + 2.0),
            Vec2::splat(32.0),
        ))
    } else {
        None
    };
    // 右键查看器内容：在指针位置打开同一套故事操作菜单。
    let touch_in_frame = crate::ui::components::touch::touch_in_frame(ui.ctx());
    let secondary_pos = ui.input(|input| {
        (!touch_in_frame && input.pointer.secondary_clicked())
            .then(|| input.pointer.interact_pos())
            .flatten()
    });
    if let Some(pos) = secondary_pos {
        if phone.contains(pos) && !modal_open {
            session.menu_open = true;
            session.menu_at = Some(pos);
        }
    }
    let menu_rect = story_menu_rect(
        phone,
        more_rect,
        session.menu_at,
        story_menu_items(session, &current, &poster).len(),
    );
    let source_bottom_inset = caption_bottom_inset(ui, phone, &current, session.caption_expanded);
    let mut area_hits =
        crate::ui::pages::message::story::story_area_hits(phone, &current, source_bottom_inset);
    // 上一帧文案层的真实矩形：展开后可能超过固定 120pt，手势避让以它为准。
    let caption_rect = ui
        .ctx()
        .data(|data| data.get_temp::<Rect>(egui::Id::unique("story-viewer-caption-rect")));

    // ── 指针手势───────────────────
    let pointer = ui.input(|input| {
        (
            input.pointer.press_origin(),
            input.pointer.primary_pressed(),
            input.pointer.primary_released(),
            input.pointer.latest_pos(),
        )
    });
    let (press_origin, pressed, released, latest) = pointer;
    if pressed && !modal_open {
        if let Some(origin) = press_origin {
            // 打开「更多」菜单时，点菜单外先关菜单，不再当作媒体手势。
            if session.menu_open && !menu_rect.contains(origin) {
                session.menu_open = false;
                session.menu_at = None;
            }
            if phone.contains(origin) {
                // 顶部按钮区 / 底部文案层 / 菜单内部都不算媒体手势（这些元素
                // 的点击都 @click.stop，只有媒体区负责切换与按住暂停）。
                let top_bar = origin.y < phone.top() + 60.0;
                let caption_zone = !current.caption.trim().is_empty()
                    && caption_rect
                        .map(|rect| rect.contains(origin))
                        .unwrap_or(origin.y > phone.bottom() - 120.0);
                let in_menu = session.menu_open && menu_rect.contains(origin);
                let in_area = area_hits.iter().any(|hit| hit.rect.contains(origin));
                if !top_bar && !caption_zone && !in_menu && !in_area {
                    session.drag = Some(DragState {
                        start: origin,
                        started: Instant::now(),
                        hold: false,
                    });
                }
            }
        }
    } else if let Some(pos) = secondary_pos {
        if !phone.contains(pos) {
            session.menu_open = false;
            session.menu_at = None;
        }
    }
    if let Some(drag) = session.drag.as_mut() {
        if !drag.hold && drag.started.elapsed().as_millis() >= HOLD_MS {
            drag.hold = true;
            session.paused = true;
        }
    }
    if released {
        if let Some(drag) = session.drag.take() {
            let end = latest.unwrap_or(drag.start);
            let dx = end.x - drag.start.x;
            let dy = end.y - drag.start.y;
            let held = drag.hold;
            let quick = drag.started.elapsed().as_millis() <= 400;
            if held {
                session.paused = false;
            } else if dy > SWIPE_CLOSE && dy.abs() > dx.abs() {
                actions.push(Action::Close);
            } else if dx.abs() <= HOLD_SLOP && dy.abs() <= HOLD_SLOP && quick {
                // 单条播放器没有可切换的相邻故事，左右点按不翻页也不关闭。
                if session.items.len() > 1 {
                    let relative = (end.x - phone.left()) / phone.width().max(1.0);
                    if relative < 0.35 {
                        session.rewind();
                    } else if !session.advance() {
                        actions.push(Action::Close);
                    }
                    if let Some(item) = session.current() {
                        actions.push(Action::Viewed {
                            chat_id: session.poster.chat_id,
                            story_id: item.story_id,
                        });
                    }
                }
            }
        }
    }

    // ── 绘制 ─────────────────────────────────────────────────────────
    let mut clicked_close = false;
    let mut area_clicked = false;
    egui::Area::new(egui::Id::unique("tdeeeg-story-viewer"))
        .fixed_pos(screen.min)
        .order(egui::Order::Foreground)
        .show(&ctx, |ui| {
            ui.set_clip_rect(screen);
            ui.set_min_size(screen.size());
            let (_, background) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_black_alpha(217));
            if background.clicked() {
                clicked_close = true;
            }

            // 手机框：阴影 + 黑底 + 媒体 + 圆角遮罩。
            ui.painter()
                .add(theme::glass_shadow().as_shape(phone, egui::CornerRadius::same(10)));
            ui.painter()
                .rect_filled(phone, PHONE_RADIUS, Color32::BLACK);
            let media_rect = phone;
            paint_media(ui, &mut session.media, &current, media_rect, phone, stream);
            paint_phone_corners(ui, phone, PHONE_RADIUS);
            // 媒体区吸收点击：否则点手机框会被全屏背景层当成「点空白关闭」。
            let _ = ui.interact(
                phone,
                egui::Id::unique("story-viewer-phone"),
                Sense::click(),
            );
            // 故事区域贴纸 / 来源胶囊：绘制；区域点击在绘制后按指针位置单独处理。
            if current.kind != StoryKind::Live && current.kind != StoryKind::Unsupported {
                area_hits = crate::ui::pages::message::story::paint_story_areas(
                    ui,
                    media_rect,
                    &current,
                    source_bottom_inset,
                );
            }
            // 区域贴纸的点击：命中消息 / 外链区域后发动作，不让它落到背景关闭或切条。
            if released && !modal_open {
                if let Some(pos) = latest {
                    let top_bar = pos.y < phone.top() + 60.0;
                    let caption_zone = !current.caption.trim().is_empty()
                        && caption_rect
                            .map(|rect| rect.contains(pos))
                            .unwrap_or(pos.y > phone.bottom() - 120.0);
                    if !top_bar && !caption_zone {
                        if let Some(hit) = area_hits.iter().rev().find(|hit| hit.rect.contains(pos))
                        {
                            area_clicked = true;
                            match &hit.target {
                                crate::ui::pages::message::story::StoryAreaTargetKind::Message {
                                    chat_id,
                                    message_id,
                                } => {
                                    actions.push(Action::OpenArea {
                                        chat_id: *chat_id,
                                        message_id: *message_id,
                                    });
                                }
                                crate::ui::pages::message::story::StoryAreaTargetKind::Link {
                                    url,
                                } => {
                                    actions.push(Action::OpenAreaLink { url: url.clone() });
                                }
                            }
                        }
                    }
                }
            }

            // 顶部分段进度条。
            paint_progress_bar(ui, phone, session);

            // 顶栏：头像 / 名称 / 副标题 / 静音 / 更多。
            avatars::paint_account(
                ui,
                avatar_rect,
                &poster.title,
                poster.accent,
                poster.photo.as_ref(),
                false,
                100,
                false,
                crate::tdlib::queue::Priority::High,
            );
            ui.painter().circle_stroke(
                avatar_rect.center(),
                18.0,
                Stroke::new(1.0, Color32::from_white_alpha(102)),
            );
            let text_left = avatar_rect.right() + 10.0;
            let text_right = mute_rect.unwrap_or(more_rect).left() - 10.0;
            paint_text_top(
                ui,
                Pos2::new(text_left, top_y + 2.0),
                &poster.title,
                13.0,
                Color32::WHITE,
                (text_right - text_left).max(24.0),
            );
            // 副标题：直播显示 LIVE 徽标且不显示时间；否则相对时间，缺时间显示 2/5。
            let subtitle = if current.kind == StoryKind::Live {
                String::new()
            } else if current.date > 0 {
                story_store::story_relative_time(current.date)
            } else {
                format!("{}/{}", session.index + 1, session.items.len())
            };
            let mut subtitle_x = text_left;
            if current.kind == StoryKind::Live {
                let badge =
                    Rect::from_min_size(Pos2::new(subtitle_x, top_y + 19.0), Vec2::new(30.0, 12.0));
                ui.painter()
                    .rect_filled(badge, 2.0, Color32::from_rgb(0xEF, 0x44, 0x44));
                ui.painter().text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    "LIVE",
                    FontId::proportional(10.0),
                    Color32::WHITE,
                );
                subtitle_x = badge.right() + 6.0;
            }
            if !subtitle.is_empty() {
                ui.painter().text(
                    Pos2::new(subtitle_x, top_y + 19.0),
                    Align2::LEFT_TOP,
                    subtitle,
                    FontId::proportional(11.0),
                    Color32::from_white_alpha(179),
                );
            }
            // 静音（仅视频；动画视频为占位不可切换， 也一样但这里没有动画标记）。
            if let Some(rect) = mute_rect {
                let resp = ui.interact(rect, egui::Id::unique("story-viewer-mute"), Sense::click());
                if resp.hovered() {
                    ui.painter()
                        .circle_filled(rect.center(), 16.0, Color32::from_white_alpha(26));
                }
                let icon = if session.muted {
                    Icon::VolumeX
                } else {
                    Icon::Volume2
                };
                icons::paint(
                    ui,
                    icon,
                    Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
                    Color32::from_white_alpha(230),
                );
                if resp.clicked() {
                    actions.push(Action::ToggleMute);
                }
            }
            let more_resp = ui.interact(
                more_rect,
                egui::Id::unique("story-viewer-more"),
                Sense::click(),
            );
            if more_resp.hovered() {
                ui.painter()
                    .circle_filled(more_rect.center(), 16.0, Color32::from_white_alpha(26));
            }
            icons::paint(
                ui,
                Icon::MoreHorizontal,
                Rect::from_center_size(more_rect.center(), Vec2::splat(18.0)),
                Color32::from_white_alpha(230),
            );
            if more_resp.clicked() {
                session.menu_open = !session.menu_open;
                session.menu_at = None;
            }

            // 媒体内容：照片/视频封面；直播与不支持内容画占位说明（款分支）。
            if matches!(current.kind, StoryKind::Live | StoryKind::Unsupported) {
                ui.painter()
                    .rect_filled(media_rect, 0.0, Color32::from_black_alpha(153));
                let center = media_rect.center();
                icons::paint(
                    ui,
                    Icon::AlertTriangle,
                    Rect::from_center_size(center - Vec2::new(0.0, 16.0), Vec2::splat(40.0)),
                    Color32::from_white_alpha(128),
                );
                let label = if current.kind == StoryKind::Live {
                    crate::i18n::tr_owned("own.overlays.live_streams_aren_t_supported_yet")
                } else {
                    crate::i18n::tr_owned("own.overlays.this_type_of_story_isn_t_supported_yet")
                };
                ui.painter().text(
                    center + Vec2::new(0.0, 18.0),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(14.0),
                    Color32::from_white_alpha(179),
                );
            }

            // 底部文案：渐变 + 13pt 白字 + 两行折叠 + 显示更多。
            if !current.caption.trim().is_empty() {
                paint_caption(ui, phone, session, &current, &mut actions);
            }

            // 导航箭头（仅 items.length > 1；桌面 left/right 24）。
            if session.items.len() > 1 {
                let (left, right) = nav_rects(safe);
                for (rect, icon, forward) in [
                    (left, Icon::ChevronLeft, false),
                    (right, Icon::ChevronRight, true),
                ] {
                    let resp = ui.interact(
                        rect,
                        egui::Id::unique(("story-viewer-nav", forward)),
                        Sense::click(),
                    );
                    let bg = if resp.hovered() {
                        Color32::from_white_alpha(51)
                    } else {
                        Color32::from_white_alpha(26)
                    };
                    ui.painter().circle_filled(rect.center(), 20.0, bg);
                    icons::paint(
                        ui,
                        icon,
                        Rect::from_center_size(rect.center(), Vec2::splat(22.0)),
                        Color32::from_white_alpha(204),
                    );
                    if resp.clicked() {
                        if forward {
                            if !session.advance() {
                                actions.push(Action::Close);
                            }
                        } else {
                            session.rewind();
                        }
                        if let Some(item) = session.current() {
                            actions.push(Action::Viewed {
                                chat_id: session.poster.chat_id,
                                story_id: item.story_id,
                            });
                        }
                    }
                }
            }

            // 关闭按钮（36 圆、白 10% 底）。
            // 贴的是安全区左上角：Android 状态栏透明，按屏幕顶边摆会压住系统图标。
            let close = close_rect(safe);
            let close_resp = ui.interact(
                close,
                egui::Id::unique("story-viewer-close"),
                Sense::click(),
            );
            let close_bg = if close_resp.hovered() {
                Color32::from_white_alpha(51)
            } else {
                Color32::from_white_alpha(26)
            };
            ui.painter().circle_filled(close.center(), 18.0, close_bg);
            icons::paint(
                ui,
                Icon::Close,
                Rect::from_center_size(close.center(), Vec2::splat(20.0)),
                Color32::WHITE,
            );
            if close_resp.clicked() {
                clicked_close = true;
            }

            // 互动胶囊：胶囊本身体吸收点击，防止落到背景层。
            if let Some(bar) = bar {
                let _ = ui.interact(bar, egui::Id::unique("story-viewer-bar"), Sense::click());
                paint_bottom_bar(ui, bar, bar_kind, session, &current, &poster, &mut actions);
            }

            // 更多菜单（onMoreClick 的 ContextMenu 精简版）。
            if session.menu_open {
                paint_more_menu(
                    ui,
                    phone,
                    more_rect,
                    session,
                    &current,
                    &poster,
                    &mut actions,
                );
            }
        });

    if clicked_close && !area_clicked {
        actions.push(Action::Close);
    }
    // 弹窗画在播放器之后（同一 Order，后登记的在上）：遮罩盖住整窗，
    // 打开期间手势与进度都在上面被挡掉（见 modal_open）。
    if let Some(viewers) = session.viewers.as_mut() {
        if let Some(action) = paint_viewers_dialog(&ctx, viewers) {
            actions.push(action);
        }
    }
    if let Some(share) = session.share.as_mut() {
        if let Some(action) = paint_share_dialog(&ctx, share) {
            actions.push(action);
        }
    }
    actions
}

/// 观看者弹窗（getStoryInteractions 的一页名单）。
///
/// 行高固定 48：高度按 count*48+24 自适应，
/// 这里用可滚动列表承载同一份数据，长名单不会把弹窗撑出屏幕。
fn paint_viewers_dialog(ctx: &egui::Context, state: &mut ViewersState) -> Option<Action> {
    let mut action = None;
    let mut close = false;
    let rows = &state.rows;
    let total = state.total;
    let limited = state.limited;
    let loading = state.loading;
    let has_more = !state.next_offset.is_empty();
    let outcome = crate::ui::components::settings_kit::modal_dialog(
        ctx,
        "story-viewers",
        &crate::i18n::tr_owned("own.overlays.viewers"),
        360.0,
        |ui| {
            if total > 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "{} {}",
                        story_store::story_count_text(total as i64),
                        crate::i18n::tr_owned("own.overlays.views")
                    ))
                    .size(12.0)
                    .color(theme::text_faint()),
                );
            }
            if limited {
                // 免费用户看过期故事：只有反应数、没有名单。
                ui.label(
                    egui::RichText::new(crate::i18n::tr_owned(
                        "own.overlays.only_the_reaction_count_is_visible_not_the_list_of_users",
                    ))
                    .size(12.0)
                    .color(theme::text_faint()),
                );
            }
            if rows.is_empty() && !loading {
                ui.label(
                    egui::RichText::new(crate::i18n::tr_owned("NobodyViews"))
                        .size(13.0)
                        .color(theme::text_faint()),
                );
            }
            crate::ui::components::touch_scroll::prepare(ui, "story_viewers_scroll");
            crate::ui::components::touch_scroll::vertical("story_viewers_scroll")
                .max_height(360.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (index, row) in rows.iter().enumerate() {
                        let leading = widgets::RowLeading::Avatar {
                            title: &row.name,
                            accent: row.accent,
                            photo: row.photo.as_ref(),
                        };
                        let subtitle = if row.time.is_empty() {
                            None
                        } else {
                            Some(row.time.as_str())
                        };
                        let resp = widgets::avatar_row_with_subtitle(
                            ui,
                            &format!("story-viewer-row-{index}"),
                            leading,
                            &row.name,
                            subtitle,
                            false,
                        );
                        // 有反应的观看者右侧画一颗红心：用行矩形定位（不要用 cursor，
                        // 行是自绘的，cursor 位置与行矩形不一致）。
                        if row.reaction.is_some() {
                            telegram_symbols::paint_symbol(
                                ui,
                                Symbol::FavoriteFilled,
                                Rect::from_center_size(
                                    Pos2::new(resp.rect.right() - 22.0, resp.rect.center().y),
                                    Vec2::splat(14.0),
                                ),
                                Color32::from_rgb(0xEF, 0x44, 0x44),
                            );
                        }
                    }
                    if loading {
                        ui.label(
                            egui::RichText::new(crate::i18n::tr_owned("Loading"))
                                .size(12.0)
                                .color(theme::text_faint()),
                        );
                    } else if has_more {
                        if crate::ui::components::settings_kit::small_button(
                            ui,
                            &crate::i18n::tr_owned("own.common.load_more"),
                            false,
                        ) {
                            action = Some(Action::ViewersMore {
                                story_id: state.story_id,
                            });
                        }
                    }
                });
        },
        Some(
            |ui: &mut egui::Ui| -> crate::ui::components::settings_kit::ModalChoice {
                if crate::ui::components::settings_kit::button(
                    ui,
                    &crate::i18n::tr_owned("Close"),
                    false,
                ) {
                    crate::ui::components::settings_kit::ModalChoice::Close
                } else {
                    crate::ui::components::settings_kit::ModalChoice::None
                }
            },
        ),
    );
    if outcome.closed {
        close = true;
    }
    if close {
        // 只关弹窗，不关播放器：Modal 的 Esc / 点遮罩 / 底部「关闭」都收敛到这里。
        action = Some(Action::CloseViewers);
    }
    action
}

/// 分享弹窗：选一个会话，把故事当消息转发过去（inputMessageStory）。
///
/// 取舍：现有转发选择器（p0 ForwardDraft）按 message id 工作，塞不进 story；
/// 这里做一个最小可信实现——列出会话、点一行就发。不做多选 / 评论框
/// （那些属于 ChooseChatsPopup 的完整能力，本入口不展示）。
fn paint_share_dialog(ctx: &egui::Context, state: &mut ShareState) -> Option<Action> {
    let mut picked: Option<Action> = None;
    let story_id = state.story_id;
    let mut query = std::mem::take(&mut state.query);
    let targets = &state.targets;
    let outcome = crate::ui::components::settings_kit::modal_dialog(
        ctx,
        "story-share",
        &crate::i18n::tr("ShareSendTo", "ShareSendTo"),
        420.0,
        |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut query)
                    .hint_text(crate::i18n::tr_owned("Search"))
                    .desired_width(f32::INFINITY),
            );
            let needle = query.trim().to_lowercase();
            crate::ui::components::touch_scroll::prepare(ui, "story_share_scroll");
            crate::ui::components::touch_scroll::vertical("story_share_scroll")
                .max_height(340.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut shown = 0;
                    for target in targets {
                        if !needle.is_empty()
                            && !target.title.to_lowercase().contains(needle.as_str())
                        {
                            continue;
                        }
                        shown += 1;
                        let leading = widgets::RowLeading::Avatar {
                            title: &target.title,
                            accent: target.accent,
                            photo: target.photo.as_ref(),
                        };
                        let resp = widgets::avatar_row(
                            ui,
                            &format!("story-share-{}", target.chat_id),
                            leading,
                            &target.title,
                            false,
                        );
                        if resp.clicked() {
                            picked = Some(Action::ShareTo {
                                chat_id: target.chat_id,
                                story_id,
                            });
                        }
                    }
                    if shown == 0 {
                        ui.label(
                            egui::RichText::new(crate::i18n::tr_owned(
                                "own.appdata.no_chats_available",
                            ))
                            .size(13.0)
                            .color(theme::text_faint()),
                        );
                    }
                });
        },
        Some(
            |ui: &mut egui::Ui| -> crate::ui::components::settings_kit::ModalChoice {
                if crate::ui::components::settings_kit::button(
                    ui,
                    &crate::i18n::tr_owned("Cancel"),
                    false,
                ) {
                    crate::ui::components::settings_kit::ModalChoice::Close
                } else {
                    crate::ui::components::settings_kit::ModalChoice::None
                }
            },
        ),
    );
    state.query = query;
    // 选会话 → 发出去；取消 / Esc / 点遮罩 → 关弹窗（都不动播放器）。
    picked.or(if outcome.closed {
        Some(Action::CloseShare)
    } else {
        None
    })
}

// ── 互动栏类型─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarKind {
    None,
    My,
    Live,
    Channel,
    Reply,
}

fn bar_kind_of(poster: &StoryPoster, current: &StoryItem) -> BarKind {
    if poster.is_bot {
        return BarKind::None;
    }
    if current.kind == StoryKind::Live {
        return BarKind::Live;
    }
    if poster.is_self {
        return BarKind::My;
    }
    if poster.is_channel_or_group || !current.can_be_replied {
        return BarKind::Channel;
    }
    BarKind::Reply
}

// ── 媒体 ────────────────────────────────────────────────────────

fn paint_media(
    ui: &Ui,
    cache: &mut HashMap<i32, MediaTexture>,
    item: &StoryItem,
    rect: Rect,
    phone: Rect,
    stream: Option<&MediaView<'_>>,
) {
    let buffering = stream.map(|stream| stream.buffering).unwrap_or(false);
    // ① 视频流式会话的最新一帧（TDLib Range 流 → GStreamer → egui 贴图）
    if let Some(texture) = stream.and_then(|stream| stream.texture) {
        let size = stream.map(|stream| stream.size).unwrap_or([1, 1]);
        paint_cover(ui, rect, texture, size);
        // 中途缓冲：保留停住的这一帧，扫光从画面上掠过。
        if buffering {
            paint_loading_shimmer(ui, rect);
        }
        return;
    }
    // ② 已落盘的照片 / 视频封面（分档渐进：小档先上屏，原图到了再换）
    if let Some((texture, size)) = media_texture(ui, cache, item) {
        paint_cover(ui, rect, &texture, size);
        if buffering || (item.kind == StoryKind::Photo && !story_photo_ready(item)) {
            paint_loading_shimmer(ui, rect);
        }
        return;
    }
    // ③ 没有真实像素：用主题内置头像渐变铺满（演示数据 / 尚未下载完成），照样扫光。
    widgets::avatar_gradient_fill(ui, phone, item.gradient as usize % 7, 0);
    if item.kind == StoryKind::Photo || item.kind == StoryKind::Video {
        paint_loading_shimmer(ui, rect);
    }
}

/// 加载扫光：一条带斜角的柔和亮带从左往右扫过（周期 1.6s）。
///
/// 首帧未到扫封面、中途缓冲扫停住的最后一帧；扫光自己请求重绘，不需要外部维持动画帧。
fn paint_loading_shimmer(ui: &Ui, rect: Rect) {
    if rect.width() < 8.0 || rect.height() < 8.0 {
        return;
    }
    let time = ui.input(|input| input.time) as f32;
    let phase = (time / SHIMMER_PERIOD).fract();
    let skew = rect.height() * 0.32;
    let band = rect.width() * 0.55;
    let center = rect.left() + phase * (rect.width() + band) - band * 0.5;
    // 先压一层很淡的暗幕：亮封面（白墙/天空）上纯白扫光几乎看不见。
    ui.painter()
        .rect_filled(rect, 0.0, Color32::from_black_alpha(26));
    let steps = 16;
    let mut mesh = egui::epaint::Mesh::default();
    for step in 0..steps {
        let t0 = step as f32 / steps as f32;
        let t1 = (step + 1) as f32 / steps as f32;
        let x0 = center - band * 0.5 + band * t0;
        let x1 = center - band * 0.5 + band * t1;
        let (c0, c1) = (
            Color32::from_white_alpha(shimmer_alpha(t0)),
            Color32::from_white_alpha(shimmer_alpha(t1)),
        );
        let index = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(x0 - skew * 0.5, rect.top()), c0);
        mesh.colored_vertex(Pos2::new(x1 - skew * 0.5, rect.top()), c1);
        mesh.colored_vertex(Pos2::new(x0 + skew * 0.5, rect.bottom()), c0);
        mesh.colored_vertex(Pos2::new(x1 + skew * 0.5, rect.bottom()), c1);
        mesh.add_triangle(index, index + 1, index + 2);
        mesh.add_triangle(index + 1, index + 3, index + 2);
    }
    ui.painter()
        .with_clip_rect(rect)
        .add(egui::Shape::mesh(mesh));
    ui.ctx().request_repaint();
}

/// 亮带横向权重：中间最亮、两侧平滑降到 0（峰值约 20% 白）。
fn shimmer_alpha(t: f32) -> u8 {
    let x = (t * 2.0 - 1.0).abs().clamp(0.0, 1.0);
    let falloff = 1.0 - x;
    (falloff * falloff * 78.0).round().clamp(0.0, 255.0) as u8
}

/// 照片的原图（任意一档 / 封面）是否已经落盘；只有 minithumbnail 时仍算加载中。
fn story_photo_ready(item: &StoryItem) -> bool {
    best_ready_story_media(item).is_some()
}

/// 取（必要时解码 + 上传贴图）媒体贴图。
///
/// 分档渐进：已落盘的最大一档先用
/// 没有就画 minithumbnail，并排下一档下载；小档上屏后再排原图，图片「先糊后清」。
fn media_texture(
    ui: &Ui,
    cache: &mut HashMap<i32, MediaTexture>,
    item: &StoryItem,
) -> Option<(egui::TextureHandle, [u32; 2])> {
    let entry = cache.entry(item.story_id).or_default();
    if let Some((tier, path)) = best_ready_story_media(item) {
        let stale = entry.texture.is_none() || entry.path.as_deref() != Some(path.as_path());
        if stale {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Some((width, height, rgba)) = decode_story_image(&bytes) {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [width as usize, height as usize],
                        &rgba,
                    );
                    entry.texture = Some(ui.ctx().load_texture(
                        format!("story-viewer-media-{}", item.story_id),
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                    entry.size = [width, height];
                    entry.path = Some(path);
                    entry.tier = tier;
                }
            }
        }
    }
    if entry.texture.is_none() {
        if let Some(mini) = item.photo.as_ref().and_then(|photo| photo.mini.as_deref()) {
            // minithumbnail 要铺满整个手机框（放大十几倍）：先糊成磨砂面，原图落盘前
            // 它是一层平滑的构图色雾，而不是被放大的马赛克。
            if let Some((width, height, rgba)) =
                crate::ui::components::mini_thumb::frosted_rgba(mini)
            {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [width as usize, height as usize],
                    &rgba,
                );
                entry.texture = Some(ui.ctx().load_texture(
                    format!("story-viewer-mini-{}", item.story_id),
                    image,
                    egui::TextureOptions::LINEAR,
                ));
                entry.size = [width, height];
            }
        }
    }
    if let Some(file_id) = next_story_download(item, entry.texture.is_some()) {
        avatars::request_download(file_id, crate::tdlib::queue::Priority::High);
    }
    entry.texture.clone().map(|texture| (texture, entry.size))
}

/// 已落盘的最大一档：先看 `photo_tiers`（大→小），再退回封面 `photo`。
///
/// 本地路径走 `media_cache::resolve_local`：故事对象里的 `local.path` 只在解析那一刻
/// 有值，`updateFile` 之后的变化只有 `store::media_files` 这张全局表拿得到。
fn best_ready_story_media(item: &StoryItem) -> Option<(Option<i32>, PathBuf)> {
    for (index, tier) in item.photo_tiers.iter().enumerate().rev() {
        if let Some(path) = resolve_story_file(tier) {
            return Some((Some(index as i32), path));
        }
    }
    item.photo
        .as_ref()
        .and_then(|photo| resolve_story_file(photo).map(|path| (None, path)))
}

fn resolve_story_file(photo: &AvatarPhoto) -> Option<PathBuf> {
    crate::ui::pages::message::media_cache::resolve_local(
        photo.file_id,
        photo.local_path.as_deref(),
    )
    .filter(|path| path.is_file())
}

/// 下一档要排的文件：还没出图时先要最小档，已经上屏就直取原图。
///
/// 已经落盘的档位不再重复排队（`request_download` 虽会去重，但没必要每帧都问）。
fn next_story_download(item: &StoryItem, has_pixels: bool) -> Option<i32> {
    if item.photo_tiers.is_empty() {
        // 封面已经落盘时别再排：否则每帧都发一次 downloadFile（实际会把 TDLib 的
        // 下载槽刷满，故事视频本体永远排不上号）。
        let photo = item.photo.as_ref()?;
        if resolve_story_file(photo).is_some() {
            return None;
        }
        return Some(photo.file_id).filter(|file_id| *file_id > 0);
    }
    let tier = if has_pixels {
        item.photo_tiers.last()?
    } else {
        item.photo_tiers.first()?
    };
    if resolve_story_file(tier).is_some() {
        return None;
    }
    Some(tier.file_id).filter(|file_id| *file_id > 0)
}

/// 解码图片字节为 RGBA（长边压到 1080 以内，够 9:16 手机框 2x 显示）。
pub(crate) fn decode_story_image(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let image = crate::ui::components::image_decode::decode(bytes).ok()?;
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return None;
    }
    let max_side = 1080_u32;
    let scale = (max_side as f32 / width.max(height) as f32).min(1.0);
    if scale < 1.0 {
        let new_w = ((width as f32 * scale).round() as u32).max(1);
        let new_h = ((height as f32 * scale).round() as u32).max(1);
        let resized = image::imageops::resize(
            &image.to_rgba8(),
            new_w,
            new_h,
            image::imageops::FilterType::Triangle,
        );
        let (w, h) = (resized.width(), resized.height());
        Some((w, h, resized.into_raw()))
    } else {
        let rgba = image.to_rgba8();
        let (w, h) = (rgba.width(), rgba.height());
        Some((w, h, rgba.into_raw()))
    }
}

/// object-cover：按 UV 裁切贴图，铺满 rect 且保持比例。
pub(crate) fn paint_cover(ui: &Ui, rect: Rect, texture: &egui::TextureHandle, size: [u32; 2]) {
    let tex_w = size[0].max(1) as f32;
    let tex_h = size[1].max(1) as f32;
    let tex_ratio = tex_w / tex_h;
    let rect_ratio = rect.width() / rect.height().max(1.0);
    let uv = if tex_ratio > rect_ratio {
        let visible = rect_ratio / tex_ratio;
        let u0 = (1.0 - visible) * 0.5;
        Rect::from_min_max(Pos2::new(u0, 0.0), Pos2::new(u0 + visible, 1.0))
    } else {
        let visible = tex_ratio / rect_ratio;
        let v0 = (1.0 - visible) * 0.5;
        Rect::from_min_max(Pos2::new(0.0, v0), Pos2::new(1.0, v0 + visible))
    };
    ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
}

/// 手机框圆角遮罩：四个角用三角形扇补一块遮罩色（egui 没有矢量裁切）。
fn paint_phone_corners(ui: &Ui, phone: Rect, radius: f32) {
    // 遮罩色与全屏遮罩一致：手机框外是黑 85%，圆角缺口透出同一层。
    let color = Color32::from_black_alpha(217);
    let corners = [
        (
            phone.left_top(),
            Pos2::new(phone.left() + radius, phone.top() + radius),
            180.0_f32,
        ),
        (
            phone.right_top(),
            Pos2::new(phone.right() - radius, phone.top() + radius),
            270.0,
        ),
        (
            phone.right_bottom(),
            Pos2::new(phone.right() - radius, phone.bottom() - radius),
            0.0,
        ),
        (
            phone.left_bottom(),
            Pos2::new(phone.left() + radius, phone.bottom() - radius),
            90.0,
        ),
    ];
    let steps = 8;
    for (corner, center, start) in corners {
        for step in 0..steps {
            let a0 = (start + 90.0 * step as f32 / steps as f32).to_radians();
            let a1 = (start + 90.0 * (step + 1) as f32 / steps as f32).to_radians();
            let p0 = Pos2::new(center.x + radius * a0.cos(), center.y + radius * a0.sin());
            let p1 = Pos2::new(center.x + radius * a1.cos(), center.y + radius * a1.sin());
            ui.painter().add(egui::Shape::convex_polygon(
                vec![corner, p0, p1],
                color,
                Stroke::NONE,
            ));
        }
    }
}

// ── 外层控件（安全区内）────────────────────────────────────────

/// 关闭按钮矩形：贴安全区左上角（16pt 内边距、36 圆）。
///
/// 参数是安全区矩形而不是屏幕矩形：Android 状态栏透明且浮层铺满全屏，按屏幕顶边摆
/// 会让关闭钮压住状态栏 / 顶部标题栏。
fn close_rect(safe: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(safe.left() + 16.0, safe.top() + 16.0),
        Vec2::splat(36.0),
    )
}

/// 左右导航箭头矩形：贴安全区左右边缘、纵向居中（边距 24、钮 40）。
fn nav_rects(safe: Rect) -> (Rect, Rect) {
    (
        Rect::from_center_size(
            Pos2::new(safe.left() + 24.0 + 20.0, safe.center().y),
            Vec2::splat(40.0),
        ),
        Rect::from_center_size(
            Pos2::new(safe.right() - 24.0 - 20.0, safe.center().y),
            Vec2::splat(40.0),
        ),
    )
}

// ── 进度条 / 顶栏 / 文案 ────────────────────────────────────────

fn paint_progress_bar(ui: &Ui, phone: Rect, session: &ViewerSession) {
    let count = session.items.len();
    if count == 0 {
        return;
    }
    let gap = 4.0;
    let left = phone.left() + 10.0;
    let right = phone.right() - 10.0;
    let total = right - left;
    let seg_w = ((total - gap * (count.saturating_sub(1)) as f32) / count as f32).max(1.0);
    let y = phone.top() + 8.0;
    for index in 0..count {
        let x = left + index as f32 * (seg_w + gap);
        let track = Rect::from_min_size(Pos2::new(x, y), Vec2::new(seg_w, 2.5));
        ui.painter()
            .rect_filled(track, 1.25, Color32::from_white_alpha(64));
        let progress = if index < session.index {
            1.0
        } else if index > session.index {
            0.0
        } else {
            session.progress.clamp(0.0, 1.0)
        };
        if progress > 0.0 {
            let fill = Rect::from_min_size(Pos2::new(x, y), Vec2::new(seg_w * progress, 2.5));
            ui.painter()
                .rect_filled(fill, 1.25_f32.min(fill.width() * 0.5), Color32::WHITE);
        }
    }
}

/// 文案每个字符上的叠加样式（由 `caption.entities` 逐字符展开）。
#[derive(Clone, Default, PartialEq)]
struct CaptionCharStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    brand: bool,
    link: Option<String>,
}

/// 文案里的一段可点击链接（字符区间，左闭右开）。
struct CaptionLink {
    lo: usize,
    hi: usize,
    url: String,
}

/// UTF-16 偏移 + 长度 → 字符下标区间（TDLib 实体按 UTF-16 计）。
fn utf16_range_to_chars(text: &str, offset: i32, length: i32) -> Option<(usize, usize)> {
    if offset < 0 || length <= 0 {
        return None;
    }
    let start = offset as usize;
    let end = start + length as usize;
    let mut utf16 = 0usize;
    let mut char_idx = 0usize;
    let mut lo: Option<usize> = None;
    let mut hi: Option<usize> = None;
    for ch in text.chars() {
        if utf16 == start && lo.is_none() {
            lo = Some(char_idx);
        }
        if utf16 == end && hi.is_none() {
            hi = Some(char_idx);
        }
        utf16 += ch.len_utf16();
        char_idx += 1;
    }
    if utf16 == start && lo.is_none() {
        lo = Some(char_idx);
    }
    if utf16 == end && hi.is_none() {
        hi = Some(char_idx);
    }
    match (lo, hi) {
        (Some(lo), Some(hi)) if hi > lo => Some((lo, hi)),
        _ => None,
    }
}

/// 把带实体的文案排成 LayoutJob（粗斜体 / 下划线 / 删除线 / 代码 / 链接色），
/// 同时返回可点击链接的字符区间。`max_rows == 0` 表示不限行数。
fn caption_layout(
    text: &str,
    entities: &[crate::store::message::TextEntity],
    max_text_w: f32,
    max_rows: usize,
) -> (egui::text::LayoutJob, Vec<CaptionLink>) {
    let mut job = egui::text::LayoutJob::default();
    let mut links: Vec<CaptionLink> = Vec::new();
    let char_count = text.chars().count();
    if char_count == 0 {
        job.wrap.max_width = max_text_w.max(1.0);
        return (job, links);
    }
    let byte_at: Vec<usize> = text
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(text.len()))
        .collect();
    let mut styles = vec![CaptionCharStyle::default(); char_count];
    for entity in entities {
        let Some((lo, hi)) = utf16_range_to_chars(text, entity.offset, entity.length) else {
            continue;
        };
        let slice = || {
            text.get(byte_at[lo]..byte_at[hi])
                .unwrap_or_default()
                .to_owned()
        };
        let mut flags = CaptionCharStyle::default();
        let mut link: Option<String> = None;
        match entity.kind.as_str() {
            "textEntityTypeBold" => flags.bold = true,
            "textEntityTypeItalic" => flags.italic = true,
            "textEntityTypeUnderline" => flags.underline = true,
            "textEntityTypeStrikethrough" => flags.strike = true,
            "textEntityTypeCode" => flags.code = true,
            "textEntityTypeMention" => {
                flags.brand = true;
                let value = slice();
                if !value.trim().is_empty() {
                    link = Some(value.trim().to_owned());
                }
            }
            "textEntityTypeMentionName" => {
                flags.brand = true;
                if entity.user_id > 0 {
                    link = Some(format!("tg://user?id={}", entity.user_id));
                }
            }
            "textEntityTypeHashtag" | "textEntityTypeCashtag" | "textEntityTypeBotCommand" => {
                flags.brand = true
            }
            "textEntityTypeTextUrl" => {
                flags.brand = true;
                let url = entity.url.trim();
                if !url.is_empty() {
                    link = Some(url.to_owned());
                }
            }
            "textEntityTypeUrl" => {
                flags.brand = true;
                let url = slice();
                let url = url.trim();
                if !url.is_empty() {
                    link = Some(url.to_owned());
                }
            }
            "textEntityTypeEmailAddress" => {
                flags.brand = true;
                link = Some(format!("mailto:{}", slice()));
            }
            "textEntityTypePhoneNumber" => {
                flags.brand = true;
                link = Some(slice());
            }
            _ => {}
        }
        for slot in &mut styles[lo..hi] {
            slot.bold |= flags.bold;
            slot.italic |= flags.italic;
            slot.underline |= flags.underline;
            slot.strike |= flags.strike;
            slot.code |= flags.code;
            slot.brand |= flags.brand;
            if slot.link.is_none() {
                slot.link = link.clone();
            }
        }
    }
    let base_link_color = theme::link();
    let mut index = 0usize;
    while index < char_count {
        let style = styles[index].clone();
        let mut end = index + 1;
        while end < char_count && styles[end] == style {
            end += 1;
        }
        let color = if style.brand || style.link.is_some() {
            base_link_color
        } else {
            Color32::WHITE
        };
        let font_id = if style.code {
            FontId::monospace(12.0)
        } else if style.bold {
            theme::bold_font(13.0)
        } else {
            FontId::proportional(13.0)
        };
        let mut format = egui::TextFormat {
            font_id,
            color,
            italics: style.italic,
            ..Default::default()
        };
        if style.underline {
            format.underline = Stroke::new(1.0, color);
        }
        if style.strike {
            format.strikethrough = Stroke::new(1.0, color);
        }
        job.append(&text[byte_at[index]..byte_at[end]], 0.0, format);
        if let Some(url) = style.link.as_ref() {
            match links.last_mut() {
                Some(last) if last.hi == index && last.url == *url => last.hi = end,
                _ => links.push(CaptionLink {
                    lo: index,
                    hi: end,
                    url: url.clone(),
                }),
            }
        }
        index = end;
    }
    job.wrap.max_width = max_text_w.max(1.0);
    job.wrap.max_rows = if max_rows == 0 { usize::MAX } else { max_rows };
    if max_rows > 0 {
        job.wrap.overflow_character = Some('…');
    }
    (job, links)
}

/// 给展开后的文案里的链接按行注册热区，点击后打开对应链接。
fn register_caption_links(
    ui: &Ui,
    origin: Pos2,
    galley: &egui::Galley,
    links: &[CaptionLink],
    actions: &mut Vec<Action>,
) {
    if links.is_empty() {
        return;
    }
    let mut char_cursor = 0usize;
    for (row_idx, placed) in galley.rows.iter().enumerate() {
        let row_start = char_cursor;
        let row_chars = placed.row.glyphs.len();
        char_cursor = row_start + row_chars + usize::from(placed.ends_with_newline);
        let row_end = row_start + row_chars;
        for link in links {
            let from = link.lo.max(row_start);
            let to = link.hi.min(row_end);
            if from >= to {
                continue;
            }
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for glyph in placed
                .row
                .glyphs
                .get((from - row_start)..(to - row_start))
                .unwrap_or_default()
            {
                min_x = min_x.min(glyph.pos.x);
                max_x = max_x.max(glyph.pos.x + glyph.advance_width);
            }
            if !min_x.is_finite() || max_x <= min_x {
                continue;
            }
            let rect = Rect::from_min_max(
                origin + Vec2::new(min_x, placed.pos.y),
                origin + Vec2::new(max_x, placed.pos.y + placed.row.size.y),
            );
            let resp = ui
                .interact(
                    rect,
                    egui::Id::unique(("story-viewer-caption-link", link.lo, row_idx)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                actions.push(Action::OpenLink {
                    url: link.url.clone(),
                });
            }
        }
    }
}

fn paint_caption(
    ui: &mut Ui,
    phone: Rect,
    session: &mut ViewerSession,
    item: &StoryItem,
    actions: &mut Vec<Action>,
) {
    let max_text_w = phone.width() - 24.0;
    let (full_job, _) = caption_layout(&item.caption, &item.caption_entities, max_text_w, 0);
    let full = ui.painter().layout_job(full_job);
    let overflow = full.rows.len() > 2;
    let (job, links) = caption_layout(
        &item.caption,
        &item.caption_entities,
        max_text_w,
        if session.caption_expanded { 0 } else { 2 },
    );
    let galley = ui.painter().layout_job(job);
    let text_h = galley.size().y;
    let btn_h = if overflow { 18.0 } else { 0.0 };
    let gradient_h = 32.0 + text_h + btn_h + 12.0;
    let gradient = Rect::from_min_max(
        Pos2::new(phone.left(), phone.bottom() - gradient_h),
        phone.right_bottom(),
    );
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::unique("story-viewer-caption-rect"), gradient);
    });
    paint_vertical_gradient(
        ui,
        gradient,
        Color32::from_black_alpha(0),
        Color32::from_black_alpha(184),
    );
    let text_pos = Pos2::new(phone.left() + 12.0, phone.bottom() - 12.0 - btn_h - text_h);
    ui.painter()
        .galley(text_pos, galley.clone(), Color32::WHITE);
    // 整块文案层点击也能展开 / 收起；先登记它，
    // 链接与「显示更多 / 收起」按钮后登记才能在各自矩形上胜出。
    let caption_resp = ui.interact(
        gradient,
        egui::Id::unique("story-viewer-caption"),
        Sense::click(),
    );
    if caption_resp.clicked() && overflow {
        session.caption_expanded = !session.caption_expanded;
    }
    if session.caption_expanded && overflow {
        register_caption_links(ui, text_pos, &galley, &links, actions);
    }
    if btn_h > 0.0 {
        let btn_rect = Rect::from_min_size(
            Pos2::new(phone.left() + 12.0, text_pos.y + text_h + 2.0),
            Vec2::new(140.0, btn_h),
        );
        let resp = ui.interact(
            btn_rect,
            egui::Id::unique("story-viewer-caption-more"),
            Sense::click(),
        );
        let label = if session.caption_expanded {
            crate::i18n::tr_owned("own.common.collapse")
        } else {
            crate::i18n::tr_owned("StarMySubscriptionsExpand")
        };
        ui.painter().text(
            btn_rect.left_top(),
            Align2::LEFT_TOP,
            label,
            FontId::proportional(12.0),
            Color32::from_white_alpha(217),
        );
        if resp.clicked() {
            session.caption_expanded = !session.caption_expanded;
        }
    }
}

/// 来源胶囊的底部安全区：有文案时让到文案渐变层上方，避免压住底部内容。
fn caption_bottom_inset(ui: &Ui, phone: Rect, item: &StoryItem, caption_expanded: bool) -> f32 {
    let base = 20.0;
    if item.caption.trim().is_empty() {
        return base;
    }
    let max_text_w = phone.width() - 24.0;
    let (full_job, _) = caption_layout(&item.caption, &item.caption_entities, max_text_w, 0);
    let overflow = ui.painter().layout_job(full_job).rows.len() > 2;
    let (job, _) = caption_layout(
        &item.caption,
        &item.caption_entities,
        max_text_w,
        if caption_expanded { 0 } else { 2 },
    );
    let text_h = ui.painter().layout_job(job).size().y;
    let btn_h = if overflow { 18.0 } else { 0.0 };
    (32.0 + text_h + btn_h + 12.0 + 6.0).max(base)
}

/// 竖直渐变（顶部透明 → 底部黑 72%）；一条 mesh，避免逐条 rect 的接缝。
fn paint_vertical_gradient(ui: &Ui, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::epaint::Mesh::default();
    let steps = 12;
    for step in 0..steps {
        let t0 = step as f32 / steps as f32;
        let t1 = (step + 1) as f32 / steps as f32;
        let y0 = rect.top() + rect.height() * t0;
        let y1 = rect.top() + rect.height() * t1;
        let c0 = lerp_color(top, bottom, t0);
        let c1 = lerp_color(top, bottom, t1);
        let index = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(rect.left(), y0), c0);
        mesh.colored_vertex(Pos2::new(rect.right(), y0), c0);
        mesh.colored_vertex(Pos2::new(rect.left(), y1), c1);
        mesh.colored_vertex(Pos2::new(rect.right(), y1), c1);
        mesh.add_triangle(index, index + 1, index + 2);
        mesh.add_triangle(index + 1, index + 3, index + 2);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// 左上角锚点的单行省略文字（名称 / 文案行）。
fn paint_text_top(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, max_w: f32) {
    if text.is_empty() || max_w <= 0.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos, galley, color);
}

// ── 底部互动胶囊 ────────────────────────────────────────────────

fn paint_bottom_bar(
    ui: &mut Ui,
    bar: Rect,
    kind: BarKind,
    session: &mut ViewerSession,
    current: &StoryItem,
    _poster: &StoryPoster,
    actions: &mut Vec<Action>,
) {
    ui.painter()
        .add(theme::glass_shadow().as_shape(bar, egui::CornerRadius::same(26)));
    ui.painter().rect_filled(
        bar,
        bar.height() * 0.5,
        Color32::from_rgba_unmultiplied(0x2a, 0x2a, 0x2a, 242),
    );
    let inner = bar.shrink2(Vec2::new(14.0, 8.0));
    match kind {
        BarKind::None => {}
        BarKind::My => {
            // 观看数（viewsLabel：有观看数显示「N 次浏览」，否则「暂无浏览」）。
            let views = if current.view_count > 0 {
                format!(
                    "{} {}",
                    story_store::story_count_text(current.view_count as i64),
                    crate::i18n::tr_owned("own.overlays.views")
                )
            } else {
                crate::i18n::tr_owned("NobodyViews")
            };
            ui.painter().text(
                Pos2::new(inner.left() + 4.0, inner.center().y),
                Align2::LEFT_CENTER,
                views.as_str(),
                FontId::proportional(13.0),
                Color32::from_white_alpha(230),
            );
            // 观看数点开观看者名单。
            // 没有观看数就没有名单可看：不注册热区，避免点出一份空列表。
            if current.view_count > 0 {
                let views_w = ui
                    .painter()
                    .layout_no_wrap(
                        views.clone(),
                        FontId::proportional(13.0),
                        Color32::from_white_alpha(230),
                    )
                    .size()
                    .x;
                let views_rect = Rect::from_min_size(
                    Pos2::new(inner.left(), inner.center().y - 11.0),
                    Vec2::new(views_w + 10.0, 22.0),
                );
                let resp = ui.interact(
                    views_rect,
                    egui::Id::unique(("story-viewer-views", current.story_id)),
                    Sense::click(),
                );
                if resp.clicked() {
                    actions.push(Action::Viewers {
                        story_id: current.story_id,
                    });
                }
            }
            let mut icon_x = inner.left()
                + 4.0
                + ui.painter()
                    .layout_no_wrap(
                        views.clone(),
                        FontId::proportional(13.0),
                        Color32::from_white_alpha(230),
                    )
                    .size()
                    .x
                + 12.0;
            if current.reaction_count > 0 {
                telegram_symbols::paint_symbol(
                    ui,
                    Symbol::FavoriteFilled,
                    Rect::from_min_size(
                        Pos2::new(icon_x, inner.center().y - 7.0),
                        Vec2::splat(14.0),
                    ),
                    Color32::from_rgb(0xEF, 0x44, 0x44),
                );
                icon_x += 18.0;
                ui.painter().text(
                    Pos2::new(icon_x, inner.center().y),
                    Align2::LEFT_CENTER,
                    story_store::story_count_text(current.reaction_count as i64),
                    FontId::proportional(13.0),
                    Color32::from_white_alpha(230),
                );
            }
            let delete_rect = Rect::from_center_size(
                Pos2::new(inner.right() - 18.0, inner.center().y),
                Vec2::splat(36.0),
            );
            let resp = ui.interact(
                delete_rect,
                egui::Id::unique("story-viewer-delete"),
                Sense::click(),
            );
            if resp.hovered() {
                ui.painter().circle_filled(
                    delete_rect.center(),
                    18.0,
                    Color32::from_white_alpha(26),
                );
            }
            icons::paint(
                ui,
                Icon::Trash2,
                Rect::from_center_size(delete_rect.center(), Vec2::splat(18.0)),
                if resp.hovered() {
                    Color32::from_rgb(0xF8, 0x71, 0x71)
                } else {
                    Color32::from_white_alpha(204)
                },
            );
            if resp.clicked() {
                // 删除入口由 can_be_deleted 决定（V1）：能删才画，不能删就不画，
                // 不再留一个点了只弹「未接入」的按钮。
                if current.can_be_deleted {
                    actions.push(Action::Delete(current.story_id));
                }
            }
        }
        BarKind::Channel => {
            let eye_rect = Rect::from_center_size(
                Pos2::new(inner.left() + 14.0, inner.center().y),
                Vec2::splat(18.0),
            );
            icons::paint(ui, Icon::Eye, eye_rect, Color32::from_white_alpha(230));
            ui.painter().text(
                Pos2::new(eye_rect.right() + 4.0, inner.center().y),
                Align2::LEFT_CENTER,
                story_store::story_count_text(current.view_count as i64),
                FontId::proportional(13.0),
                Color32::from_white_alpha(230),
            );
            let share_rect = Rect::from_center_size(
                Pos2::new(inner.right() - 18.0 - 40.0, inner.center().y),
                Vec2::splat(36.0),
            );
            let like_rect = Rect::from_center_size(
                Pos2::new(inner.right() - 18.0, inner.center().y),
                Vec2::splat(36.0),
            );
            paint_round_icon_button(ui, share_rect, Icon::Share2, actions, || Action::Share {
                story_id: current.story_id,
            });
            paint_heart_button(ui, like_rect, current, actions);
        }
        BarKind::Reply | BarKind::Live => {
            let is_live = kind == BarKind::Live;
            let send_w = 36.0;
            let gap = 8.0;
            let input = Rect::from_min_max(
                Pos2::new(inner.left(), inner.center().y - 18.0),
                Pos2::new(inner.right() - send_w - gap, inner.center().y + 18.0),
            );
            ui.painter()
                .rect_filled(input, input.height() * 0.5, Color32::from_white_alpha(26));
            let text = if is_live {
                &mut session.live_reply
            } else {
                &mut session.reply_text
            };
            let placeholder = if is_live {
                crate::i18n::tr_owned("own.overlays.send_a_live_message")
            } else {
                crate::i18n::tr_owned("own.overlays.reply_to_story")
            };
            let edit_rect = input.shrink2(Vec2::new(12.0, 6.0));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(edit_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            let response = child.add(
                egui::TextEdit::singleline(text)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::same(0))
                    .desired_width(edit_rect.width())
                    .font(FontId::proportional(13.0))
                    .text_color(Color32::WHITE)
                    .hint_text(
                        egui::RichText::new(placeholder).color(Color32::from_white_alpha(102)),
                    ),
            );
            let send_rect = Rect::from_min_size(
                Pos2::new(inner.right() - send_w, inner.center().y - 18.0),
                Vec2::splat(send_w),
            );
            let send_enabled = !text.trim().is_empty();
            let send_resp = ui.interact(
                send_rect,
                egui::Id::unique(("story-viewer-send", is_live)),
                Sense::click(),
            );
            if send_resp.hovered() && send_enabled {
                ui.painter()
                    .circle_filled(send_rect.center(), 18.0, Color32::from_white_alpha(26));
            }
            icons::paint(
                ui,
                Icon::Send,
                Rect::from_center_size(send_rect.center(), Vec2::splat(18.0)),
                if send_enabled {
                    Color32::from_white_alpha(230)
                } else {
                    Color32::from_white_alpha(102)
                },
            );
            let submitted = (send_resp.clicked() && send_enabled)
                || (response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)));
            if submitted {
                let content = text.trim().to_owned();
                if !content.is_empty() {
                    actions.push(Action::Reply {
                        story_id: current.story_id,
                        text: content,
                    });
                    text.clear();
                }
            }
            if is_live {
                let like_rect = Rect::from_min_size(
                    Pos2::new(inner.right() - send_w, input.top()),
                    Vec2::splat(send_w),
                );
                let _ = like_rect;
                // 直播栏的反应按钮与发送并排：顺序是 input / send / heart
                // 这里 input 已让出 send 宽度，heart 放在输入框右侧会挤，故并入发送钮右侧留白。
            }
        }
    }
}

fn paint_heart_button(ui: &mut Ui, rect: Rect, current: &StoryItem, actions: &mut Vec<Action>) {
    let resp = ui.interact(
        rect,
        egui::Id::unique(("story-viewer-heart", current.story_id)),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter()
            .circle_filled(rect.center(), 18.0, Color32::from_white_alpha(26));
    }
    let glyph = if current.liked {
        Symbol::FavoriteFilled
    } else {
        Symbol::Favorite
    };
    telegram_symbols::paint_symbol(
        ui,
        glyph,
        Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
        if current.liked {
            Color32::from_rgb(0xEF, 0x44, 0x44)
        } else {
            Color32::from_white_alpha(230)
        },
    );
    if resp.clicked() {
        // 再点同一个 emoji = 取消（reaction_type 传 null），不是「再取反一次」。
        let emoji = if current.liked {
            None
        } else {
            Some(STORY_REACTION_EMOJI.to_owned())
        };
        actions.push(Action::React {
            story_id: current.story_id,
            emoji,
        });
    }
}

fn paint_round_icon_button(
    ui: &mut Ui,
    rect: Rect,
    icon: Icon,
    actions: &mut Vec<Action>,
    action: impl Fn() -> Action,
) {
    let id = ui.scope_id().with(("story-viewer-round", icon as u8));
    let resp = ui.interact(rect, id, Sense::click());
    if resp.hovered() {
        ui.painter()
            .circle_filled(rect.center(), 18.0, Color32::from_white_alpha(26));
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
        Color32::from_white_alpha(230),
    );
    if resp.clicked() {
        actions.push(action());
    }
}

// ── 故事操作菜单（「更多」按钮与查看器内容右键共用同一套项）──────

/// 菜单里的一项：key / 文案 / 图标 / 是否可点 / 是否危险动作。
struct StoryMenuItem {
    key: &'static str,
    label: String,
    icon: Icon,
    enabled: bool,
    danger: bool,
}

/// 当前故事可用的操作列表。
///
/// 入口可见性由数据层状态判定（V1）：「复制链接」只在有公开用户名时出现；
/// 「复制文案」只在有文案时出现；「保存到主页」只对可切换的频道 / 群故事出现；
/// 「删除」只在 `can_be_deleted` 为真时出现。
fn story_menu_items(
    session: &ViewerSession,
    current: &StoryItem,
    poster: &StoryPoster,
) -> Vec<StoryMenuItem> {
    let mut items: Vec<StoryMenuItem> = Vec::with_capacity(10);
    if !current.caption.trim().is_empty() {
        items.push(StoryMenuItem {
            key: "copy-caption",
            label: crate::i18n::tr_owned("own.overlays.copy_caption"),
            icon: Icon::Copy,
            enabled: true,
            danger: false,
        });
    }
    if poster
        .username
        .as_deref()
        .is_some_and(|username| !username.is_empty())
    {
        items.push(StoryMenuItem {
            key: "copy-link",
            label: crate::i18n::tr_owned("FragmentUsernameCopy"),
            icon: Icon::Link2,
            enabled: true,
            danger: false,
        });
    }
    if current.can_be_forwarded {
        items.push(StoryMenuItem {
            key: "share",
            label: crate::i18n::tr_owned("Forward"),
            icon: Icon::Share2,
            enabled: true,
            danger: false,
        });
    }
    if matches!(current.kind, StoryKind::Photo | StoryKind::Video) {
        let label = if current.kind == StoryKind::Photo {
            crate::i18n::tr_owned("SavePhoto")
        } else {
            crate::i18n::tr_owned("SaveVideo")
        };
        items.push(StoryMenuItem {
            key: "save",
            label,
            icon: Icon::Download,
            enabled: true,
            danger: false,
        });
    }
    if poster.is_channel_or_group && current.can_toggle_posted {
        let posted = current.is_posted_to_chat_page;
        items.push(StoryMenuItem {
            key: "toggle-posted",
            label: if posted {
                crate::i18n::tr_owned("RemoveFromPosts")
            } else {
                crate::i18n::tr_owned("SaveToPosts")
            },
            icon: if posted { Icon::Archive } else { Icon::Save },
            enabled: true,
            danger: false,
        });
    }
    if current.can_be_deleted {
        items.push(StoryMenuItem {
            key: "delete",
            label: crate::i18n::tr_owned("Delete"),
            icon: Icon::Trash2,
            enabled: true,
            danger: true,
        });
    }
    if current.kind == StoryKind::Video && !current.animation {
        items.push(StoryMenuItem {
            key: "mute",
            label: if session.muted {
                crate::i18n::tr_owned("PlayerAudioUnmute")
            } else {
                crate::i18n::tr_owned("Mute")
            },
            icon: if session.muted {
                Icon::VolumeX
            } else {
                Icon::Volume2
            },
            enabled: true,
            danger: false,
        });
    }
    // 隐身模式仅对私聊发布者的故事有意义（频道 / 群故事没有这个入口）。
    if !poster.is_channel_or_group {
        items.push(StoryMenuItem {
            key: "stealth",
            label: crate::i18n::tr_owned("PremiumStoriesStealth"),
            icon: Icon::EyeOff,
            enabled: false,
            danger: false,
        });
    }
    // 观看者名单：只有自己发的故事能看名单（别人的故事拿不到 interactions）。
    if poster.is_self && current.kind != StoryKind::Live {
        items.push(StoryMenuItem {
            key: "viewers",
            label: crate::i18n::tr_owned("own.overlays.viewers"),
            icon: Icon::Eye,
            enabled: true,
            danger: false,
        });
    }
    items.push(StoryMenuItem {
        key: "close",
        label: crate::i18n::tr_owned("Close"),
        icon: Icon::Close,
        enabled: true,
        danger: false,
    });
    items
}

/// 菜单矩形：`origin` 为 Some 时贴右键指针打开，否则挂在顶栏「更多」按钮下方。
///
/// 手势判定与绘制共用同一份几何，避免「看起来在菜单里、实际被当成媒体点击」。
fn story_menu_rect(phone: Rect, anchor: Rect, origin: Option<Pos2>, rows: usize) -> Rect {
    const WIDTH: f32 = 210.0;
    const ROW_H: f32 = 36.0;
    let height = ROW_H * rows as f32 + 12.0;
    match origin {
        Some(pos) => {
            let mut left = pos.x + 4.0;
            let mut top = pos.y + 4.0;
            if left + WIDTH > phone.right() - 4.0 {
                left = (pos.x - WIDTH - 4.0).max(phone.left() + 4.0);
            }
            if top + height > phone.bottom() - 4.0 {
                top = (phone.bottom() - 4.0 - height).max(phone.top() + 4.0);
            }
            Rect::from_min_size(Pos2::new(left, top), Vec2::new(WIDTH, height))
        }
        None => Rect::from_min_size(
            Pos2::new(
                (phone.right() - 10.0 - WIDTH).max(phone.left() + 10.0),
                anchor.bottom() + 6.0,
            ),
            Vec2::new(WIDTH, height),
        ),
    }
}

fn paint_more_menu(
    ui: &mut Ui,
    phone: Rect,
    anchor: Rect,
    session: &mut ViewerSession,
    current: &StoryItem,
    poster: &StoryPoster,
    actions: &mut Vec<Action>,
) {
    let row_h = 36.0;
    let items = story_menu_items(session, current, poster);
    let menu = story_menu_rect(phone, anchor, session.menu_at, items.len());
    ui.painter()
        .add(theme::glass_shadow().as_shape(menu, egui::CornerRadius::same(10)));
    ui.painter().rect_filled(
        menu,
        10.0,
        Color32::from_rgba_unmultiplied(0x24, 0x24, 0x24, 250),
    );
    for (index, entry) in items.iter().enumerate() {
        let rect = Rect::from_min_size(
            Pos2::new(menu.left() + 6.0, menu.top() + 6.0 + index as f32 * row_h),
            Vec2::new(menu.width() - 12.0, row_h),
        );
        let resp = ui.interact(
            rect,
            egui::Id::unique(("story-viewer-menu", entry.key)),
            Sense::click(),
        );
        if resp.hovered() && entry.enabled {
            ui.painter()
                .rect_filled(rect, 8.0, Color32::from_white_alpha(20));
        }
        let color = if !entry.enabled {
            Color32::from_white_alpha(90)
        } else if entry.danger {
            Color32::from_rgb(0xF0, 0x6A, 0x6A)
        } else {
            Color32::from_white_alpha(235)
        };
        icons::paint(
            ui,
            entry.icon,
            Rect::from_center_size(
                Pos2::new(rect.left() + 16.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            color,
        );
        ui.painter().text(
            Pos2::new(rect.left() + 32.0, rect.center().y),
            Align2::LEFT_CENTER,
            entry.label.as_str(),
            FontId::proportional(13.0),
            color,
        );
        if resp.clicked() && entry.enabled {
            session.menu_open = false;
            session.menu_at = None;
            match entry.key {
                "copy-caption" => actions.push(Action::CopyCaption(current.caption.clone())),
                "copy-link" => actions.push(Action::CopyLink {
                    story_id: current.story_id,
                }),
                "share" => actions.push(Action::Share {
                    story_id: current.story_id,
                }),
                "save" => actions.push(Action::SaveMedia {
                    story_id: current.story_id,
                }),
                "toggle-posted" => actions.push(Action::TogglePosted {
                    story_id: current.story_id,
                }),
                "delete" => actions.push(Action::Delete(current.story_id)),
                "mute" => actions.push(Action::ToggleMute),
                "viewers" => actions.push(Action::Viewers {
                    story_id: current.story_id,
                }),
                "close" => actions.push(Action::Close),
                _ => {}
            }
        }
    }
}
