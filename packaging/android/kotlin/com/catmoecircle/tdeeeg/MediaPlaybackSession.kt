package com.catmoecircle.tdeeeg

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.drawable.Icon
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.util.Log

/**
 * 安卓「系统播放器」：把 Rust 音乐播放器的「正在播放」快照发布成
 * MediaSession + MediaStyle 通知 + 前台服务。
 *
 * 这样通知栏 / 锁屏 / 蓝牙耳机 / 媒体键都会出现系统标准的播放卡片：曲目、歌手、封面、
 * 进度，以及 上一首 / 播放暂停 / 下一首 三个按钮；切后台后前台服务保活，按钮回调直接
 * 送回 Rust 的音乐播放器。
 *
 * 与 Rust 的契约（JNI 短名）：
 *   Rust → Kotlin（com.catmoecircle.tdeeeg.MediaPlaybackSession，全部 @JvmStatic）：
 *     update(title, artist, album, coverPath, playing, positionMs, durationMs)
 *     clear()
 *     shutdown()
 *   Kotlin → Rust（Rust 侧导出 Java_com_catmoecircle_tdeeeg_MediaPlaybackSession_nativeOnMediaCommand）：
 *     nativeOnMediaCommand(command: Int, value: Long)
 *       0 = Play / 1 = Pause / 2 = Stop / 3 = Next / 4 = Previous / 5 = Seek（毫秒）
 *   字符串用普通 Java String，由 Rust 侧以 UTF-16 构造（NewString），任意曲名 / emoji 都不会乱码。
 *
 * 线程模型：Rust 在 UI 线程或后台音乐线程里调进来，统一 post 到主线程 Handler 再动
 * MediaSession / NotificationManager；系统媒体按钮回调也在主线程，只把命令转给 Rust
 * （Rust 侧只入队，由播放器下一次 tick 应用），不在回调里做重活。
 */
object MediaPlaybackSession {
    private const val TAG = "TdeeegMedia"
    private const val CHANNEL_ID = "tdeeeg_media_playback"
    private const val NOTIFICATION_ID = 0x5444

    /** 媒体命令编号：与 Rust 侧 `Java_com_catmoecircle_tdeeeg_MediaPlaybackSession_nativeOnMediaCommand` 一致。 */
    private const val CMD_PLAY = 0
    private const val CMD_PAUSE = 1
    private const val CMD_STOP = 2
    private const val CMD_NEXT = 3
    private const val CMD_PREVIOUS = 4
    private const val CMD_SEEK = 5

    private val mainHandler = Handler(Looper.getMainLooper())

    private var appContext: Context? = null
    private var session: MediaSession? = null

    /** 前台服务是否已经 startForeground（通知是否挂在服务上）。 */
    private var foreground = false

    /** 是否已经叫过 startForegroundService（服务可能还在启动路上，避免每次更新重复拉起）。 */
    private var serviceStarted = false

    /** 本次进程是否已经向用户弹过 POST_NOTIFICATIONS 授权框（避免每 500ms 重复弹）。 */
    private var notificationPermissionRequested = false

    /** 是否有正在展示的曲目（update 过且还没 clear）。 */
    private var hasTrack = false

    // 最近一次发布的快照：服务启动 / 通知重建时用。
    private var title = ""
    private var artist = ""
    private var album = ""
    private var coverPath: String? = null
    private var artwork: Bitmap? = null
    private var playing = false
    private var positionMs = 0L
    private var durationMs = 0L

    /** 上一次推给 MediaSession 的元数据指纹：曲目没变就不重建 metadata / 不解码封面。 */
    private var lastMetaKey = ""

    /** Application.onCreate 里调用：保存 Context 并建通知渠道。 */
    @JvmStatic
    fun attach(context: Context) {
        appContext = context.applicationContext
        try {
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            if (nm.getNotificationChannel(CHANNEL_ID) == null) {
                val channel = NotificationChannel(
                    CHANNEL_ID,
                    "音乐播放",
                    NotificationManager.IMPORTANCE_LOW,
                )
                channel.description = "音乐播放控制（通知栏 / 锁屏）"
                channel.setShowBadge(false)
                channel.lockscreenVisibility = Notification.VISIBILITY_PUBLIC
                nm.createNotificationChannel(channel)
            }
        } catch (t: Throwable) {
            Log.w(TAG, "创建媒体通知渠道失败", t)
        }
    }

    // ── Rust → Kotlin ──────────────────────────────────────────────────────

    /** 发布 / 更新正在播放快照（计时位置、播放状态、曲目信息）。 */
    @JvmStatic
    fun update(
        title: String?,
        artist: String?,
        album: String?,
        coverPath: String?,
        playing: Boolean,
        positionMs: Long,
        durationMs: Long,
    ) {
        val ctx = appContext ?: return
        val t = title ?: ""
        val a = artist ?: ""
        val al = album ?: ""
        val cp = coverPath
        val p = playing
        val pos = positionMs.coerceAtLeast(0L)
        val dur = durationMs.coerceAtLeast(0L)
        mainHandler.post {
            try {
                updateOnMain(ctx, t, a, al, cp, p, pos, dur)
            } catch (t: Throwable) {
                Log.w(TAG, "更新系统媒体会话失败", t)
            }
        }
    }

    /** 没有曲目 / 播放器销毁：撤掉通知与系统媒体卡片，释放会话。 */
    @JvmStatic
    fun clear() {
        val ctx = appContext ?: return
        mainHandler.post { teardownOnMain(ctx) }
    }

    /** 应用退出：停止前台服务、撤销通知、释放 MediaSession。 */
    @JvmStatic
    fun shutdown() {
        clear()
    }

    // ── 主线程实现 ─────────────────────────────────────────────────────────

    @Suppress("DEPRECATION")
    private fun ensureSession(ctx: Context): MediaSession {
        session?.let { return it }
        val s = MediaSession(ctx, "tdeeeg")
        // 耳机线控 / 蓝牙媒体键：API 26 起默认也会派发给活跃会话的 Callback，这里显式置位
        // 是为了兼容 26–27 上必须声明才转发媒体键的行为（两个常量在 26+ 已标记废弃）。
        s.setFlags(
            MediaSession.FLAG_HANDLES_MEDIA_BUTTONS or
                MediaSession.FLAG_HANDLES_TRANSPORT_CONTROLS,
        )
        s.setCallback(object : MediaSession.Callback() {
            override fun onPlay() = dispatchCommand(CMD_PLAY, 0L)
            override fun onPause() = dispatchCommand(CMD_PAUSE, 0L)
            override fun onStop() = dispatchCommand(CMD_STOP, 0L)
            override fun onSkipToNext() = dispatchCommand(CMD_NEXT, 0L)
            override fun onSkipToPrevious() = dispatchCommand(CMD_PREVIOUS, 0L)
            override fun onSeekTo(pos: Long) = dispatchCommand(CMD_SEEK, pos)
        })
        launchIntent(ctx)?.let { s.setSessionActivity(it) }
        session = s
        return s
    }

    private fun updateOnMain(
        ctx: Context,
        newTitle: String,
        newArtist: String,
        newAlbum: String,
        newCoverPath: String?,
        newPlaying: Boolean,
        newPositionMs: Long,
        newDurationMs: Long,
    ) {
        val s = ensureSession(ctx)
        if (!s.isActive) {
            s.isActive = true
        }
        title = newTitle
        artist = newArtist
        album = newAlbum
        playing = newPlaying
        positionMs = newPositionMs
        durationMs = newDurationMs
        hasTrack = true

        // 元数据只在曲目 / 封面 / 时长变化时重建：计时位置每 500ms 推一次，不能每次都重建。
        val metaKey = "$newTitle\u0000$newArtist\u0000$newAlbum\u0000${newCoverPath ?: ""}\u0000$newDurationMs"
        if (metaKey != lastMetaKey) {
            lastMetaKey = metaKey
            if (newCoverPath != coverPath) {
                coverPath = newCoverPath
                artwork = loadArtwork(newCoverPath)
            }
            val meta = MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, newTitle)
                .putString(MediaMetadata.METADATA_KEY_ARTIST, newArtist)
                .putString(MediaMetadata.METADATA_KEY_ALBUM, newAlbum)
                .putString(MediaMetadata.METADATA_KEY_DISPLAY_TITLE, newTitle)
                .putString(MediaMetadata.METADATA_KEY_DISPLAY_SUBTITLE, newArtist)
                .putLong(MediaMetadata.METADATA_KEY_DURATION, newDurationMs)
            artwork?.let {
                meta.putBitmap(MediaMetadata.METADATA_KEY_ART, it)
                meta.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, it)
            }
            s.setMetadata(meta.build())
        }

        val state = if (newPlaying) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED
        val speed = if (newPlaying) 1.0f else 0.0f
        val actions = PlaybackState.ACTION_PLAY or
            PlaybackState.ACTION_PAUSE or
            PlaybackState.ACTION_PLAY_PAUSE or
            PlaybackState.ACTION_STOP or
            PlaybackState.ACTION_SKIP_TO_NEXT or
            PlaybackState.ACTION_SKIP_TO_PREVIOUS or
            PlaybackState.ACTION_SEEK_TO
        val playbackState = PlaybackState.Builder()
            .setActions(actions)
            .setState(state, newPositionMs, speed, SystemClock.elapsedRealtime())
            .build()
        s.setPlaybackState(playbackState)

        // Android 13+：媒体会话通知通常免运行时授权，但部分厂商仍要求通知权限才会在
        // 控制中心 / 锁屏显示媒体卡片；首次发布时申请一次，授权后下一次 update 会重新 notify。
        if (Build.VERSION.SDK_INT >= 33 &&
            ctx.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) !=
            android.content.pm.PackageManager.PERMISSION_GRANTED &&
            !notificationPermissionRequested &&
            TdeeegActivity.requestMediaNotificationPermission()
        ) {
            notificationPermissionRequested = true
        }

        val notification = buildNotification(ctx, s)
        val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        nm.notify(NOTIFICATION_ID, notification)
        if (!serviceStarted) {
            // 第一次发布：拉起前台服务并把它挂到这条通知上（后续更新用 notify 原地刷新）。
            serviceStarted = true
            try {
                val intent = Intent(ctx, MediaPlaybackService::class.java)
                    .setAction(MediaPlaybackService.ACTION_SHOW)
                ctx.startForegroundService(intent)
            } catch (t: Throwable) {
                serviceStarted = false
                Log.w(TAG, "启动媒体前台服务失败", t)
            }
        }
    }

    private fun teardownOnMain(ctx: Context) {
        hasTrack = false
        playing = false
        positionMs = 0L
        durationMs = 0L
        title = ""
        artist = ""
        album = ""
        coverPath = null
        artwork = null
        lastMetaKey = ""
        val s = session
        session = null
        try {
            s?.isActive = false
            s?.release()
        } catch (t: Throwable) {
            Log.w(TAG, "释放媒体会话失败", t)
        }
        try {
            val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            nm.cancel(NOTIFICATION_ID)
        } catch (t: Throwable) {
            Log.w(TAG, "撤销媒体通知失败", t)
        }
        try {
            ctx.stopService(Intent(ctx, MediaPlaybackService::class.java))
        } catch (t: Throwable) {
            Log.w(TAG, "停止媒体前台服务失败", t)
        }
        foreground = false
        serviceStarted = false
    }

    /** 前台服务 onStartCommand(ACTION_SHOW) 时调用：把最新通知挂到 startForeground 上。 */
    @JvmStatic
    fun startForeground(service: Service) {
        val notification = currentNotification(service) ?: run {
            service.stopSelf()
            return
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                service.startForeground(
                    NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK,
                )
            } else {
                service.startForeground(NOTIFICATION_ID, notification)
            }
            foreground = true
        } catch (t: Throwable) {
            Log.w(TAG, "startForeground 失败", t)
            // 没挂上前台通知就别让服务继续跑：startForegroundService 之后不 startForeground
            // 会被系统判定为违规（ANR / 崩溃），主动 stopSelf 让系统按正常停止处理。
            service.stopSelf()
        }
    }

    /** 通知按钮 / 媒体键经前台服务转进来的动作。 */
    @JvmStatic
    fun handleServiceAction(action: String?) {
        when (action) {
            MediaPlaybackService.ACTION_PLAY -> dispatchCommand(CMD_PLAY, 0L)
            MediaPlaybackService.ACTION_PAUSE -> dispatchCommand(CMD_PAUSE, 0L)
            MediaPlaybackService.ACTION_TOGGLE -> dispatchCommand(
                if (playing) CMD_PAUSE else CMD_PLAY,
                0L,
            )
            MediaPlaybackService.ACTION_NEXT -> dispatchCommand(CMD_NEXT, 0L)
            MediaPlaybackService.ACTION_PREVIOUS -> dispatchCommand(CMD_PREVIOUS, 0L)
            MediaPlaybackService.ACTION_STOP -> dispatchCommand(CMD_STOP, 0L)
        }
    }

    /** 服务销毁时同步状态（例如系统回收 / stopService）。 */
    @JvmStatic
    fun onServiceDestroyed() {
        foreground = false
        serviceStarted = false
    }

    /** 通知权限授权结果回来后重发一次媒体通知；此前前台服务没起来也一并补拉起。 */
    @JvmStatic
    fun refreshNotification() {
        val ctx = appContext ?: return
        mainHandler.post {
            if (!hasTrack) return@post
            val s = session ?: return@post
            try {
                val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
                nm.notify(NOTIFICATION_ID, buildNotification(ctx, s))
                if (!foreground) {
                    serviceStarted = false
                    val intent = Intent(ctx, MediaPlaybackService::class.java)
                        .setAction(MediaPlaybackService.ACTION_SHOW)
                    ctx.startForegroundService(intent)
                    serviceStarted = true
                }
            } catch (t: Throwable) {
                Log.w(TAG, "刷新媒体通知失败", t)
            }
        }
    }

    // ── 通知与会话 ─────────────────────────────────────────────────────────

    private fun currentNotification(ctx: Context): Notification? {
        if (!hasTrack) {
            return null
        }
        val s = session ?: return null
        return try {
            buildNotification(ctx, s)
        } catch (t: Throwable) {
            Log.w(TAG, "构建媒体通知失败", t)
            null
        }
    }

    private fun buildNotification(ctx: Context, s: MediaSession): Notification {
        val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (nm.getNotificationChannel(CHANNEL_ID) == null) {
            attach(ctx)
        }
        val toggleAction = if (playing) {
            MediaPlaybackService.ACTION_PAUSE
        } else {
            MediaPlaybackService.ACTION_PLAY
        }
        val toggleIcon = if (playing) {
            android.R.drawable.ic_media_pause
        } else {
            android.R.drawable.ic_media_play
        }
        val toggleLabel = if (playing) "暂停" else "播放"
        val builder = Notification.Builder(ctx, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(title.ifEmpty { "tdeeeg" })
            .setContentText(artist)
            .setContentIntent(launchIntent(ctx))
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setOnlyAlertOnce(true)
            .setShowWhen(false)
            .setOngoing(playing)
            .addAction(
                mediaAction(
                    ctx,
                    android.R.drawable.ic_media_previous,
                    "上一首",
                    serviceIntent(ctx, MediaPlaybackService.ACTION_PREVIOUS, 1),
                ),
            )
            .addAction(
                mediaAction(
                    ctx,
                    toggleIcon,
                    toggleLabel,
                    serviceIntent(ctx, toggleAction, 2),
                ),
            )
            .addAction(
                mediaAction(
                    ctx,
                    android.R.drawable.ic_media_next,
                    "下一首",
                    serviceIntent(ctx, MediaPlaybackService.ACTION_NEXT, 3),
                ),
            )
            .setStyle(
                Notification.MediaStyle()
                    .setMediaSession(s.sessionToken)
                    .setShowActionsInCompactView(0, 1, 2),
            )
        return builder.build()
    }

    /** 通知按钮：Icon 版 `Notification.Action.Builder`（Int 图标的旧重载已废弃）。 */
    private fun mediaAction(
        ctx: Context,
        iconRes: Int,
        title: String,
        intent: PendingIntent,
    ): Notification.Action =
        Notification.Action.Builder(Icon.createWithResource(ctx, iconRes), title, intent).build()

    private fun launchIntent(ctx: Context): PendingIntent? {
        val intent = ctx.packageManager.getLaunchIntentForPackage(ctx.packageName) ?: return null
        intent.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        return PendingIntent.getActivity(
            ctx,
            0,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun serviceIntent(ctx: Context, action: String, requestCode: Int): PendingIntent {
        val intent = Intent(ctx, MediaPlaybackService::class.java).setAction(action)
        return PendingIntent.getService(
            ctx,
            requestCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    /** 封面缩略图：最长边不超过 512px（通知 / 锁屏不需要原图）；失败返回 null（只是没有封面）。 */
    private fun loadArtwork(path: String?): Bitmap? {
        if (path.isNullOrEmpty()) {
            return null
        }
        return try {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(path, bounds)
            var sample = 1
            val maxSide = 512
            while (bounds.outWidth / (sample * 2) >= maxSide || bounds.outHeight / (sample * 2) >= maxSide) {
                sample *= 2
            }
            val options = BitmapFactory.Options().apply { inSampleSize = sample }
            BitmapFactory.decodeFile(path, options)
        } catch (t: Throwable) {
            Log.w(TAG, "读取封面失败：$path", t)
            null
        }
    }

    // ── Kotlin → Rust ──────────────────────────────────────────────────────

    private fun dispatchCommand(command: Int, value: Long) {
        try {
            nativeOnMediaCommand(command, value)
        } catch (ignored: Throwable) {
            // 原生库未加载 / 已卸载：忽略，系统媒体按钮不会让应用崩掉。
        }
    }

    private external fun nativeOnMediaCommand(command: Int, value: Long)
}

/**
 * 媒体前台服务：只负责把 MediaStyle 通知挂成前台通知（保活后台音乐），并把通知按钮
 * 的动作转发给 [MediaPlaybackSession]。真正的解码 / 播放都在 Rust 侧，这里不持有播放器。
 *
 * Manifest 里声明 `android:foregroundServiceType="mediaPlayback"`、`exported="false"`。
 */
class MediaPlaybackService : Service() {
    companion object {
        const val ACTION_SHOW = "com.catmoecircle.tdeeeg.action.MEDIA_SHOW"
        const val ACTION_PLAY = "com.catmoecircle.tdeeeg.action.MEDIA_PLAY"
        const val ACTION_PAUSE = "com.catmoecircle.tdeeeg.action.MEDIA_PAUSE"
        const val ACTION_TOGGLE = "com.catmoecircle.tdeeeg.action.MEDIA_TOGGLE"
        const val ACTION_NEXT = "com.catmoecircle.tdeeeg.action.MEDIA_NEXT"
        const val ACTION_PREVIOUS = "com.catmoecircle.tdeeeg.action.MEDIA_PREVIOUS"
        const val ACTION_STOP = "com.catmoecircle.tdeeeg.action.MEDIA_STOP"
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (val action = intent?.action) {
            ACTION_SHOW -> MediaPlaybackSession.startForeground(this)
            null -> Unit
            else -> MediaPlaybackSession.handleServiceAction(action)
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        MediaPlaybackSession.onServiceDestroyed()
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}