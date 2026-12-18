//! TDLib client lifecycle, request pumping, proxies and shutdown.

use super::*;

use crate::tdlib::api::td_api as td;
#[cfg(feature = "dual-process")]
use std::time::Instant;

/// 把 typed 请求转成 TdLib::send 需要的 JSON（tdjson 入口只认 JSON 字符串）。
fn request_value(request: impl Into<crate::tdlib::api::TdRequest>) -> Value {
    request.into().into_value()
}

/// 打开一个账户的 TDLib 句柄。
///
/// 默认构建：进程内 `TdLib::start`，行为与今天完全一致。
/// `dual-process`：`TdClient::start`——由它自己决定走 Remote（core 进程 + open_account）
/// 还是 Local（`--in-process` 强制回退，或 core 起不来）；账户 id 只用于 IPC 路由。
#[cfg(feature = "dual-process")]
fn start_client(
    dir: &std::path::Path,
    account_id: &str,
) -> Result<(Client, Receiver<Value>), String> {
    crate::ipc::TdClient::start(dir, account_id)
}

#[cfg(not(feature = "dual-process"))]
fn start_client(
    dir: &std::path::Path,
    _account_id: &str,
) -> Result<(Client, Receiver<Value>), String> {
    crate::tdlib::TdLib::start(dir)
}

/// 删除本地 TDLib 数据库（未完成登录时切换登录方式用）。
///
/// TDLib 把二维码 login_token 持久化在 `TDLib/` 里，仅重建客户端会从库里恢复出
/// 同一个 WaitOtherDeviceConfirmation；app 退出后 tdjson 才会真正释放文件句柄，
/// 而客户端 Drop 里已经 join 了接收线程，所以这里带着重试删（最多 25 次），
/// 删不掉也不阻塞后面的重建。
pub(super) fn clear_tdlib_local_data(data_dir: &std::path::Path) {
    let db_dir = data_dir.join("TDLib");
    if !db_dir.exists() {
        return;
    }
    for attempt in 0..25 {
        match std::fs::remove_dir_all(&db_dir) {
            Ok(()) => {
                eprintln!(
                    "[tdlib] 已清空本地数据库（第 {} 次尝试）: {}",
                    attempt + 1,
                    db_dir.display()
                );
                return;
            }
            Err(e) => {
                if attempt == 0 || attempt % 5 == 0 {
                    eprintln!("[tdlib] 清空本地数据库失败（第 {} 次）: {e}", attempt + 1);
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
    eprintln!("[tdlib] 本地数据库未能清空，新建客户端可能恢复出原授权态");
}

/// Android 没有二维码登录入口：未登录槽位在启动 TDLib 前要清掉旧版可能留下的二维码
/// `login_token` / `WaitOtherDeviceConfirmation` 授权态，才能直接从 WaitPhoneNumber 手机号登录。
/// 已登录账户（`logged_in=true`）绝不清理，避免丢会话数据。
#[cfg(any(target_os = "android", test))]
pub(super) fn should_clear_unauthenticated_db(on_android: bool, logged_in: bool) -> bool {
    on_android && !logged_in
}

/// 一批 update 里，同一会话的同类更新只保留最后一条。
///
/// 一批里同一个 key 的多次变化，只有最后一次值得应用 —— 更早的那些会被紧接着的覆盖，
/// 却让列表重建、让界面对一个永远看不到的中间态排版。
///
/// 只合并「后写完全覆盖先写」的字段更新；`updateNewChat` 这类结构性更新、
/// 带 `@extra` 的响应（合并会让请求去重槽不释放）一律不动。
fn coalesce_chat_updates(batch: Vec<Value>) -> Vec<Value> {
    if batch.len() < 2 {
        return batch;
    }
    // key 带上「列表」：一次「归档 → 主列表」的迁移会带两条 position
    // （主列表 order=N、归档 order=0），按会话合并会把其中一条吃掉。
    let mut latest: HashMap<(u8, i64, i64), usize> = HashMap::new();
    let mut keep = vec![true; batch.len()];
    for (index, update) in batch.iter().enumerate() {
        // 响应必须逐条走：handle_update 靠 @extra 释放调度器的去重槽。
        if update
            .get("@extra")
            .and_then(Value::as_str)
            .is_some_and(|extra| !extra.is_empty())
        {
            continue;
        }
        let Some(kind) = update.get("@type").and_then(Value::as_str) else {
            continue;
        };
        let Some(code) = coalesce_code(kind) else {
            continue;
        };
        let Some(key) = coalesce_key(update, code) else {
            continue;
        };
        if let Some(previous) = latest.insert((key.code, key.chat_id, key.list), index) {
            keep[previous] = false;
        }
    }
    if keep.iter().all(|kept| *kept) {
        return batch;
    }
    batch
        .into_iter()
        .zip(keep)
        .filter_map(|(update, kept)| kept.then_some(update))
        .collect()
}

/// 位置更新属于哪个列表：合并时按列表区分（同一列表的多次位置只留最后一条）。
/// 合并键：类别码 + 会话 id + 列表维度。
struct CoalesceKey {
    code: u8,
    chat_id: i64,
    list: i64,
}

/// 合并键只从 JSON 取。
///
/// 不要在这里 parse::<td::Update>：整条 update → 声明层枚举的反序列化在 debug 构建里
/// 是「几十万字节级」栈消耗（Update / Message / MessageContent 每个枚举各有一层大帧，
/// 单条 updateChatLastMessage 约 700KB）。冷启动 DB 恢复期 TDLib 连推大量 update，
/// chat_id + 列表维度，JSON 直读既省栈也省 CPU。
fn coalesce_key(update: &Value, code: u8) -> Option<CoalesceKey> {
    coalesce_key_from_json(update, code)
}

/// JSON 实现：按 @type 字符串 + pointer 分类。
fn coalesce_key_from_json(update: &Value, code: u8) -> Option<CoalesceKey> {
    let chat_id = update.get("chat_id").and_then(Value::as_i64)?;
    let list = if code == 1 {
        list_key_from_json(update)
    } else {
        0
    };
    Some(CoalesceKey {
        code,
        chat_id,
        list,
    })
}

fn list_key_from_json(update: &Value) -> i64 {
    let Some(list) = update.pointer("/position/list") else {
        return 0;
    };
    match list
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "chatListMain" => 0,
        "chatListArchive" => 1,
        "chatListFolder" => {
            2 + list
                .get("chat_folder_id")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        }
        _ => 3,
    }
}

/// 可合并的 update 类别 → 类别码（同一会话的同类更新只留最后一条）。
fn coalesce_code(kind: &str) -> Option<u8> {
    Some(match kind {
        "updateChatPosition" => 1,
        "updateChatLastMessage" => 2,
        "updateChatUnreadCount" => 3,
        "updateChatReadInbox" => 4,
        "updateChatReadOutbox" => 5,
        "updateChatNotificationSettings" => 6,
        "updateChatOrder" => 7,
        "updateChatTitle" => 8,
        "updateChatPhoto" => 9,
        "updateChatDraftMessage" => 10,
        "updateChatIsMarkedAsUnread" => 11,
        "updateChatHasScheduledMessages" => 12,
        "updateChatOnlineMemberCount" => 13,
        "updateChatAvailableReactions" => 14,
        _ => return None,
    })
}

/// 单帧 update 预算（TD_UPDATE_BUDGET_MS 可覆盖，默认 2ms，封顶 8ms）。
///
/// 只读一次环境变量：pump_updates 每帧都会调用，不能每帧解析字符串。
fn update_budget() -> Duration {
    static BUDGET: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *BUDGET.get_or_init(|| {
        let ms = std::env::var("TD_UPDATE_BUDGET_MS")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(2);
        Duration::from_millis(ms.min(8))
    })
}

/// 非活动账户桌面通知需要的消息字段。
#[derive(Debug, Clone, PartialEq, Eq)]
struct BackgroundMessage {
    id: i64,
    is_outgoing: bool,
    disable_notification: bool,
    /// 预览正文：messageText 的纯文本，其它内容用列表摘要占位（[图片]/[视频]…）。
    text: Option<String>,
}

/// 从 JSON message 读桌面通知字段。
///
/// 预览正文与列表摘要同一口径：content 交给 models::content_text（messageText 取正文，
/// 在真实 TDLib JSON 上永远取不到文本（content 实际是
/// {"@type":"messageText","text":{"@type":"formattedText",...}}），这里按真实结构取。
fn background_message_from_json(message: &Value) -> BackgroundMessage {
    BackgroundMessage {
        id: message.get("id").and_then(Value::as_i64).unwrap_or(0),
        is_outgoing: message
            .get("is_outgoing")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        disable_notification: message
            .get("disable_notification")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        text: message
            .get("content")
            .map(crate::store::models::content_text)
            .filter(|text| !text.trim().is_empty()),
    }
}

// ---------------------------------------------------------------------------
// core 自动恢复（core 被杀后由 update 通道断开触发）
// ---------------------------------------------------------------------------

/// 恢复退避档位（毫秒）：首次 0.5s，之后 1 / 2 / 5 / 10s 封顶（04 §5）。
///
/// （用 Instant 记录 next_retry_at，绝不在 UI 线程 sleep）。
#[cfg(feature = "dual-process")]
const CORE_RECOVER_BACKOFF_MS: [u64; 5] = [500, 1_000, 2_000, 5_000, 10_000];
/// 恢复限流窗口：5 分钟内最多发起 CORE_RECOVER_WINDOW_MAX 次恢复（滑动窗口）。
#[cfg(feature = "dual-process")]
const CORE_RECOVER_WINDOW: Duration = Duration::from_secs(300);
#[cfg(feature = "dual-process")]
const CORE_RECOVER_WINDOW_MAX: usize = 10;

/// 第 `fails` 次连续失败之后的退避时长（0.5 / 1 / 2 / 5 / 10s，超过 5 次保持 10s）。
#[cfg(feature = "dual-process")]
fn recover_backoff(fails: usize) -> Duration {
    let index = fails
        .saturating_sub(1)
        .min(CORE_RECOVER_BACKOFF_MS.len() - 1);
    Duration::from_millis(CORE_RECOVER_BACKOFF_MS[index])
}

/// 排空 active update 通道，并报告通道是否已断开（core 进程已死）。
///
/// 断开只能在 `try_recv` 的 `Err` 上判定：`std::iter::from_fn(|| rx.try_recv().ok())`
/// 把 `Disconnected` 也折成 `None`，「core 被杀」于是被伪装成「这一帧没有 update」，
fn drain_update_channel(rx: &Receiver<Value>, limit: usize) -> (Vec<Value>, bool) {
    let mut batch = Vec::with_capacity(limit.min(64));
    while batch.len() < limit {
        match rx.try_recv() {
            Ok(update) => batch.push(update),
            Err(std::sync::mpsc::TryRecvError::Empty) => return (batch, false),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return (batch, true),
        }
    }
    // 到条数上限时还没看到断开：与本帧 backlog 语义一致，断开留给下一帧再判。
    (batch, false)
}

impl App {
    /// 排空接收线程的 update（相当于 Tauri 版的 tdlibBus 单监听器）。
    ///
    /// 返回 true = 本帧时间预算用完、通道里很可能还有积压，调用方（Root）
    /// 据此立刻再要一帧，而不是等 200ms 的低频后台泵。
    ///
    /// 为什么不再「每帧固定 256 条」：登录 / 冷启动时 TDLib 会连推上万条
    /// update（updateNewChat / updateChatPosition / updateUser…）。256 条 ×
    /// 5fps（空闲时只有 200ms 后台泵）≈ 1280 条/秒，会话列表要几十秒才齐；
    /// 改成按时间预算尽量排空后，积压期间列表按帧率渐进出现。
    pub(super) fn pump_updates(&mut self) -> bool {
        // 单帧最多占用 UI 线程的时长：剩下的留给渲染，下一帧继续。
        //
        // 165Hz 一帧只有 6.06ms，固定 8ms 会在同步期让每一帧都超预算：
        // 预算一用完就继续要下一帧，等于每帧都掉。默认压到 2ms（约 1/3 帧），
        // 跨帧推进与 backlog 逻辑保持不变（一次排不完就下一帧接着排，只是切片更小）。
        // TD_UPDATE_BUDGET_MS 可覆盖（毫秒，封顶 8；0 = 只按 MAX_PER_FRAME 限条数）。
        let budget = update_budget();
        // 单帧硬上限：极端积压（例如首次同步大账号）时也不让一帧无限长。
        const MAX_PER_FRAME: usize = 8192;
        // 每批取多少条再合并：一批越大，合并越有效，但单次阻塞也更长。
        // 2ms 预算下 512 条的一批本身就可能吃掉数毫秒，切到 256 让单帧尾巴更短
        // （跨帧推进逻辑不变，积压时按帧率继续排）。
        const MAX_PER_BATCH: usize = 256;
        let started = std::time::Instant::now();
        let mut handled = 0usize;
        let mut backlog = false;
        loop {
            // 每轮重新借一次 receiver：handle_update 可能重建客户端（换掉 self.updates），
            // 所以不能把 receiver 取出来长期持有。
            let (batch, disconnected) = match self.updates.as_ref() {
                Some(rx) => drain_update_channel(rx, MAX_PER_BATCH),
                None => (Vec::new(), false),
            };
            if batch.is_empty() && !disconnected {
                break;
            }
            let count = batch.len();
            // 一批内先按会话合并（同一会话同类更新只应用最后一次），再逐条落状态。
            for update in coalesce_chat_updates(batch) {
                if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
                    let kind = update
                        .get("@type")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let extra = update
                        .get("@extra")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    eprintln!("[profile-debug] update {kind} extra={extra}");
                }
                self.handle_update(update);
            }
            handled += count;
            // core 进程死了：本批 update 已经落完状态，这里登记一次恢复请求（只对 Remote 生效）；
            // 真正的重建在后台线程里做，UI 只轮询结果（不允许在 pump 帧内同步 spawn + 握手）。
            if disconnected {
                self.note_core_disconnect();
                break;
            }
            let over_budget = !budget.is_zero() && started.elapsed() >= budget;
            if handled >= MAX_PER_FRAME || over_budget {
                // 预算用完：通道里可能还有，交给下一帧。
                backlog = true;
                break;
            }
        }
        self.pump_inactive_updates();
        if self.route == Route::Settings {
            self.ensure_settings_page_data();
        }
        if let Some(value) = self.debug_profile.clone() {
            self.open_debug_profile(&value);
        }
        self.pump_custom_emoji_validations();
        if handled > 0 && std::env::var_os("TD_TRACE").is_some() {
            eprintln!("[pump] {handled} updates backlog={backlog}");
        }
        backlog
    }

    /// core 进程死亡：登记一次恢复意图（真正的重建在下一帧由 `tick_core_recovery` 发起）。
    ///
    /// 触发点只有一个：active update 通道断开（core 退出 → IPC 读线程 EOF → 路由表清空
    /// → Sender 全部 drop）。这里**不**做任何阻塞动作：spawn + 握手（最坏约 12s）必须
    /// 放到后台线程，UI 只轮询结果。退避与 5 分钟窗口由调用方在 tick 里判定。
    pub(super) fn note_core_disconnect(&mut self) {
        #[cfg(feature = "dual-process")]
        {
            // Local（默认构建 / --in-process）的通道 EOF 是 TdLib 自己关客户端，没有 core 可重连；
            // demo 构建没有 TDLib，也不进来。
            if self.mock || !matches!(self.tdlib.as_ref(), Some(crate::ipc::TdClient::Remote(_))) {
                return;
            }
            // 已有在飞的重建 / 退避已排好：不重复登记。
            if self.pending_client.is_some() || self.recovery.next_retry_at.is_some() {
                return;
            }
            if self.recovery.degraded {
                return;
            }
            // 旧 client 全部失效：core 侧账户随进程一起没了，UI 侧只需清簿记
            // （Remote 的 Drop 只释放句柄，不会对已死的 core 发 close）。
            self.inactive_tdlib.clear();
            // 首次重建立刻排队；连续失败后由 recover_backoff 拉开（0.5 / 1 / 2 / 5 / 10s）。
            self.recovery.next_retry_at =
                Some(Instant::now() + recover_backoff(self.recovery.fails));
            match crate::ipc::shared_status_line() {
                Some(line) => {
                    eprintln!("[ipc] 检测到 core 连接断开（旧连接: {line}），已排入自动恢复")
                }
                None => eprintln!("[ipc] 检测到 core 连接断开（无连接诊断行），已排入自动恢复"),
            }
        }
    }

    /// 收下后台客户端启动的结果（每帧一次，结果只接收一次）。
    ///
    /// 成功：与 `create_active_tdlib` 成功分支做同样的事（赋值 tdlib / updates + 日志 +
    /// 后续 auth/pump 照常驱动）；失败：boot_error + toast。账户 id 不匹配就整体丢弃，
    /// 避免旧账户的启动结果覆盖新账户。
    pub(super) fn poll_pending_client(&mut self) {
        #[cfg(feature = "dual-process")]
        {
            let Some(pending) = self.pending_client.as_ref() else {
                return;
            };
            let outcome = match pending.receiver.try_recv() {
                Ok(outcome) => outcome,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Err("后台启动线程意外退出（没有汇报结果）".to_string())
                }
            };
            let Some(pending) = self.pending_client.take() else {
                return;
            };
            let active = self.accounts.active_id().to_string();
            if pending.account != active {
                eprintln!(
                    "[accounts] 丢弃过期的客户端启动结果（账户 {} ≠ 当前 {active}）",
                    pending.account
                );
                return;
            }
            match pending.kind {
                ClientStartKind::Boot => self.finish_client_start(pending.account, outcome),
                ClientStartKind::Recover => self.finish_core_recovery(pending.account, outcome),
            }
        }
    }

    /// 丢弃在飞的启动任务（线程自己会在 send 失败后结束）。
    ///
    /// 只在开始时就把任务做完；账户切换 / park 时调用，避免旧账户的结果覆盖新账户
    /// （poll 里还有账户 id 校验作为第二道闸）。
    #[cfg(feature = "dual-process")]
    pub(super) fn drop_pending_client(&mut self) {
        if let Some(pending) = self.pending_client.take() {
            eprintln!(
                "[accounts] 丢弃后台启动任务（账户 {}，未完成）",
                pending.account
            );
        }
    }

    /// 后台启动成功 / 失败的统一落状态（首账户启动与恢复共用）。
    #[cfg(feature = "dual-process")]
    fn finish_client_start(
        &mut self,
        account: String,
        outcome: Result<(Client, Receiver<Value>), String>,
    ) {
        match outcome {
            Ok((client, rx)) => {
                eprintln!(
                    "[accounts] active client ready id={} account={account}",
                    client.id()
                );
                self.tdlib = Some(client);
                self.updates = Some(rx);
                self.boot_error = None;
            }
            Err(error) => {
                eprintln!("[boot] TDLib 启动失败: {error}");
                self.boot_error = Some(error);
            }
        }
    }

    /// 恢复结果落地：成功清退避、失败按退避档位排下一次（窗口超限进 degraded）。
    #[cfg(feature = "dual-process")]
    fn finish_core_recovery(
        &mut self,
        account: String,
        outcome: Result<(Client, Receiver<Value>), String>,
    ) {
        let started = self.recovery.started.take();
        match outcome {
            Ok((client, updates)) => {
                let remote = matches!(client, crate::ipc::TdClient::Remote(_));
                eprintln!(
                    "[accounts] active client ready id={} account={account}（core 恢复）",
                    client.id()
                );
                self.tdlib = Some(client);
                self.updates = Some(updates);
                self.boot_error = None;
                self.recovery.fails = 0;
                self.recovery.next_retry_at = None;
                if self.settings.account_mode == AccountMode::AllAccounts {
                    self.start_inactive_tdlibs();
                }
                let elapsed = started.map(|at| at.elapsed().as_millis()).unwrap_or(0);
                match crate::ipc::shared_status_line() {
                    Some(line) => eprintln!(
                        "[ipc] core 已恢复（{elapsed} ms，重连 {} 次）: {line}",
                        crate::ipc::shared_reconnect_count()
                    ),
                    None => eprintln!("[ipc] core 已恢复（{elapsed} ms）"),
                }
                if remote {
                    crate::ui::components::toast::info("已重新连接 core 进程");
                } else {
                    // TdClient::start 在 core 二进制缺失时会静默回退同进程（05 §6）：
                    // 客户端可用，但提示口径要区分。
                    crate::ui::components::toast::warning("core 不可用，已回退为同进程模式");
                }
            }
            Err(error) => {
                let elapsed = started.map(|at| at.elapsed().as_millis()).unwrap_or(0);
                self.recovery.fails = self.recovery.fails.saturating_add(1);
                eprintln!(
                    "[ipc] core 恢复失败（连续第 {} 次，{elapsed} ms）: {error}",
                    self.recovery.fails
                );
                self.boot_error = Some(crate::i18n::tr_named(
                    "core 恢复失败: {error}",
                    &[("error", &error.to_string())],
                ));
                self.schedule_core_retry(Instant::now());
            }
        }
    }

    /// 排下一次恢复尝试（退避 + 5 分钟滑动窗口；超限进 degraded 并只 toast 一次）。
    #[cfg(feature = "dual-process")]
    fn schedule_core_retry(&mut self, now: Instant) {
        let cutoff = now.checked_sub(CORE_RECOVER_WINDOW).unwrap_or(now);
        self.recovery.attempts.retain(|at| *at > cutoff);
        if self.recovery.attempts.len() >= CORE_RECOVER_WINDOW_MAX {
            self.recovery.next_retry_at = None;
            if !self.recovery.degraded {
                self.recovery.degraded = true;
                eprintln!(
                    "[ipc] core 在 {CORE_RECOVER_WINDOW:?} 内已恢复 {} 次，进入 degraded（停止自动重连）",
                    self.recovery.attempts.len()
                );
                crate::ui::components::toast::error(
                    "core 进程反复退出，已停止自动重连，请重启客户端",
                );
            }
            return;
        }
        let backoff = recover_backoff(self.recovery.fails);
        self.recovery.next_retry_at = Some(now + backoff);
        eprintln!("[ipc] 下一次 core 恢复在 {} ms 后", backoff.as_millis());
    }

    /// 每帧调用：到点就发起一次后台恢复（spawn + 握手在线程里，UI 只轮询）。
    pub(super) fn tick_core_recovery(&mut self) {
        #[cfg(feature = "dual-process")]
        {
            let Some(retry_at) = self.recovery.next_retry_at else {
                return;
            };
            // 在飞的重建还没回来：等结果，本帧什么都不做（绝不 sleep）。
            if self.pending_client.is_some() {
                return;
            }
            let now = Instant::now();
            if now < retry_at {
                return;
            }
            if self.mock {
                self.recovery.next_retry_at = None;
                return;
            }
            // 窗口配额在这里再判一次：到点前可能已经被别的触发占满。
            let cutoff = now.checked_sub(CORE_RECOVER_WINDOW).unwrap_or(now);
            self.recovery.attempts.retain(|at| *at > cutoff);
            if self.recovery.attempts.len() >= CORE_RECOVER_WINDOW_MAX {
                self.recovery.next_retry_at = None;
                if !self.recovery.degraded {
                    self.recovery.degraded = true;
                    crate::ui::components::toast::error(
                        "core 进程反复退出，已停止自动重连，请重启客户端",
                    );
                }
                return;
            }
            self.recovery.attempts.push(now);
            self.recovery.next_retry_at = None;
            self.recovery.started = Some(now);
            let active = self.accounts.active_id().to_string();
            self.spawn_client_start(&active, ClientStartKind::Recover);
            if self.pending_client.is_none() {
                // 线程没起来（资源耗尽等）：按一次失败处理，排下一次退避而不是死等。
                self.recovery.started = None;
                self.recovery.fails = self.recovery.fails.saturating_add(1);
                self.schedule_core_retry(Instant::now());
            }
        }
    }

    pub(super) fn pump_queue(&mut self, now: f64) {
        self.clock = now;
        for key in self.queue.expire(now) {
            if key.starts_with("settings:") {
                self.handle_settings_error(&key, "请求超时，请重试", 408);
            } else if key.starts_with("count:") || key.starts_with("profile_media:") {
                // 资料页计数 / 共享媒体超时：收敛加载态，否则标签栏为空时
                // 「加载中…」永远不消失，页面看起来像一直没加载完。
                self.note_profile_request_timeout(&key);
            } else if key.starts_with("pinned_") {
                self.fail_pinned_request(&key);
            } else if key.starts_with("gsearch_") {
                self.fail_global_search(&key);
            } else if key.starts_with("music_queue:") {
                self.music_queue_request = None;
            } else if key.starts_with("group_edit:") {
                // 群组编辑页（统计 / 助推 / 列表）：超时后收敛加载态，否则页面永久停在加载中。
                self.group_edit_request_timeout(&key);
            }
        }
        // 历史补页到点就再要一页：TDLib 的 getChatHistory 先只回本地缓存，其余异步补齐。
        self.pump_message_history(now);
        self.retry_custom_emoji_downloads(now);
        self.retry_custom_emoji_validations(now);
        self.retry_emoji_metadata_requests(now);
        // 头像与 custom emoji 共用同一个文件下载调度器：按 file_id 单飞、
        // 优先级可升级、活跃/等待数量有硬上限，避免两条管线重复下载。
        // 自动下载闸门：本轮先按当前设置与打开会话重装一次策略快照。
        // 判定本身在 settings::auto_download；这里只把「本帧该用哪份策略」交给 UI。
        let policy = self.auto_download_policy();
        crate::ui::components::auto_gate::install_current(policy);
        // 头像：本帧真正被画到的那些（懒加载 + 分级优先级）。
        // 闸门在 take_requests 之后、进队列之前判：整份媒体按设置放行或拦下，
        // 头像 / 缩略图 / 贴纸封面没有登记种类，一律放行。
        for (file_id, priority) in crate::ui::components::avatars::take_requests() {
            if file_id != 0 && crate::ui::components::auto_gate::allows_file_id(file_id) {
                self.queue.request_download(file_id, priority, now);
            }
        }
        // TODO(egui): bridge ui::pages::message media/sticker/map caches into the download queue.
        // 每帧最多发 24 条：冷启动时 getMe / getContacts / 头像一个接一个，
        // 又不至于把 TDLib 的请求队列一次塞满。
        // 下载每帧最多取 8 条，剩余预算给普通 TDLib 请求；总发送量仍不超过 24。
        let trace = std::env::var_os("TD_TRACE").is_some();
        let mut drained: Vec<crate::tdlib::api::TdRequest> = self
            .queue
            .drain_downloads(now, 8)
            .into_iter()
            .map(|value| crate::tdlib::api::TdRequest::from(value))
            .collect();
        let remaining = 24usize.saturating_sub(drained.len());
        drained.extend(self.queue.drain(now, remaining));
        if trace && !drained.is_empty() {
            eprintln!("[queue] drain {} requests", drained.len());
        }
        for request in drained {
            if trace {
                eprintln!("[queue] send {}", request.name());
            }
            let extra = request
                .value()
                .get("@extra")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if let Err(error) = self.send_result(request) {
                // 发送失败也要立刻释放去重槽：否则该 key 会卡在 inflight 直到 15s 超时，
                // 网络刚恢复时 getUser / getChatHistory 等请求在这段时间内无法重发。
                if !extra.is_empty() {
                    self.queue.done(&extra);
                }
                if extra.starts_with("settings:") {
                    self.handle_settings_error(&extra, &error, 500);
                } else {
                    eprintln!("[tdlib] {error}");
                }
            }
        }
        for request in crate::tdlib::take_requests() {
            self.send(crate::tdlib::api::TdRequest::from(request));
        }
        self.pump_inactive_queues(now);
        // 首屏之后继续补页：列表还没到底时保持在后台把剩余会话拉进来。
        if self.view == AuthView::Main {
            let pending: Vec<bool> = self.pending_chat_pages.drain(..).collect();
            for archived in pending {
                self.request_chat_list(archived);
            }
            // 文件夹列表同样按需补页（每个 TDLib ChatList 独立分页）。
            let folders: Vec<i32> = self.pending_folder_pages.drain(..).collect();
            for folder_id in folders {
                self.request_chat_folder(folder_id);
            }
        }
    }

    /// 界面是否需要保持刷新：还有请求在飞、或消息历史正在补页。
    ///
    /// 主界面是静态页，没有动画时不再请求重绘；但 TDLib 的响应只能靠帧循环收，
    /// 所以「有待处理请求」时必须继续出帧，否则消息会一直停在「加载中」。
    pub(crate) fn wants_frames(&self) -> bool {
        // 下载在飞不算「需要 60fps」：下载进度 / 占位图由 100ms 档刷新即可，
        // 否则资料页几十个封面排队时 UI 线程一直空转（见 egui_ui 的帧率分档）。
        let busy = self.history.pending || self.queue.has_requests() || self.ai.any_busy();
        // 双进程：后台启动 / core 恢复在飞时必须继续出帧，否则结果要等到下一次
        // 空闲重绘（200ms）才被收走——首帧就卡在开屏上看不到进度。
        #[cfg(feature = "dual-process")]
        {
            busy || self.pending_client.is_some() || self.recovery.next_retry_at.is_some()
        }
        #[cfg(not(feature = "dual-process"))]
        {
            busy
        }
    }

    pub(super) fn send(&self, request: impl Into<crate::tdlib::api::TdRequest>) {
        if let Err(error) = self.send_result(request) {
            eprintln!("[tdlib] {error}");
        }
    }

    pub(super) fn send_result(
        &self,
        request: impl Into<crate::tdlib::api::TdRequest>,
    ) -> Result<(), String> {
        let request: crate::tdlib::api::TdRequest = request.into();
        let name = request.name().to_string();
        let request = request.into_value();
        if std::env::var_os("TD_TRACE_RAW").is_some() {
            eprintln!("[send] {request}");
        }
        match &self.tdlib {
            Some(client) => client.send(&request).map_err(|error| {
                crate::i18n::tr_named(
                    "发送 {name} 失败: {error}",
                    &[("name", &name), ("error", &error.to_string())],
                )
            }),
            None => Err(crate::i18n::tr_named(
                "客户端未就绪，丢弃 {name}",
                &[("name", &name)],
            )),
        }
    }

    /// 当前活动账户的 TDLib 参数。
    pub(super) fn tdlib_config(&self) -> tdlib::TdlibConfig {
        self.tdlib_config_for_account(self.accounts.active_id())
    }

    /// 每个账户独立使用自己的 API ID/Hash 与测试 DC；旧记录缺省时回退全局设置。
    pub(super) fn tdlib_config_for_account(&self, id: &str) -> tdlib::TdlibConfig {
        let advanced = &self.settings.advanced;
        let record = self.accounts.record(id);
        let (api_id, api_hash) = if record.map(|r| r.custom_api).unwrap_or(false) {
            (
                record.and_then(|r| r.api_id),
                record.and_then(|r| r.api_hash.clone()),
            )
        } else {
            let api_id = advanced
                .api_id
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0 && *id != 20_012_972);
            let hash = advanced.api_hash.trim();
            let api_hash = if hash.len() == 32 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
                Some(hash.to_owned())
            } else {
                None
            };
            match (api_id, api_hash) {
                (Some(id), Some(hash)) => (Some(id), Some(hash)),
                _ => (None, None),
            }
        };
        let language = match self.settings.language.index {
            0 | 1 => "zh-hans",
            2 => "en",
            3 => "ru",
            5 => "de",
            6 => "fr",
            _ => "en",
        };
        tdlib::TdlibConfig {
            use_test_dc: record
                .and_then(|r| r.use_test_dc)
                .unwrap_or(advanced.test_dc),
            api_id,
            api_hash,
            system_language_code: language.to_owned(),
        }
    }

    /// 进入登录页时把设置里保存的代理重新加到 TDLib（TDLib 本身不持久化代理）。
    pub(super) fn apply_saved_proxy(&mut self) {
        if self.proxy_applied {
            return;
        }
        self.proxy_applied = true;
        if self.mock {
            return;
        }
        let mode = self.settings.proxy.effective_mode();
        let kind = self.settings.proxy.kind_index.min(2);
        let host = self.settings.proxy.host.trim().to_owned();
        let port = self.settings.proxy.port.trim().parse::<u16>().unwrap_or(0);
        let path = self.settings.proxy.path.clone();
        let secret = self.settings.proxy.secret.clone();
        self.apply_proxy_config(mode, kind, &host, port, &path, &secret);
    }

    /// 把代理配置转成 TDLib addProxy / disableProxy；返回是否实际启用了代理。
    pub(super) fn apply_proxy_config(
        &mut self,
        mode: usize,
        kind: usize,
        host: &str,
        port: u16,
        path: &str,
        secret: &str,
    ) -> bool {
        let disable = |app: &mut Self| {
            app.send(td::disable_proxy().with_extra("auth_proxy_disable"));
        };
        match mode {
            0 | 1 => {
                let Some(system) = crate::system_proxy::current() else {
                    disable(self);
                    return false;
                };
                self.send(
                    td::add_proxy(
                        td::Proxy::proxy {
                            server: system.host,
                            port: i32::from(system.port),
                            r#type: td::ProxyType::proxyTypeHttp {
                                username: String::new(),
                                password: String::new(),
                                http_only: false,
                            },
                        },
                        true,
                        String::new(),
                    )
                    .with_extra("auth_proxy_system"),
                );
                true
            }
            2 => {
                disable(self);
                false
            }
            _ => {
                if host.trim().is_empty() || port == 0 {
                    return false;
                }
                let proxy_type = match kind {
                    0 => td::ProxyType::proxyTypeSocks5 {
                        username: String::new(),
                        password: String::new(),
                    },
                    1 => td::ProxyType::proxyTypeHttp {
                        username: String::new(),
                        password: String::new(),
                        http_only: false,
                    },
                    _ => td::ProxyType::proxyTypeWeb {
                        path: path.to_owned(),
                        secret: secret.to_owned(),
                    },
                };
                self.send(
                    td::add_proxy(
                        td::Proxy::proxy {
                            server: host.to_owned(),
                            port: i32::from(port),
                            r#type: proxy_type,
                        },
                        true,
                        String::new(),
                    )
                    .with_extra("auth_proxy"),
                );
                true
            }
        }
    }

    /// 重建 TDLib 客户端（应用 API 后）：回到开屏，重新走授权态。
    pub(super) fn restart_tdlib(&mut self) {
        self.restart_tdlib_inner(false);
    }

    /// 二维码授权态 → 手机号登录：清掉本地 TDLib 数据库再重建。
    ///
    /// 二维码的 login_token 落在本地库里，只重建客户端会恢复出同一个
    /// WaitOtherDeviceConfirmation，setAuthenticationPhoneNumber 永远发不出去。
    pub(super) fn restart_tdlib_clearing_local_data(&mut self) {
        self.restart_tdlib_inner(true);
    }

    pub(super) fn restart_tdlib_inner(&mut self, clear_local: bool) {
        // 重建前先把排队号码取出来：reset_account_runtime 会清 queued_phone，而
        // 「扫码态输入手机号 → 清库重建 → 到 WaitPhoneNumber 自动补发」正是靠它。
        let queued_phone = self.queued_phone.take();
        // dual-process + Remote：清库重建整段交给 core 的 reinit（02 §8 op=3）。core 内部
        // 就是 close → Drop → 删库（25×200ms）→ 重建，所以 UI 不再发 td::close，也不删
        // 目录（那是 core 进程正在使用的 TDLib 库）。返回 true = 账户已在重建、句柄复用。
        #[cfg(feature = "dual-process")]
        if clear_local && self.reinit_remote_account() {
            self.stop_media();
            self.stop_note_media();
            self.queue = crate::tdlib::queue::RequestQueue::new();
            self.auth = AuthSession::new();
            self.params_sent = false;
            self.reset_account_runtime();
            self.queued_phone = queued_phone;
            return;
        }

        self.close_active_runtime();
        self.queue = crate::tdlib::queue::RequestQueue::new();
        self.auth = AuthSession::new();
        self.params_sent = false;
        self.reset_account_runtime();
        self.queued_phone = queued_phone;
        let id = self.accounts.active_id().to_owned();
        let data_dir = self.accounts.active_dir();
        if clear_local {
            clear_tdlib_local_data(&data_dir);
        }
        self.create_active_tdlib(&id);
    }

    pub(super) fn close_active_runtime(&mut self) {
        self.stop_media();
        // 圆视频会话挂在账户的 TDLib Range 流上：换账户前必须一起收。
        self.stop_note_media();
        self.reset_custom_emoji_runtime();
        let Some(client) = self.tdlib.take() else {
            return;
        };
        // 双进程：关账户是控制面命令（02 §8 op=2）——core 负责 td::close、等
        // authorizationStateClosed 再 Drop client；update 通道由命令本身注销，
        // UI 侧不需要再排空 5s。--in-process 的 Local 与默认构建走下面的老路径。
        #[cfg(feature = "dual-process")]
        if let crate::ipc::TdClient::Remote(remote) = &client {
            if let Err(error) = remote.close_account() {
                eprintln!("[ipc] 关闭账户失败: {error}");
            }
            self.updates = None;
            return;
        }
        let _ = client.send(&request_value(td::close()));
        if let Some(updates) = self.updates.take() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                match updates.recv_timeout(std::time::Duration::from_millis(100)) {
                    Ok(update)
                        if update.get("@type").and_then(Value::as_str)
                            == Some("authorizationStateClosed") =>
                    {
                        break
                    }
                    Ok(_) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break,
                }
            }
        }
    }

    /// dual-process + Remote 下的「清库重建」：整段交给 core 的 reinit（02 §8 op=3）。
    ///
    /// core 侧是 close 旧 client → Drop（释放 TDLib 文件句柄）→ 删 `TDLib/` 库 →
    /// 重建 client；UI 进程只把 update 通道换成 core 新注册的那条，句柄继续复用。
    /// 绝不删 UI 侧目录——那个目录正被 core 的 TDLib 使用（对照 `clear_tdlib_local_data`）。
    ///
    /// 返回 `true` = 已由 core 处理；`false` = 当前不是 Remote（`--in-process` 或
    /// core 起不来时的同进程回退），调用方继续走「close → 删库 → 重建」路径。
    #[cfg(feature = "dual-process")]
    fn reinit_remote_account(&mut self) -> bool {
        let data_dir = self.accounts.active_dir();
        let updates = match self.tdlib.as_ref() {
            Some(crate::ipc::TdClient::Remote(remote)) => remote.reinit_account(&data_dir),
            _ => return false,
        };
        match updates {
            Ok(updates) => {
                eprintln!("[ipc] 账户已由 core 重建（reinit），换用新的 update 通道");
                self.updates = Some(updates);
                true
            }
            Err(error) => {
                // core 拒绝 / 失败时保持现有 client 继续跑：不能回退到「删 UI 侧目录」，
                // core 的 TDLib 还开着它。错误按启动错误暴露给开屏。
                eprintln!("[ipc] core reinit 失败: {error}");
                self.boot_error = Some(format!("重建本地数据失败: {error}"));
                true
            }
        }
    }

    pub(super) fn start_active_tdlib(&mut self) {
        if self.mock {
            return;
        }
        let id = self.accounts.active_id().to_owned();
        self.activate_account_runtime(&id);
    }

    pub(super) fn activate_account_runtime(&mut self, id: &str) {
        if self.mock {
            return;
        }
        // 双进程：切账户时旧账户的在飞启动结果不能落到新账户上（账户 id 不匹配就丢弃）。
        #[cfg(feature = "dual-process")]
        self.drop_pending_client();
        self.reset_custom_emoji_runtime();
        if let Some(runtime) = self.inactive_tdlib.remove(id) {
            eprintln!(
                "[accounts] activate resident client id={} account={id}",
                runtime.client.id()
            );
            self.tdlib = Some(runtime.client);
            self.updates = Some(runtime.updates);
            self.queue = runtime.queue;
            self.auth = runtime.auth;
            self.params_sent = runtime.params_sent;
            return;
        }
        self.create_active_tdlib(id);
    }

    /// 打开活动账户的 TDLib 句柄。
    ///
    /// 双进程：`TdClient::start` 会 spawn core + accept + 握手 + open_account，
    /// 最坏约 12s，绝不能在 UI 线程（App::new / pump 帧）里同步做。这里只做同步的部分
    /// （账户目录、队列 / 授权态重置），真正的 start 丢给后台线程，结果由
    /// `poll_pending_client` 每帧收。单进程（默认构建 / --in-process 回退）仍同步 start。
    pub(super) fn create_active_tdlib(&mut self, id: &str) {
        if self.mock {
            return;
        }
        self.reset_custom_emoji_runtime();
        let Some(dir) = self.accounts.account_dir(id) else {
            self.boot_error = Some(crate::i18n::tr_named(
                "账户不存在: {id}",
                &[("id", &id.to_string())],
            ));
            return;
        };
        // Android：没有二维码登录。旧版本可能把二维码 login_token 存进未登录槽位的 TDLib 库，
        // 重开就从库里恢复出 WaitOtherDeviceConfirmation；这里在新建客户端前清库，
        // 直接以干净的 WaitPhoneNumber 开始手机号登录。已登录账户不动。
        #[cfg(target_os = "android")]
        {
            let logged_in = self
                .accounts
                .record(id)
                .map(|record| record.logged_in)
                .unwrap_or(false);
            if should_clear_unauthenticated_db(true, logged_in) {
                let db = dir.join("TDLib");
                if db.exists() {
                    eprintln!(
                        "[auth] Android 未登录槽位：清理旧版 TDLib 授权状态 {}",
                        db.display()
                    );
                    clear_tdlib_local_data(&dir);
                }
            }
        }
        self.queue = crate::tdlib::queue::RequestQueue::new();
        self.auth = AuthSession::new();
        self.params_sent = false;
        // 双进程：spawn + 握手放后台线程，本帧直接返回（首帧不再空白 ~12s）。
        #[cfg(feature = "dual-process")]
        {
            let _ = dir;
            self.spawn_client_start(id, ClientStartKind::Boot);
        }
        #[cfg(not(feature = "dual-process"))]
        match start_client(&dir, id) {
            Ok((client, rx)) => {
                eprintln!("[accounts] active client ready id={}", client.id());
                self.tdlib = Some(client);
                self.updates = Some(rx);
            }
            Err(error) => {
                eprintln!("[boot] TDLib 启动失败: {error}");
                self.boot_error = Some(error);
            }
        }
    }

    /// 后台线程跑 `TdClient::start`，结果经 channel 回到 UI（不 join、不阻塞帧）。
    ///
    /// 同一时刻只允许一个在飞任务：调用方（首账户启动 / 恢复）负责先清旧槽。旧槽被
    /// drop 后线程发结果失败会自己结束，不会留下僵尸线程。
    #[cfg(feature = "dual-process")]
    pub(super) fn spawn_client_start(&mut self, id: &str, kind: ClientStartKind) {
        let Some(dir) = self.accounts.account_dir(id) else {
            self.boot_error = Some(crate::i18n::tr_named(
                "账户不存在: {id}",
                &[("id", &id.to_string())],
            ));
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let account = id.to_string();
        let thread_account = account.clone();
        let spawned = std::thread::Builder::new()
            .name("td-client-start".to_string())
            .spawn(move || {
                let outcome = start_client(&dir, &thread_account);
                let _ = tx.send(outcome);
            });
        match spawned {
            Ok(_handle) => {
                // 线程句柄不保存、不 join：结果通道是唯一的同步点。
                self.pending_client = Some(PendingClientStart {
                    account,
                    kind,
                    receiver: rx,
                });
            }
            Err(error) => {
                let message = crate::i18n::tr_named(
                    "启动 TDLib 线程失败: {error}",
                    &[("error", &error.to_string())],
                );
                eprintln!("[boot] {message}");
                self.boot_error = Some(message);
            }
        }
    }

    /// 同时登录模式：按账户列表前 N 个选择常驻 client，并保证当前账户在线。
    pub(super) fn start_inactive_tdlibs(&mut self) {
        if self.mock || self.settings.account_mode != AccountMode::AllAccounts {
            return;
        }
        let active = self.accounts.active_id().to_owned();
        let limit = self.settings.advanced.concurrent_account_limit.clamp(1, 50);
        let mut ids: Vec<String> = self
            .accounts
            .records()
            .iter()
            .take(limit)
            .map(|account| account.id.clone())
            .collect();
        if !ids.contains(&active) {
            if ids.len() >= limit {
                ids.pop();
            }
            ids.push(active.clone());
        }
        let desired: HashSet<String> = ids.iter().cloned().collect();
        let stale: Vec<String> = self
            .inactive_tdlib
            .keys()
            .filter(|id| !desired.contains(*id))
            .cloned()
            .collect();
        for id in stale {
            let dir = self.accounts.account_dir(&id).unwrap_or_default();
            if let Some(runtime) = self.inactive_tdlib.remove(&id) {
                Self::shutdown_runtime(runtime, false, &dir);
            }
        }
        for id in ids {
            if id == active || self.inactive_tdlib.contains_key(&id) {
                continue;
            }
            let Some(dir) = self.accounts.account_dir(&id) else {
                continue;
            };
            let config = self.tdlib_config_for_account(&id);
            match start_client(&dir, &id) {
                Ok((client, updates)) => {
                    eprintln!(
                        "[accounts] inactive client ready id={} account={id}",
                        client.id()
                    );
                    self.inactive_tdlib.insert(
                        id,
                        InactiveTdlibRuntime {
                            client,
                            updates,
                            queue: crate::tdlib::queue::RequestQueue::new(),
                            auth: AuthSession::new(),
                            config,
                            params_sent: false,
                            metadata_requested: false,
                            notification_seen: false,
                        },
                    );
                }
                Err(error) => eprintln!("[accounts] {id} 启动失败: {error}"),
            }
        }
    }

    pub(super) fn park_active_runtime(&mut self, id: &str) {
        let id = id.to_owned();
        if let (Some(client), Some(updates)) = (self.tdlib.take(), self.updates.take()) {
            eprintln!("[accounts] park client id={} account={id}", client.id());
            let config = self.tdlib_config_for_account(&id);
            self.inactive_tdlib.insert(
                id,
                InactiveTdlibRuntime {
                    client,
                    updates,
                    queue: std::mem::take(&mut self.queue),
                    auth: std::mem::replace(&mut self.auth, AuthSession::new()),
                    config,
                    params_sent: self.params_sent,
                    metadata_requested: false,
                    notification_seen: false,
                },
            );
        }
        self.reset_custom_emoji_runtime();
    }

    /// 排空非活动账户 update：活动 UI 不接收业务数据，只维护元数据与后台消息提示。
    pub(super) fn pump_inactive_updates(&mut self) {
        let desktop = self.settings.notifications.desktop;
        let preview = self.settings.notifications.preview;
        let mut ids: Vec<String> = self.inactive_tdlib.keys().cloned().collect();
        ids.sort();
        if ids.is_empty() {
            return;
        }
        let start = self.inactive_pump_cursor % ids.len();
        ids.rotate_left(start);
        self.inactive_pump_cursor = (start + 1) % ids.len();

        let mut ready_ids = Vec::new();
        let mut profiles = Vec::new();
        let mut notifications = Vec::new();
        // 账户头像：非活动常驻账户的 user / updateUser / file / updateFile 交给 App 侧落盘。
        let mut avatar_updates: Vec<(String, Value)> = Vec::new();
        let mut budget = 256usize;
        // 已缓存 tg id 的账户不必再 getMe；后台只维护连接和通知。
        let cached_identities: Vec<String> = self
            .accounts
            .records()
            .iter()
            .filter(|account| account.tg_id.is_some())
            .map(|account| account.id.clone())
            .collect();
        for id in ids {
            if budget == 0 {
                break;
            }
            let Some(runtime) = self.inactive_tdlib.get_mut(&id) else {
                continue;
            };
            let take = budget.min(64);
            let batch: Vec<Value> = std::iter::from_fn(|| runtime.updates.try_recv().ok())
                .take(take)
                .collect();
            budget = budget.saturating_sub(batch.len());
            for update in batch {
                let kind = update
                    .get("@type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let extra = update
                    .get("@extra")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !extra.is_empty() {
                    runtime.queue.done(extra);
                }
                // 账户头像（见 app/accounts.rs::on_inactive_account_update）：只白名单收集，
                // 不改变下面既有分支的处理顺序。
                if matches!(kind, "user" | "updateUser" | "file" | "updateFile") {
                    avatar_updates.push((id.clone(), update.clone()));
                }
                // 通知类 update 直接走下面的 JSON 分发：不要先 parse::<td::Update>。
                // 声明层枚举的反序列化在 debug 构建里每层都是几十万字节级栈帧
                // （Update / Message / MessageContent），多账户常驻时同样会撞栈；
                // 下面的 updateNewMessage / updateNotification / updateNotificationGroup
                // 分支已覆盖等价的 JSON 提取。
                match kind {
                    "updateAuthorizationState" => {
                        let state = update
                            .get("authorization_state")
                            .cloned()
                            .unwrap_or(Value::Null);
                        runtime.auth.set_state(&state);
                        if matches!(runtime.auth.state, AuthState::WaitTdlibParameters)
                            && !runtime.params_sent
                        {
                            if let Ok(request) = tdlib::set_tdlib_parameters(
                                &crate::accounts::account_dir(&self.data_dir, &id),
                                &runtime.config,
                            ) {
                                if runtime.client.send(request.value()).is_ok() {
                                    runtime.params_sent = true;
                                }
                            }
                        }
                    }
                    other if other.starts_with("authorizationState") => {
                        runtime.auth.set_state(&update);
                        if matches!(runtime.auth.state, AuthState::WaitTdlibParameters)
                            && !runtime.params_sent
                        {
                            if let Ok(request) = tdlib::set_tdlib_parameters(
                                &crate::accounts::account_dir(&self.data_dir, &id),
                                &runtime.config,
                            ) {
                                if runtime.client.send(request.value()).is_ok() {
                                    runtime.params_sent = true;
                                }
                            }
                        }
                    }
                    "user" if extra == "get_me" => {
                        let payload = update.get("user").unwrap_or(&update);
                        if let Some(info) = UserInfo::from_json(payload) {
                            profiles.push((id.clone(), info));
                        }
                    }
                    "updateNewMessage" if !runtime.notification_seen => {
                        if let Some(message) = update.get("message") {
                            notifications.push((id.clone(), background_message_from_json(message)));
                        }
                    }
                    "updateNotification" => {
                        runtime.notification_seen = true;
                        if let Some(notification) = update.get("notification") {
                            if let Some(message) = notification.pointer("/type/message") {
                                notifications
                                    .push((id.clone(), background_message_from_json(message)));
                            }
                        }
                    }
                    "updateNotificationGroup" => {
                        runtime.notification_seen = true;
                        if let Some(items) =
                            update.get("added_notifications").and_then(Value::as_array)
                        {
                            for notification in items {
                                if let Some(message) = notification.pointer("/type/message") {
                                    notifications
                                        .push((id.clone(), background_message_from_json(message)));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if matches!(runtime.auth.state, AuthState::Ready) && !runtime.metadata_requested {
                runtime.metadata_requested = true;
                if !cached_identities.contains(&id) {
                    ready_ids.push(id.clone());
                    let _ = runtime
                        .client
                        .send(&request_value(td::get_me().with_extra("get_me")));
                }
            }
        }
        // 头像落盘放在 batch 循环之后：pump 里还借着 inactive_tdlib 的可变借用。
        for (id, update) in avatar_updates {
            self.on_inactive_account_update(&id, &update);
        }
        for id in ready_ids {
            let _ = self.accounts.mark_ready(&id, "");
        }
        for (id, info) in profiles {
            let phone = info.phone.clone().unwrap_or_default();
            let _ = self.accounts.update_profile(
                &id,
                Some(info.id),
                &info.first_name,
                &info.last_name,
                info.username.as_deref().unwrap_or_default(),
                &phone,
                info.id.rem_euclid(8) as u8,
            );
        }
        if desktop {
            // 「窗口在前台时也通知」关掉后，前台（视口有焦点）不再弹提示，只保留后台提示。
            let focused_skip =
                self.window_focused && !self.settings.security_extra.when_app_focused;
            for (id, message) in notifications {
                if focused_skip {
                    break;
                }
                if message.is_outgoing {
                    continue;
                }
                if message.disable_notification {
                    continue;
                }
                let message_id = message.id;
                if message_id != 0
                    && !self
                        .background_seen_messages
                        .insert((id.clone(), message_id))
                {
                    continue;
                }
                let text = if preview {
                    message.text.as_deref().unwrap_or("收到新消息")
                } else {
                    "你有一条新消息"
                };
                let name = self
                    .accounts
                    .record(&id)
                    .map(|account| account.display_name())
                    .unwrap_or_else(|| id.clone());
                crate::ui::components::toast::info(format!("{name}：{text}"));
            }
        }
        if self.background_seen_messages.len() > 1024 {
            let keep: HashSet<(String, i64)> = self
                .background_seen_messages
                .iter()
                .take(512)
                .cloned()
                .collect();
            self.background_seen_messages = keep;
        }
    }

    /// 非活动账户的请求队列也持续推进，避免常驻 client 的 in-flight 永久占住。
    pub(super) fn pump_inactive_queues(&mut self, now: f64) {
        for runtime in self.inactive_tdlib.values_mut() {
            let _ = runtime.queue.expire(now);
            // 非活动账户的头像下载：和活动账户共用一个调度器，只是 client 不同。
            for value in runtime.queue.drain_downloads(now, 2) {
                let request = crate::tdlib::api::TdRequest::from(value).into_value();
                if let Err(error) = runtime.client.send(&request) {
                    eprintln!("[accounts] 非活动账户下载发送失败: {error}");
                }
            }
            for request in runtime.queue.drain(now, 4) {
                let request = request.into_value();
                if let Err(error) = runtime.client.send(&request) {
                    eprintln!("[accounts] 非活动账户请求发送失败: {error}");
                }
            }
        }
    }

    pub(super) fn park_or_close_active_runtime(&mut self, previous: &str) {
        // 双进程：旧账户的后台启动 / 恢复结果已经无意义，直接丢弃（poll 里还有账户 id 校验兜底）。
        #[cfg(feature = "dual-process")]
        self.drop_pending_client();
        if self.settings.account_mode == AccountMode::AllAccounts {
            // 同时登录：只是把 runtime 搬进 inactive map（client 不销毁），切回来直接复用。
            self.park_active_runtime(previous);
            return;
        }
        // 单账户模式：关掉 client。双进程下「关账户」是 core 的控制面命令（02 §8 op=2），
        // Local（--in-process）与默认构建仍是 td::close 请求。
        #[cfg(feature = "dual-process")]
        if let Some(crate::ipc::TdClient::Remote(remote)) = self.tdlib.as_ref() {
            if let Err(error) = remote.close_account() {
                eprintln!("[ipc] 关闭账户失败: {error}");
            }
        } else {
            if let Some(client) = &self.tdlib {
                let _ = client.send(&request_value(td::close()));
            }
        }
        #[cfg(not(feature = "dual-process"))]
        if let Some(client) = &self.tdlib {
            let _ = client.send(&request_value(td::close()));
        }
        self.tdlib = None;
        self.updates = None;
        self.queue = crate::tdlib::queue::RequestQueue::new();
        self.auth = AuthSession::new();
        self.params_sent = false;
        self.reset_custom_emoji_runtime();
    }

    /// 关闭 / 销毁一个非活动账户的 runtime。
    ///
    /// 返回 true = 目录删除已交给 core（op=5 带绝对路径，core 先销毁 client 再删目录），
    /// 调用方不要再在 UI 侧直删——TDLib 的文件句柄在 core 进程里，直删必然失败。
    pub(super) fn shutdown_runtime(
        runtime: InactiveTdlibRuntime,
        logout: bool,
        dir: &std::path::Path,
    ) -> bool {
        // 双进程：账户生命周期在 core，UI 只发控制面命令（02 §8 op=2 / op=5）。
        // 通道由命令本身注销，不需要再像 Local 那样等 authorizationStateClosed。
        #[cfg(feature = "dual-process")]
        if let crate::ipc::TdClient::Remote(remote) = &runtime.client {
            if logout {
                match remote.remove_account(dir) {
                    Ok(()) => {
                        eprintln!("[ipc] 已销毁账户 {}（目录由 core 删除）", remote.account());
                        return true;
                    }
                    Err(error) => eprintln!("[ipc] 销毁账户 {} 失败: {error}", remote.account()),
                }
            }
            match remote.close_account() {
                Ok(()) => eprintln!("[ipc] 已关闭账户 {}", remote.account()),
                Err(error) => eprintln!("[ipc] 关闭账户 {} 失败: {error}", remote.account()),
            }
            return false;
        }
        let _ = dir;
        let request: crate::tdlib::api::TdRequest = if logout {
            td::log_out().into()
        } else {
            td::close().into()
        };
        let _ = runtime.client.send(request.value());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            match runtime
                .updates
                .recv_timeout(std::time::Duration::from_millis(100))
            {
                Ok(update) => {
                    if update.get("@type").and_then(Value::as_str)
                        == Some("authorizationStateClosed")
                    {
                        break;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
        }
        // Local：目录由调用方在 UI 侧删（core 不在，没有别的删除者）。
        false
    }
}

#[cfg(test)]
mod tests {
    // 不能 use super::*：父模块 glob 导入了 gpui 的宏，会让 #[test] 解析成同名宏。
    use super::{
        background_message_from_json, coalesce_chat_updates, coalesce_key,
        should_clear_unauthenticated_db,
    };
    use crate::tdlib::api::td_api as td;
    use serde_json::{json, Value};

    fn kind(update: &Value) -> &str {
        update
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    #[test]
    fn keeps_only_the_last_update_of_a_chat_in_a_batch() {
        let batch = vec![
            json!({"@type": "updateChatUnreadCount", "chat_id": 7, "unread_count": 1}),
            json!({"@type": "updateChatTitle", "chat_id": 8, "title": "b"}),
            json!({"@type": "updateChatUnreadCount", "chat_id": 7, "unread_count": 5}),
            json!({"@type": "updateChatTitle", "chat_id": 8, "title": "c"}),
        ];
        let out = coalesce_chat_updates(batch);
        assert_eq!(out.len(), 2);
        // 顺序按「最后一次出现」的位置：unread 在前、title 在后。
        assert_eq!(kind(&out[0]), "updateChatUnreadCount");
        assert_eq!(out[0]["unread_count"], json!(5));
        assert_eq!(kind(&out[1]), "updateChatTitle");
        assert_eq!(out[1]["title"], json!("c"));
    }

    #[test]
    fn never_drops_responses_or_structural_updates() {
        let batch = vec![
            json!({"@type": "updateChatOrder", "chat_id": 1, "order": 10, "@extra": "x"}),
            json!({"@type": "updateChatOrder", "chat_id": 1, "order": 20, "@extra": "y"}),
            json!({"@type": "updateNewChat", "chat": {"id": 1}}),
            json!({"@type": "updateNewChat", "chat": {"id": 1}}),
            json!({"@type": "updateFile", "file": {"id": 3}}),
            json!({"@type": "updateFile", "file": {"id": 3}}),
        ];
        let out = coalesce_chat_updates(batch);
        // 带 @extra 的响应（合并会让去重槽不释放）、updateNewChat、updateFile 都不合并。
        assert_eq!(out.len(), 6);
    }

    #[test]
    fn position_updates_for_different_lists_are_both_kept() {
        let batch = vec![
            json!({"@type": "updateChatPosition", "chat_id": 1,
                   "position": {"list": {"@type": "chatListMain"}, "order": 60, "is_pinned": false}}),
            json!({"@type": "updateChatPosition", "chat_id": 1,
                   "position": {"list": {"@type": "chatListArchive"}, "order": 0, "is_pinned": false}}),
            // 同一列表的第二次位置更新：只保留这条。
            json!({"@type": "updateChatPosition", "chat_id": 1,
                   "position": {"list": {"@type": "chatListMain"}, "order": 70, "is_pinned": true}}),
        ];
        let out = coalesce_chat_updates(batch);
        assert_eq!(out.len(), 2, "主列表只留最后一条，归档那条必须留着");
        assert_eq!(
            out[0]["position"]["list"]["@type"],
            json!("chatListArchive")
        );
        assert_eq!(out[1]["position"]["order"], json!(70));
    }

    #[test]
    fn single_update_batch_is_returned_as_is() {
        let batch = vec![json!({"@type": "updateChatTitle", "chat_id": 1, "title": "a"})];
        assert_eq!(coalesce_chat_updates(batch).len(), 1);
    }

    /// 发送失败（这里用未就绪的 TDLib 客户端构造）也必须立刻释放去重槽：
    #[test]
    fn failed_send_releases_dedupe_slot_immediately() {
        let mut app = crate::app::App::new_headless();
        let key = "getUser:7".to_owned();
        assert!(app.queue.push(
            key.clone(),
            crate::tdlib::queue::Priority::High,
            td::get_user(7)
        ));
        // new_headless 没有 TDLib 客户端：pump 时 send_result 必然返回 Err。
        app.pump_queue(0.0);
        assert!(app
            .queue
            .push(key, crate::tdlib::queue::Priority::High, td::get_user(7)));
    }

    /// JSON 分类：列表维度（主列表 0、归档 1、文件夹 2+folder_id、其它 3）。
    #[test]
    fn list_key_classification_matches_json_semantics() {
        for (list, expected) in [
            (json!({"@type": "chatListMain"}), 0),
            (json!({"@type": "chatListArchive"}), 1),
            (json!({"@type": "chatListFolder", "chat_folder_id": 7}), 9),
        ] {
            let update = json!({
                "@type": "updateChatPosition",
                "chat_id": 1,
                "position": {"@type": "chatPosition", "list": list, "order": 60, "is_pinned": false}
            });
            let key = coalesce_key(&update, 1).expect("updateChatPosition 应有 chat_id");
            assert_eq!((key.code, key.chat_id, key.list), (1, 1, expected));
        }
    }

    /// 声明层已移除的旧 update（updateChatUnreadCount）必须走 JSON 分类，行为不变。
    #[test]
    fn coalesce_falls_back_for_updates_removed_from_schema() {
        let batch = vec![
            json!({"@type": "updateChatUnreadCount", "chat_id": 7, "unread_count": 1}),
            json!({"@type": "updateChatUnreadCount", "chat_id": 7, "unread_count": 9}),
        ];
        let out = coalesce_chat_updates(batch);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["unread_count"], json!(9));
    }

    /// JSON message → 桌面通知字段（含 messageText 正文提取）。
    #[test]
    fn background_message_reads_json_fields() {
        let message = json!({
            "@type": "message",
            "id": 5,
            "chat_id": 7,
            "is_outgoing": true,
            "is_pinned": false,
            "is_from_offline": false,
            "can_be_saved": true,
            "has_timestamped_media": false,
            "is_channel_post": false,
            "is_paid_star_suggested_post": false,
            "is_paid_gram_suggested_post": false,
            "contains_unread_mention": false,
            "contains_unread_poll_votes": false,
            "date": 100,
            "edit_date": 0,
            "self_destruct_in": 0,
            "auto_delete_in": 0,
            "via_bot_user_id": 0,
            "sender_business_bot_user_id": 0,
            "sender_boost_count": 0,
            "sender_tag": "",
            "paid_message_star_count": 0,
            "author_signature": "",
            "media_album_id": 0,
            "effect_id": 0,
            "summary_language_code": "",
            "ephemeral_message_id": 0,
            "chat_instance": 0,
            "content": {
                "@type": "messageText",
                "text": {"@type": "formattedText", "text": "hello", "entities": []}
            }
        });
        let parsed = background_message_from_json(&message);
        assert_eq!(parsed.id, 5);
        assert!(parsed.is_outgoing);
        // 预览正文按 TDLib 实际结构从 content.text.text 取。
        assert_eq!(parsed.text.as_deref(), Some("hello"));

        // 字段不全的测试夹具：缺失字段按 false / 0 处理。
        let legacy = background_message_from_json(&json!({
            "id": 6,
            "is_outgoing": false,
            "content": {
                "@type": "messageText",
                "text": {"@type": "formattedText", "text": "fallback", "entities": []}
            }
        }));
        assert_eq!(legacy.id, 6);
        assert!(!legacy.is_outgoing);
        assert_eq!(legacy.text.as_deref(), Some("fallback"));
    }

    #[test]
    fn android_clears_only_unauthenticated_tdlib_db() {
        assert!(
            should_clear_unauthenticated_db(true, false),
            "安卓未登录槽位要清掉旧二维码 token"
        );
        assert!(
            !should_clear_unauthenticated_db(true, true),
            "已登录账户不能清库"
        );
        assert!(
            !should_clear_unauthenticated_db(false, false),
            "桌面保留二维码登录/旧行为"
        );
    }
}
