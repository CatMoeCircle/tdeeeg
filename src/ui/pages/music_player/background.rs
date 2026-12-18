//! 音乐播放器的后台接管（Android）与系统媒体快照发布。
//!
//! Android 上 Activity 暂停后 eframe 不再跑 `App::ui`，`tick_music_player` 也就停了：
//! 歌放到一半不会自动切下一首，通知栏 / 锁屏的 播放 / 暂停 / 上一首 / 下一首 也没人处理。
//! 这里用一个后台 worker 在「应用在后台」期间接管 `MusicPlayerState`：
//!
//! - 回前台时播放器照常在 App 里（`App::ui` 每帧渲染、tick）。
//! - 每帧结束时（`App::ui` 外层包装的 drop guard）把 `MusicPlayerState` 放回进程级
//!   「停车位」`PARKED`。这样 UI 线程停帧后，后台 worker 能直接拿走它继续 tick。
//! - 进入后台：`on_app_background` 唤醒 worker；它从停车位取走播放器，循环
//!   「应用系统媒体命令 → `tick()`（片尾自动下一首 / 流式缓冲）→ 发布系统媒体快照」。
//! - 回到前台：`on_app_foreground` 让 worker 把播放器交还到停车位；`App::ui` 开头
//!   `unpark` 等它交还并取回，下一帧照常渲染 / tick。
//!
//! 只有 Android 会真的停车与起 worker；其它平台 `park` / `unpark` 保持原样（播放器
//! 一直留在 App 里），后台线程也不会启动——桌面窗口失焦时 UI 仍在照常跑。
//!
//! 边界（H7）：下载等待（`MusicPlayerState::download`）仍依赖 UI 线程的 TDLib 请求队列，
//! 后台期间需要等整文件下载的曲目不会推进，回前台后由 `tick_music_player` 接着排队下载；
//! 已有本地文件 / 已在流式缓冲的曲目可以在后台连续播放、切歌。

use super::state::MusicPlayerState;
use super::types::MusicTrack;

/// 把播放器当前快照发布到系统媒体控件（Windows SMTC / Android MediaSession）。
///
/// 有播放器但没有曲目时发 None 清空系统会话（播放器整个不存在时不调用：App 还没播过
/// 音乐，系统会话本来就空）。快照去重在 `smtc` 内部做，每帧调也没关系。
pub(crate) fn publish_now_playing(player: &MusicPlayerState) {
    let Some(track) = player.current() else {
        crate::smtc::publish(None);
        return;
    };
    // 封面优先用 TDLib 已落盘的缩略图；没有内嵌封面时用 iTunes 兜底已下载到磁盘的路径。
    // 系统媒体栏不能从 egui 纹理取图，所以外部封面必须在后台落盘。
    let fallback_cover =
        crate::ui::components::music_cover::cached_artwork_path(&track.performer, &track.title);
    let cover_path = track
        .cover
        .as_ref()
        .and_then(|cover| cover.local_path.as_deref())
        .or(fallback_cover.as_deref());
    if wants_external_cover(track) {
        // 首次发布时可能还没下载完；worker 完成后下一拍 publish 会补上封面。
        crate::ui::components::music_cover::request_external_cover(&track.performer, &track.title);
    }
    let now = crate::smtc::NowPlaying {
        title: &track.title,
        artist: &track.performer,
        album: "",
        cover_path,
        playing: player.playing,
        position: player.position,
        duration: player.duration,
    };
    crate::smtc::publish(Some(&now));
}

/// 哪些曲目该走 iTunes 外部封面：与 UI 的 `paint_music_cover` 保持同一判定。
fn wants_external_cover(track: &MusicTrack) -> bool {
    match track.cover.as_ref() {
        None => true,
        Some(cover) => cover.file_id <= 0 && cover.local_path.is_none(),
    }
}

/// `App::ui` 帧尾的停车守卫：把 `App.music_player` 放回停车位（Android 后台 worker 用）。
///
/// 非 Android：空守卫，播放器留在 App 里不动。
pub(crate) struct MusicParkGuard {
    #[cfg(target_os = "android")]
    slot: *mut Option<MusicPlayerState>,
}

impl MusicParkGuard {
    pub(crate) fn new(slot: &mut Option<MusicPlayerState>) -> Self {
        #[cfg(target_os = "android")]
        {
            // 只存裸指针不存引用：`App::ui` 主体还要把 `&mut App` 借给 ui_frame。
            // 安全性：slot 指向 `App.music_player`，App 由 eframe 装箱持有、帧内不会移动；
            // 守卫在 `App::ui` 返回前 drop，早于 App 释放，期间只有本线程经 &mut App 访问它。
            Self {
                slot: slot as *mut Option<MusicPlayerState>,
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = slot;
            Self {}
        }
    }
}

impl Drop for MusicParkGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        {
            // SAFETY：见 `MusicParkGuard::new` 的说明（指针在守卫生命周期内始终有效）。
            let Some(slot) = (unsafe { self.slot.as_mut() }) else {
                return;
            };
            android::park(slot.take());
        }
    }
}

/// 取回上一帧停放的播放器（Android）；非 Android 原样返回。
pub(crate) fn unpark(existing: Option<MusicPlayerState>) -> Option<MusicPlayerState> {
    #[cfg(target_os = "android")]
    {
        android::unpark(existing)
    }
    #[cfg(not(target_os = "android"))]
    {
        existing
    }
}

/// 应用退出：释放停放的播放器并停掉后台 worker（Android）；非 Android 空操作。
pub(crate) fn shutdown() {
    #[cfg(target_os = "android")]
    android::shutdown();
}

/// 应用进入后台（仅 Android 会真的启动 / 唤醒后台音乐 worker）。
pub(crate) fn on_app_background() {
    #[cfg(target_os = "android")]
    android::on_app_background();
}

/// 应用回到前台：让后台 worker 尽快交还播放器。
pub(crate) fn on_app_foreground() {
    #[cfg(target_os = "android")]
    android::on_app_foreground();
}

#[cfg(target_os = "android")]
mod android {
    use super::super::state::MusicPlayerState;
    use crate::smtc::MediaCommand;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Condvar, Mutex, MutexGuard};
    use std::time::Duration;

    /// 后台轮询节拍：片尾切歌 / 流式就绪的响应延迟上限；生命周期变化会用 `SIGNAL_CV` 提前叫醒。
    const TICK_INTERVAL: Duration = Duration::from_millis(100);

    /// 进程级「停车位」：每帧 UI 结束时播放器停在这里；后台 worker 从这取走、用完放回。
    static PARKED: Mutex<Option<MusicPlayerState>> = Mutex::new(None);
    static PARKED_CV: Condvar = Condvar::new();
    /// 后台 worker 当前拿着播放器（不在 PARKED 里）：回前台时 `unpark` 要等它交还。
    static HELD_BY_WORKER: AtomicBool = AtomicBool::new(false);
    static WORKER_STARTED: AtomicBool = AtomicBool::new(false);
    static SHUTDOWN: AtomicBool = AtomicBool::new(false);
    /// worker 的节拍等待：进出后台 / 退出时叫醒它，不用等满 `TICK_INTERVAL`。
    static SIGNAL: Mutex<()> = Mutex::new(());
    static SIGNAL_CV: Condvar = Condvar::new();

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    /// UI 线程帧尾调用：把播放器放回停车位并叫醒可能正在等它的 worker。
    pub(super) fn park(player: Option<MusicPlayerState>) {
        let Some(player) = player else {
            return;
        };
        if SHUTDOWN.load(Ordering::Acquire) {
            // 正在退出：直接丢掉播放器（后端 Drop 会停掉音频输出）。
            return;
        }
        let mut slot = lock(&PARKED);
        *slot = Some(player);
        PARKED_CV.notify_all();
    }

    /// UI 线程帧首调用：取回停放 / 被 worker 借走的播放器。
    pub(super) fn unpark(existing: Option<MusicPlayerState>) -> Option<MusicPlayerState> {
        if existing.is_some() {
            return existing;
        }
        let mut slot = lock(&PARKED);
        while HELD_BY_WORKER.load(Ordering::Acquire) {
            slot = PARKED_CV.wait(slot).unwrap_or_else(|poison| poison.into_inner());
        }
        slot.take()
    }

    pub(super) fn on_app_background() {
        ensure_worker();
        SIGNAL_CV.notify_all();
        PARKED_CV.notify_all();
    }

    pub(super) fn on_app_foreground() {
        SIGNAL_CV.notify_all();
        PARKED_CV.notify_all();
    }

    pub(super) fn shutdown() {
        SHUTDOWN.store(true, Ordering::Release);
        // 丢掉停在车位里的播放器（停止 rodio 输出）；正在 worker 手里的由 worker 自己退出时丢掉。
        *lock(&PARKED) = None;
        SIGNAL_CV.notify_all();
        PARKED_CV.notify_all();
    }

    fn ensure_worker() {
        if WORKER_STARTED.swap(true, Ordering::AcqRel) {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("music-bg".to_string())
            .spawn(worker_main);
        if let Err(error) = spawned {
            WORKER_STARTED.store(false, Ordering::Release);
            eprintln!("[music] 启动后台音乐线程失败：{error}");
        }
    }

    fn worker_main() {
        loop {
            // 1) 等到「应用在后台」且停车位里有播放器可接管。
            let mut player = {
                let mut slot = lock(&PARKED);
                loop {
                    if SHUTDOWN.load(Ordering::Acquire) {
                        return;
                    }
                    if crate::app_lifecycle::is_background() {
                        if let Some(player) = slot.take() {
                            HELD_BY_WORKER.store(true, Ordering::Release);
                            break player;
                        }
                    }
                    slot = PARKED_CV.wait(slot).unwrap_or_else(|poison| poison.into_inner());
                }
            };
            // 2) 后台接管：应用系统媒体命令 → tick → 发布快照，直到回到前台或被要求退出。
            while crate::app_lifecycle::is_background() && !SHUTDOWN.load(Ordering::Acquire) {
                drive(&mut player);
                let guard = lock(&SIGNAL);
                let _ = SIGNAL_CV.wait_timeout(guard, TICK_INTERVAL);
            }
            if SHUTDOWN.load(Ordering::Acquire) {
                drop(player);
                return;
            }
            // 3) 回到前台：把播放器交还停车位并叫醒等它的 UI 线程。
            {
                let mut slot = lock(&PARKED);
                *slot = Some(player);
                HELD_BY_WORKER.store(false, Ordering::Release);
                PARKED_CV.notify_all();
            }
        }
    }

    /// 后台一拍：系统媒体命令（通知栏 / 锁屏 / 耳机键）先应用，再 tick（片尾自动切歌、
    /// 流式缓冲轮询、下载完成回调已由状态机内部处理），最后把最新快照推回系统媒体卡片。
    fn drive(player: &mut MusicPlayerState) {
        for command in crate::smtc::poll_commands() {
            apply_command(player, command);
        }
        let events = player.tick();
        for event in events {
            if let super::super::MusicPlayerEvent::PlaybackError(error) = event {
                eprintln!("[music] 后台播放出错：{error}");
            }
        }
        super::publish_now_playing(player);
    }

    /// 与 `App::apply_media_commands` 同语义（后台没有 App / toast，只动播放器状态机）。
    fn apply_command(player: &mut MusicPlayerState, command: MediaCommand) {
        match command {
            MediaCommand::Play => {
                player.resume();
                // Stop 会清掉 ended_armed，之后 resume 不生效；系统播放键要真的开播。
                if !player.playing {
                    player.toggle_play();
                }
            }
            MediaCommand::Pause => player.pause(),
            MediaCommand::Stop => player.stop(),
            MediaCommand::Next => player.next(),
            MediaCommand::Previous => player.prev(),
            MediaCommand::Seek(seconds) => {
                let duration = player.duration.as_secs_f64();
                if duration > 0.0 {
                    player.seek((seconds / duration) as f32);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::models::AvatarPhoto;
    use crate::ui::pages::music_player::MusicTrack;
    use std::path::PathBuf;
    use std::time::Duration;

    fn track(cover: Option<AvatarPhoto>) -> MusicTrack {
        let mut track = MusicTrack::new(1, 2, "Night Drive", "Aurora", Duration::from_secs(3), 0);
        track.cover = cover;
        track
    }

    fn cover(file_id: i32, local_path: Option<PathBuf>) -> AvatarPhoto {
        AvatarPhoto {
            id: 0,
            file_id,
            local_path,
            mini: None,
        }
    }

    #[test]
    fn external_cover_is_requested_only_when_tdlib_has_no_usable_thumb() {
        assert!(wants_external_cover(&track(None)));
        // mini 兜底：没有 TDLib 文件，UI 也会继续查 iTunes。
        assert!(wants_external_cover(&track(Some(cover(0, None)))));
        // 有可下载 / 已落盘的 TDLib 封面时以 TDLib 为准，不再请求外部封面。
        assert!(!wants_external_cover(&track(Some(cover(42, None)))));
        assert!(!wants_external_cover(&track(Some(cover(
            42,
            Some(PathBuf::from("C:/covers/night.jpg")),
        )))));
    }
}
