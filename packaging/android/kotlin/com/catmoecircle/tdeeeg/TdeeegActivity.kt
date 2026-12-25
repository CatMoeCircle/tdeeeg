package com.catmoecircle.tdeeeg

import android.Manifest
import android.app.NativeActivity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Looper
import android.provider.OpenableColumns
import android.provider.MediaStore
import android.view.Gravity
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.webkit.MimeTypeMap
import android.window.OnBackInvokedDispatcher
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.lang.ref.WeakReference
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/** 旧系统（API 26–28）等运行时存储权限期间暂存的另存为请求。 */
private data class PendingSave(val sourcePath: String, val displayName: String)

/** 另存为失败码（经 nativeOnSaveToDownloadsResult 回传 Rust，由 Rust 映射文案）。 */
private class SaveFailed(val code: String) : Exception(code)

/**
 * NativeActivity 子类：
 * 1. 接管系统返回键（窄窗单栏逐级返回，根页面退到后台，见 `nativeBackPressed`）；
 * 2. 让窗口 edge-to-edge：状态栏 / 导航栏透明（去掉系统对比度灰罩），Rust 侧把应用背景
 *    一直画到屏幕边缘，只在交互内容上避让安全区；
 * 3. 把系统栏 / 刘海 / 输入法 inset（物理像素）经 JNI 报给 Rust——winit 0.30 不转发
 *    InsetsChanged，也不处理 IME inset，不自己报的话标题栏会顶到状态栏下面、输入法
 *    弹起时输入条会被键盘盖住（Android 15 强制 edge-to-edge 后 adjustResize 不再生效）。
 * 4. 提供系统栏图标明暗切换（媒体查看器等全屏深色浮层里状态栏图标切白）。
 *
 * 注意：libtdeeeg.so 由 `TdeeegApp.onCreate` 用应用类加载器预先 `System.loadLibrary`
 * 加载，因此这里第一次回调时 native 方法已经可以解析（否则会 UnsatisfiedLinkError）。
 *
 * Rust 侧符号：
 * - `Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeBackPressed`（返回 true = App 已消费，
 *   根页面由 Rust 调 `moveToBack` 把任务移到后台）
 * - `Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeSetInsets`（left/top/right/bottom/imeBottom，物理像素）
 * - `Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeSetStableTop`（不受状态栏显隐影响的稳定 top，物理像素）
 */
class TdeeegActivity : NativeActivity() {
    /** 1×1 透明输入法桥：作为 IME 的 InputConnection 编辑目标（见 ImeBridge.kt）。 */
    private var imeBridge: ImeBridgeView? = null

    /** 当前期望的顶部状态栏可见性（true = 显示）：Rust 只在期望值变化时改它。 */
    @Volatile
    private var statusBarVisible: Boolean = true

    /** 本次视频查看期间是否点过旋转按钮（改过 requestedOrientation）。 */
    @Volatile
    private var viewerOrientationOverridden: Boolean = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        current = WeakReference(this)
        installImeBridge()
        applyEdgeToEdge()
        registerPredictiveBack()
        window.decorView.setOnApplyWindowInsetsListener { _, insets ->
            val left: Int
            val top: Int
            val right: Int
            val bottom: Int
            val imeBottom: Int
            val stableTop: Int
            if (Build.VERSION.SDK_INT >= 30) {
                val bars = insets.getInsets(
                    WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout(),
                )
                left = bars.left
                top = bars.top
                right = bars.right
                bottom = bars.bottom
                imeBottom = insets.getInsets(WindowInsets.Type.ime()).bottom
                // 忽略可见性的稳定 top：视频查看器隐藏状态栏（实时 top 变 0）时，
                // 信息卡仍按状态栏高度避让，避免唤出控制层时先顶到最上再被状态栏顶下去。
                stableTop = insets.getInsetsIgnoringVisibility(
                    WindowInsets.Type.statusBars() or WindowInsets.Type.displayCutout(),
                ).top.coerceAtLeast(0)
            } else {
                @Suppress("DEPRECATION")
                val l = insets.systemWindowInsetLeft
                @Suppress("DEPRECATION")
                val t = insets.systemWindowInsetTop
                @Suppress("DEPRECATION")
                val r = insets.systemWindowInsetRight
                @Suppress("DEPRECATION")
                val b = insets.systemWindowInsetBottom
                // 旧版没有忽略可见性的完整 API：stableInsetTop 即不受系统栏显隐影响的顶部 inset。
                @Suppress("DEPRECATION")
                val stable = insets.stableInsetTop.coerceAtLeast(0)
                // API 30 以下输入法高度并进 systemWindowInsetBottom；stableInsetBottom 是
                // 导航栏 / 手势条高度，剩下的部分就是输入法高度。
                val nav = insets.stableInsetBottom.coerceAtLeast(0)
                left = l
                top = t
                right = r
                bottom = minOf(b, nav)
                stableTop = stable
                // b 含输入法时是从屏幕底边算起的总高度（覆盖导航栏）；Rust 侧会再和
                // bottom 取最大值，这里直接报 b 即可。
                imeBottom = if (b > nav) b else 0
            }
            nativeSetInsets(left, top, right, bottom, imeBottom)
            nativeSetStableTop(stableTop)
            insets
        }
        window.decorView.requestApplyInsets()
    }

    /**
     * 系统文件选择器（ACTION_OPEN_DOCUMENT）返回：把选中的 Markdown 复制到 cacheDir 暂存，
     * 再通过 nativeOnSkillFilesPicked 把暂存路径交给 Rust（由 Rust 统一校验并导入技能目录）。
     */
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQUEST_PICK_FILES) {
            handlePickedFiles(resultCode, data)
            return
        }
        if (requestCode != REQUEST_PICK_SKILLS) return
        if (resultCode != RESULT_OK || data == null) {
            nativeOnSkillFilesPicked("[]", 0, "")
            return
        }
        val uris = ArrayList<Uri>()
        val clip = data.clipData
        if (clip != null) {
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i)?.uri?.let { uris.add(it) }
            }
        } else {
            data.data?.let { uris.add(it) }
        }
        val appContext = applicationContext
        Thread {
            var skipped = 0
            var error = ""
            val paths = JSONArray()
            try {
                val cache = File(appContext.cacheDir, "skill_import")
                deleteTree(cache)
                if (uris.isNotEmpty() && !cache.exists() && !cache.mkdirs()) {
                    error = "mkdir_failed"
                } else {
                    for ((index, uri) in uris.withIndex()) {
                        val name = displayName(appContext, uri)
                        if (name == null || !name.lowercase().endsWith(".md")) {
                            skipped++
                            continue
                        }
                        val safeName = File(name).name
                        if (!safeName.lowercase().endsWith(".md")) {
                            skipped++
                            continue
                        }
                        val bytes = try {
                            appContext.contentResolver.openInputStream(uri)?.use { input ->
                                input.readBytes()
                            }
                        } catch (t: Throwable) {
                            android.util.Log.w("TdeeegActivity", "read skill file failed: $uri", t)
                            null
                        }
                        if (bytes == null || bytes.size == 0 || bytes.size > MAX_SKILL_FILE_BYTES) {
                            skipped++
                            continue
                        }
                        try {
                            val dir = File(cache, "skill-$index")
                            if (!dir.mkdirs()) {
                                skipped++
                                continue
                            }
                            val dest = File(dir, safeName)
                            FileOutputStream(dest).use { it.write(bytes) }
                            paths.put(dest.absolutePath)
                        } catch (t: Throwable) {
                            android.util.Log.w("TdeeegActivity", "stage skill file failed", t)
                            skipped++
                        }
                    }
                }
            } catch (t: Throwable) {
                android.util.Log.w("TdeeegActivity", "prepare skill import failed", t)
                error = "read_failed"
            }
            try {
                nativeOnSkillFilesPicked(paths.toString(), skipped, error)
            } catch (t: Throwable) {
                android.util.Log.w("TdeeegActivity", "notify skill pick failed", t)
            }
        }.start()
    }

    /**
     * 通用文件选择（SAF）返回：把选中的 content:// URI 逐个复制到 cacheDir 下的独立批次目录，
     * 再通过 nativeOnFilesPicked 把暂存路径交给 Rust（附件 / 头像 / 壁纸 / AI 图片共用）。
     * 复制在后台线程执行，大文件不会卡住 UI 线程。
     */
    private fun handlePickedFiles(resultCode: Int, data: Intent?) {
        if (resultCode != RESULT_OK || data == null) {
            notifyFilesPicked("[]", 0, "")
            return
        }
        val uris = ArrayList<Uri>()
        val clip = data.clipData
        if (clip != null) {
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i)?.uri?.let { uris.add(it) }
            }
        } else {
            data.data?.let { uris.add(it) }
        }
        if (uris.isEmpty()) {
            notifyFilesPicked("[]", 0, "")
            return
        }
        val appContext = applicationContext
        Thread {
            var failed = 0
            var error = ""
            val paths = JSONArray()
            try {
                val batch = File(
                    File(appContext.cacheDir, "picked_files"),
                    "batch-${System.currentTimeMillis()}-${pickBatchCounter.incrementAndGet()}",
                )
                if (!batch.exists() && !batch.mkdirs()) {
                    error = "mkdir_failed"
                } else {
                    for ((index, uri) in uris.withIndex()) {
                        try {
                            val name = pickedFileName(appContext, uri)
                            val dir = File(batch, "item-$index")
                            if (!dir.exists() && !dir.mkdirs()) {
                                failed++
                                continue
                            }
                            val dest = File(dir, name)
                            val input = appContext.contentResolver.openInputStream(uri)
                            if (input == null) {
                                failed++
                                continue
                            }
                            input.use { source ->
                                FileOutputStream(dest).use { output ->
                                    source.copyTo(output, 64 * 1024)
                                }
                            }
                            if (dest.length() <= 0L) {
                                dest.delete()
                                failed++
                                continue
                            }
                            paths.put(dest.absolutePath)
                        } catch (t: Throwable) {
                            android.util.Log.w("TdeeegActivity", "copy picked file failed: $uri", t)
                            failed++
                        }
                    }
                    if (paths.length() == 0 && failed > 0) error = "read_failed"
                }
            } catch (t: Throwable) {
                android.util.Log.w("TdeeegActivity", "prepare picked files failed", t)
                error = "read_failed"
            }
            notifyFilesPicked(paths.toString(), failed, error)
        }.start()
    }

    /** 选中文件的落盘文件名：优先 provider 显示名；没有扩展名时按 MIME 类型补一个。 */
    private fun pickedFileName(context: Context, uri: Uri): String {
        var name = displayName(context, uri) ?: "file"
        name = File(name).name
        if (name.isEmpty() || name == "." || name == "..") name = "file"
        if (!name.contains('.')) {
            val mime = try {
                context.contentResolver.getType(uri)
            } catch (_: Throwable) {
                null
            }
            val ext = mime?.let { MimeTypeMap.getSingleton().getExtensionFromMimeType(it) }
            if (!ext.isNullOrEmpty()) name = "$name.$ext"
        }
        return name
    }

    /** SAF 文档的显示名；查询失败时退回 URI 最后一段。 */
    private fun displayName(context: Context, uri: Uri): String? {
        try {
            context.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val column = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (column >= 0) {
                        val value = cursor.getString(column)
                        if (!value.isNullOrBlank()) return value
                    }
                }
            }
        } catch (t: Throwable) {
            android.util.Log.w("TdeeegActivity", "query display name failed: $uri", t)
        }
        return uri.lastPathSegment?.substringAfterLast('/')
    }

    private fun deleteTree(file: File) {
        try {
            if (file.isDirectory) {
                file.listFiles()?.forEach { child -> deleteTree(child) }
            }
            file.delete()
        } catch (_: Throwable) {
            // 缓存清理失败不影响本次选择。
        }
    }

    /**
     * 把输入法桥挂到窗口 View 树里。它不参与触摸（只有 1×1 像素、透明、不可点击），
     * 只在 Rust 侧有 TextEdit 聚焦时由 showSoftKeyboard 请求焦点，让系统输入法把
     * InputConnection 连到它身上，而不是只给 NativeActivity 发原生 KeyEvent。
     */
    private fun installImeBridge() {
        try {
            val bridge = ImeBridgeView(this)
            val content = (findViewById<View>(android.R.id.content) as? ViewGroup)
                ?: (window.decorView as? ViewGroup)
            if (content == null) {
                android.util.Log.w("TdeeegActivity", "no view group for IME bridge")
                return
            }
            content.addView(bridge, ViewGroup.LayoutParams(1, 1))
            imeBridge = bridge
        } catch (t: Throwable) {
            android.util.Log.w("TdeeegActivity", "install IME bridge failed", t)
        }
    }

    /** 铺满到状态栏 / 导航栏后面，并让系统栏真正透明。 */
    @Suppress("DEPRECATION")
    private fun applyEdgeToEdge() {
        val w = window
        if (Build.VERSION.SDK_INT >= 30) {
            w.setDecorFitsSystemWindows(false)
        } else {
            w.decorView.systemUiVisibility = w.decorView.systemUiVisibility or
                View.SYSTEM_UI_FLAG_LAYOUT_STABLE or
                View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or
                View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
        }
        w.statusBarColor = Color.TRANSPARENT
        w.navigationBarColor = Color.TRANSPARENT
        if (Build.VERSION.SDK_INT >= 29) {
            // Android 10+ 手势导航默认给导航栏垫一层对比度灰罩，关掉才是真透明。
            w.isStatusBarContrastEnforced = false
            w.isNavigationBarContrastEnforced = false
        }
        if (Build.VERSION.SDK_INT >= 28) {
            val lp = w.attributes
            lp.layoutInDisplayCutoutMode =
                if (Build.VERSION.SDK_INT >= 30) {
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                } else {
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
                }
            w.attributes = lp
        }
    }

    override fun onResume() {
        super.onResume()
        current = WeakReference(this)
        // 从后台 / 分屏回来时系统栏可能被系统重置：先重施期望的显隐；inset 也可能变了
        //（导航方式、挖孔方向、输入法状态），再重报一次（applyStatusBarVisible 内也会 request）。
        applyStatusBarVisible(statusBarVisible)
        window.decorView.requestApplyInsets()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        // 部分系统在失焦 / 回前台时会把系统栏恢复成默认显示：重新施加当前期望状态，
        // 否则视频查看器隐藏控制 UI 后状态栏会自己冒出来。
        if (hasFocus) {
            applyStatusBarVisible(statusBarVisible)
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        // 旋转 / 折叠屏切换后重施状态栏期望显隐并请求重新上报 inset：新方向的稳定 top 与
        // 实时 system inset 都要重新算，信息卡 / 控制条不能沿用旧方向的值。
        applyStatusBarVisible(statusBarVisible)
        window.decorView.requestApplyInsets()
    }

    override fun onDestroy() {
        imeBridge = null
        if (current?.get() === this) {
            current = null
        }
        super.onDestroy()
    }

    @Suppress("DEPRECATION")
    private fun applyBarAppearance(dark: Boolean) {
        if (Build.VERSION.SDK_INT >= 30) {
            val controller = window.insetsController ?: return
            val mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or
                WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            // dark = 深色背景 → 去掉 LIGHT_* 外观（图标变白）；false = 浅色背景 → 深色图标。
            controller.setSystemBarsAppearance(if (dark) 0 else mask, mask)
        } else {
            val lightStatus = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR
            val lightNav = View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR
            var flags = window.decorView.systemUiVisibility
            flags = if (dark) {
                flags and lightStatus.inv() and lightNav.inv()
            } else {
                flags or lightStatus or lightNav
            }
            window.decorView.systemUiVisibility = flags
        }
    }

    /**
     * 应用顶部状态栏显隐：只动 statusBars，不碰导航栏 / 手势条。
     *
     * - API 30+：WindowInsetsController.show / hide(WindowInsets.Type.statusBars())；
     * - 旧版：SYSTEM_UI_FLAG_FULLSCREEN（保留 edge-to-edge 的 LAYOUT_* 标志）。
     *
     * 改完调用 requestApplyInsets：状态栏隐藏后 systemBars inset 的 top 变 0、显示后恢复，
     * Rust 侧 nativeSetInsets 才能跟着更新 chrome_rect 的避让。
     */
    @Suppress("DEPRECATION")
    private fun applyStatusBarVisible(visible: Boolean) {
        statusBarVisible = visible
        if (Build.VERSION.SDK_INT >= 30) {
            val controller = window.insetsController
            if (controller != null) {
                if (visible) {
                    controller.show(WindowInsets.Type.statusBars())
                } else {
                    controller.hide(WindowInsets.Type.statusBars())
                }
            }
        } else {
            val flags = window.decorView.systemUiVisibility
            window.decorView.systemUiVisibility = if (visible) {
                flags and View.SYSTEM_UI_FLAG_FULLSCREEN.inv()
            } else {
                flags or View.SYSTEM_UI_FLAG_FULLSCREEN
            }
        }
        window.decorView.requestApplyInsets()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == REQUEST_POST_NOTIFICATIONS) {
            // 授权框关闭后立即按最新权限重发媒体通知（不必等下一次进度更新）。
            MediaPlaybackSession.refreshNotification()
        }
        if (requestCode == REQUEST_SAVE_DOWNLOADS) {
            val pending = pendingSave
            pendingSave = null
            if (pending != null) {
                val granted = grantResults.isNotEmpty() &&
                    grantResults[0] == PackageManager.PERMISSION_GRANTED
                if (granted) {
                    startSaveToDownloads(this, pending.sourcePath, pending.displayName)
                } else {
                    notifySaveResult(saveErrorJson("permission_denied"))
                }
            }
        }
    }

    /**
     * Android 13+ 的预测性返回（Android 15 / targetSdk 35 默认启用）：系统调用
     * OnBackInvokedCallback，**不会**再走 onBackPressed()。这里注册同一套消费逻辑；
     * 低版本 / 未启用预测性返回的设备仍由 onBackPressed() 路径接管。
     */
    private fun registerPredictiveBack() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
            ) {
                // 只把请求交给 Rust：有可返回层级时 Rust 下一帧逐级关闭；根页面时由 Rust
                // 调 moveToBack 把任务移到后台（不结束 Activity / 进程，保留页面状态）。
                nativeBackPressed()
            }
        }
    }

    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override fun onBackPressed() {
        // 同预测性返回：逐级返回 / 根页面退到后台统一由 Rust 处理。
        nativeBackPressed()
    }

    private external fun nativeBackPressed(): Boolean

    /** HDR 视频独立 SurfaceView 的 Surface 生命周期 → Rust（surfaceCreated 给 Surface，销毁给 null）。 */
    private external fun nativeOnHdrSurface(surface: Surface?)

    private external fun nativeSetInsets(
        left: Int,
        top: Int,
        right: Int,
        bottom: Int,
        imeBottom: Int,
    )

    private external fun nativeSetStableTop(top: Int)

    private external fun nativeOnSkillFilesPicked(paths: String, skipped: Int, error: String?)

    /** 另存为结果（JSON）：成功 {"path":"..."}，失败 {"error":"..."}。 */
    private external fun nativeOnSaveToDownloadsResult(resultJson: String)

    /** 通用文件选择结果：paths 是 cacheDir 暂存文件路径的 JSON 数组，error 为空表示正常。 */
    private external fun nativeOnFilesPicked(paths: String, failed: Int, error: String?)

    /** 把文件选择结果交给 Rust（后台复制线程末尾调用）。 */
    private fun notifyFilesPicked(paths: String, failed: Int, error: String) {
        try {
            nativeOnFilesPicked(paths, failed, error)
        } catch (t: Throwable) {
            android.util.Log.w("TdeeegActivity", "notify picked files failed", t)
        }
    }

    /** 把另存为结果交给 Rust：后台复制线程 / 权限回调都会调用。 */
    private fun notifySaveResult(resultJson: String) {
        try {
            nativeOnSaveToDownloadsResult(resultJson)
        } catch (t: Throwable) {
            android.util.Log.w("TdeeegActivity", "notify save result failed", t)
        }
    }

    companion object {
        private const val REQUEST_POST_NOTIFICATIONS = 0x4e4f
        private const val REQUEST_PICK_SKILLS = 0x534b
        private const val REQUEST_PICK_FILES = 0x5046
        private const val REQUEST_SAVE_DOWNLOADS = 0x5344
        private const val MAX_SKILL_FILE_BYTES = 1024 * 1024
        /// 所有另存 / 保存到下载都落在这个公共 Downloads 子目录里。
        private const val DOWNLOAD_FOLDER = "tdeeeg"
        private val pickBatchCounter = AtomicInteger(0)

        /** 旧系统等存储权限期间挂起的另存为请求；授权结果回来后继续复制。 */
        @Volatile
        private var pendingSave: PendingSave? = null

        /**
         * 当前存活的 TdeeegActivity。`internal` 仅供同 APK 的 MiniAppSheet.launch 取
         * startActivity 的宿主 Activity；主线程写入、`@Volatile` 保证 Rust 原生线程 / 其它
         * 线程读取可见性。生命周期语义不变（onCreate 设置、onDestroy 清空）。
         */
        @Volatile
        internal var current: WeakReference<TdeeegActivity>? = null

        /**
         * 把 MiniAppSheet 的 Class 交给 Rust JNI 缓存。原生线程默认 FindClass 走系统类加载器
         * 找不到 APK 类，经已缓存的 TdeeegActivity Class 调这里拿到应用类加载器加载的 Class。
         */
        @JvmStatic
        fun miniAppHost(): Class<*> = MiniAppSheet::class.java

        /** HDR 视频专用独立原生 SurfaceView（不占主窗口 glow 交换链）。 */
        private var hdrSurfaceView: SurfaceView? = null
        @Volatile
        private var hdrSurfaceLive: Boolean = false

        /**
         * 创建 / 显示 / 移动 HDR 视频 SurfaceView（物理像素坐标，屏幕左上为原点）。
         * 首次调用在 Android 主线程创建 SurfaceView 并等待 surfaceCreated 把
         * ANativeWindow 交给 Rust（最多 1.5s）；已有存活 Surface 时只更新布局。
         */
        @JvmStatic
        fun showHdrSurface(left: Int, top: Int, right: Int, bottom: Int): Boolean {
            val activity = current?.get() ?: return false
            val needWait = hdrSurfaceView == null || !hdrSurfaceLive
            val latch = CountDownLatch(1)
            activity.runOnUiThread {
                try {
                    if (activity.isFinishing || activity.isDestroyed) {
                        latch.countDown()
                        return@runOnUiThread
                    }
                    var view = hdrSurfaceView
                    if (view == null) {
                        val created = SurfaceView(activity)
                        // 置于 NativeActivity 主窗口之上；控件由主窗口绘制，Rust 侧会把
                        // SurfaceView 收窄到不被控件遮挡的矩形（Android 不能任意区域挖洞）。
                        // NativeActivity 的主画面本身由框架的 SurfaceView 承载，额外添加的
                        // SurfaceView 默认会落在它上面；当前架构无法把视频放到 glow 控件
                        // 下面（控件与视频不在同一个可透明合成的 Java View 层）。保持置顶，
                        // Rust 侧用收窄矩形避开控制层。
                        created.setZOrderOnTop(true)
                        if (Build.VERSION.SDK_INT >= 35) {
                            // 告诉 SurfaceFlinger 画面需要约 4.93 倍 SDR 白（1000/203 nit）的
                            // HDR 余量；不设置时默认 desiredHdrSdrRatio=1，系统会把 HDR
                            // 交换链压回 SDR，真机看似有画面但面板根本没进 HDR 模式。
                            created.setDesiredHdrHeadroom(1000.0f / 203.0f)
                        }
                        created.isClickable = false
                        created.isFocusable = false
                        created.isFocusableInTouchMode = false
                        created.holder.addCallback(object : SurfaceHolder.Callback {
                            override fun surfaceCreated(holder: SurfaceHolder) {
                                hdrSurfaceLive = true
                                try {
                                    activity.nativeOnHdrSurface(holder.surface)
                                } catch (t: Throwable) {
                                    android.util.Log.w("TdeeegActivity", "notify HDR surface failed", t)
                                }
                                latch.countDown()
                            }

                            override fun surfaceChanged(
                                holder: SurfaceHolder,
                                format: Int,
                                width: Int,
                                height: Int,
                            ) {
                            }

                            override fun surfaceDestroyed(holder: SurfaceHolder) {
                                hdrSurfaceLive = false
                                try {
                                    activity.nativeOnHdrSurface(null)
                                } catch (t: Throwable) {
                                    android.util.Log.w("TdeeegActivity", "clear HDR surface failed", t)
                                }
                            }
                        })
                        hdrSurfaceView = created
                        view = created
                    }
                    val layoutParams = view.layoutParams as? FrameLayout.LayoutParams
                        ?: FrameLayout.LayoutParams(1, 1)
                    layoutParams.width = (right - left).coerceAtLeast(1)
                    layoutParams.height = (bottom - top).coerceAtLeast(1)
                    layoutParams.gravity = Gravity.TOP or Gravity.START
                    layoutParams.setMargins(left, top, 0, 0)
                    if (view.parent == null) {
                        activity.addContentView(view, layoutParams)
                    } else {
                        view.layoutParams = layoutParams
                    }
                    view.visibility = View.VISIBLE
                    if (Build.VERSION.SDK_INT >= 35) {
                        // 每次重新显示都要恢复 HDR 余量（隐藏时已经降回 1.0）。
                        view.setDesiredHdrHeadroom(1000.0f / 203.0f)
                    }
                    if (hdrSurfaceLive) {
                        latch.countDown()
                    }
                } catch (t: Throwable) {
                    android.util.Log.w("TdeeegActivity", "show HDR surface failed", t)
                    latch.countDown()
                }
            }
            if (needWait) {
                try {
                    latch.await(1500, TimeUnit.MILLISECONDS)
                } catch (_: InterruptedException) {
                    Thread.currentThread().interrupt()
                }
            }
            return hdrSurfaceLive
        }

        /** 隐藏：移到屏幕外并缩到 1×1，保持 View 可见以保留 Surface / wgpu 交换链。 */
        @JvmStatic
        fun hideHdrSurface(): Boolean {
            val activity = current?.get() ?: return false
            activity.runOnUiThread {
                val view = hdrSurfaceView ?: return@runOnUiThread
                val layoutParams = view.layoutParams as? FrameLayout.LayoutParams ?: return@runOnUiThread
                if (Build.VERSION.SDK_INT >= 35) {
                    // 隐藏 HDR 视频时撤销余量请求；否则这个 SurfaceView 即使被移到屏幕外，
                    // 仍会让显示设备停留在 HDR 模式，普通 SDR 界面也会被拉着走 HDR 映射。
                    view.setDesiredHdrHeadroom(1.0f)
                }
                layoutParams.width = 1
                layoutParams.height = 1
                layoutParams.gravity = Gravity.TOP or Gravity.START
                layoutParams.setMargins(-10000, -10000, 0, 0)
                view.layoutParams = layoutParams
            }
            return true
        }

        /**
         * Android 13+ 播放音乐前申请通知权限（媒体会话通知在部分 OEM 上仍会被通知权限拦住）。
         * 返回 true 表示当前有 Activity 可弹系统授权框（是否真的需要授权由调用方检查）。
         */
        @JvmStatic
        fun requestMediaNotificationPermission(): Boolean {
            val activity = current?.get() ?: return false
            activity.runOnUiThread {
                try {
                    if (!activity.isFinishing && !activity.isDestroyed &&
                        Build.VERSION.SDK_INT >= 33 &&
                        activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
                        PackageManager.PERMISSION_GRANTED
                    ) {
                        activity.requestPermissions(
                            arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                            REQUEST_POST_NOTIFICATIONS,
                        )
                    }
                } catch (t: Throwable) {
                    android.util.Log.w("TdeeegActivity", "request notification permission failed", t)
                }
            }
            return true
        }

        /**
         * 根页面返回：把任务整体移到后台（不结束 Activity，不退出进程）。
         *
         * 走 OnBackInvokedCallback / winit BrowserBack 的返回在根页面最终都到这里。
         * Activity 保持存活，系统随后回调 onStop → TdeeegApp 通知 Rust 进入后台
         * （视频暂停、音乐交给前台服务），再次回到前台时保留原页面状态。
         */
        @JvmStatic
        fun moveToBack(): Boolean {
            val activity = current?.get() ?: return false
            if (activity.isFinishing || activity.isDestroyed) return false
            var moved = false
            val move = Runnable {
                try {
                    moved = activity.moveTaskToBack(true)
                } catch (_: Throwable) {
                    moved = false
                }
            }
            if (Looper.myLooper() == Looper.getMainLooper()) {
                move.run()
            } else {
                // Rust 线程调用：等主线程真正执行过 moveTaskToBack 再返回（最多 200ms）。
                val done = CountDownLatch(1)
                activity.runOnUiThread {
                    try {
                        move.run()
                    } finally {
                        done.countDown()
                    }
                }
                try {
                    done.await(200, TimeUnit.MILLISECONDS)
                } catch (_: InterruptedException) {
                    Thread.currentThread().interrupt()
                }
            }
            return moved
        }

        /** 拉起系统文件选择器选择技能 Markdown（可多选）；结果由 nativeOnSkillFilesPicked 回传。 */
        @JvmStatic
        fun pickSkillFiles(): Boolean {
            val activity = current?.get() ?: return false
            activity.runOnUiThread {
                try {
                    if (activity.isFinishing || activity.isDestroyed) {
                        activity.nativeOnSkillFilesPicked("[]", 0, "no_activity")
                        return@runOnUiThread
                    }
                    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                        addCategory(Intent.CATEGORY_OPENABLE)
                        type = "*/*"
                        putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                    }
                    activity.startActivityForResult(intent, REQUEST_PICK_SKILLS)
                } catch (t: Throwable) {
                    android.util.Log.w("TdeeegActivity", "pick skill files failed", t)
                    activity.nativeOnSkillFilesPicked("[]", 0, "launch_failed")
                }
            }
            return true
        }

        /**
         * 拉起系统文档选择器（SAF）选任意类型的文件；specJson 是 JSON：
         * mimeTypes 为 MIME 类型数组（如 image、video 通配），allowMultiple 为是否多选。
         * 结果由 nativeOnFilesPicked 回传 Rust；返回 true 表示已启动（或正在异步回传失败）。
         */
        @JvmStatic
        fun pickFiles(specJson: String): Boolean {
            val activity = current?.get() ?: return false
            activity.runOnUiThread {
                try {
                    if (activity.isFinishing || activity.isDestroyed) {
                        activity.notifyFilesPicked("[]", 0, "no_activity")
                        return@runOnUiThread
                    }
                    val spec = try {
                        JSONObject(specJson)
                    } catch (_: Throwable) {
                        JSONObject()
                    }
                    val allowMultiple = spec.optBoolean("allowMultiple", false)
                    val mimeList = ArrayList<String>()
                    val array = spec.optJSONArray("mimeTypes")
                    if (array != null) {
                        for (i in 0 until array.length()) {
                            val mime = array.optString(i)
                            if (!mime.isNullOrBlank()) mimeList.add(mime)
                        }
                    }
                    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                        addCategory(Intent.CATEGORY_OPENABLE)
                        if (allowMultiple) putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                        if (mimeList.isEmpty() || mimeList.contains("*/*")) {
                            type = "*/*"
                        } else if (mimeList.size == 1) {
                            type = mimeList[0]
                        } else {
                            type = "*/*"
                            putExtra(Intent.EXTRA_MIME_TYPES, mimeList.toTypedArray())
                        }
                    }
                    activity.startActivityForResult(intent, REQUEST_PICK_FILES)
                } catch (t: Throwable) {
                    android.util.Log.w("TdeeegActivity", "pick files failed", t)
                    activity.notifyFilesPicked("[]", 0, "launch_failed")
                }
            }
            return true
        }

        /**
         * 另存为：把应用内已下载的文件复制到公共下载目录，结果经
         * nativeOnSaveToDownloadsResult 回传 Rust。返回 true 表示已启动（或正在申请旧系统
         * 所需的存储权限）；false 表示当前没有可用窗口。复制在后台线程完成，不阻塞 UI。
         */
        @JvmStatic
        fun saveToDownloads(sourcePath: String, displayName: String): Boolean {
            val activity = current?.get() ?: return false
            if (Build.VERSION.SDK_INT < 29 &&
                activity.checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) !=
                PackageManager.PERMISSION_GRANTED
            ) {
                pendingSave = PendingSave(sourcePath, displayName)
                activity.runOnUiThread {
                    try {
                        if (activity.isFinishing || activity.isDestroyed) {
                            pendingSave = null
                            activity.notifySaveResult(saveErrorJson("no_activity"))
                        } else {
                            activity.requestPermissions(
                                arrayOf(Manifest.permission.WRITE_EXTERNAL_STORAGE),
                                REQUEST_SAVE_DOWNLOADS,
                            )
                        }
                    } catch (t: Throwable) {
                        pendingSave = null
                        android.util.Log.w("TdeeegActivity", "request save permission failed", t)
                        activity.notifySaveResult(saveErrorJson("permission_denied"))
                    }
                }
                return true
            }
            startSaveToDownloads(activity, sourcePath, displayName)
            return true
        }

        /** 后台线程执行实际复制；完成后回传 Rust（成功带真实路径，失败带错误码）。 */
        private fun startSaveToDownloads(
            activity: TdeeegActivity,
            sourcePath: String,
            displayName: String,
        ) {
            val context = activity.applicationContext
            Thread {
                val result = try {
                    saveSuccessJson(copyToDownloads(context, File(sourcePath), displayName))
                } catch (t: Throwable) {
                    android.util.Log.w("TdeeegActivity", "save to downloads failed", t)
                    saveErrorJson(if (t is SaveFailed) t.code else "write_failed")
                }
                activity.notifySaveResult(result)
            }.start()
        }

        private fun saveSuccessJson(path: String): String =
            JSONObject().put("path", path).toString()

        private fun saveErrorJson(code: String): String =
            JSONObject().put("error", code).toString()

        /**
         * 复制到公共下载目录：API 29+ 走 MediaStore（不需要存储权限，也不受分区存储限制）；
         * API 26–28 需要 WRITE_EXTERNAL_STORAGE，直接写公共 Downloads 目录并避开重名。
         */
        private fun copyToDownloads(context: Context, source: File, requestedName: String): String {
            if (!source.isFile) throw SaveFailed("source_missing")
            val displayName = sanitizeDisplayName(requestedName)
            if (Build.VERSION.SDK_INT >= 29) {
                return copyToMediaStore(context, source, displayName)
            }
            return copyToLegacyDownloads(source, displayName)
        }

        /** 公共下载目录里可用的文件名：去掉路径分隔符 / 非法字符，避免目录穿越。 */
        private fun sanitizeDisplayName(raw: String): String {
            val base = raw.substringAfterLast('/').substringAfterLast('\\')
            val builder = StringBuilder()
            for (ch in base) {
                val invalid = ch == '\u0000' || ch.code < 0x20 || ch in "\\/:*?\"<>|"
                builder.append(if (invalid) '_' else ch)
            }
            val cleaned = builder.toString().trim().trim('.')
            return if (cleaned.isEmpty()) "file" else cleaned.take(200)
        }

        private fun mimeTypeOf(displayName: String): String {
            val extension = displayName.substringAfterLast('.', "").lowercase()
            if (extension.isEmpty()) return "application/octet-stream"
            return MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
                ?: "application/octet-stream"
        }

        /** 公共 Downloads 下应用专属的保存目录（MediaStore 与旧版直写共用）。 */
        private fun downloadsDirectory(): File = File(
            Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
            DOWNLOAD_FOLDER,
        )

        @Suppress("DEPRECATION")
        private fun copyToMediaStore(context: Context, source: File, displayName: String): String {
            val resolver = context.contentResolver
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, displayName)
                put(MediaStore.MediaColumns.MIME_TYPE, mimeTypeOf(displayName))
                put(
                    MediaStore.MediaColumns.RELATIVE_PATH,
                    Environment.DIRECTORY_DOWNLOADS + "/" + DOWNLOAD_FOLDER + "/",
                )
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: throw SaveFailed("insert_failed")
            try {
                val output = resolver.openOutputStream(uri) ?: throw SaveFailed("open_output_failed")
                output.use { out ->
                    source.inputStream().use { input -> input.copyTo(out) }
                }
                val done = ContentValues().apply {
                    put(MediaStore.MediaColumns.IS_PENDING, 0)
                }
                resolver.update(uri, done, null, null)
                return querySavedPath(context, uri, displayName)
            } catch (t: Throwable) {
                try {
                    resolver.delete(uri, null, null)
                } catch (_: Throwable) {
                    // 清理失败的半成品不覆盖原始错误。
                }
                throw t
            }
        }

        /** 读回 MediaStore 实际落盘路径（重名时系统可能改名）；查询失败按下载目录拼回去。 */
        @Suppress("DEPRECATION")
        private fun querySavedPath(context: Context, uri: Uri, fallbackName: String): String {
            var dataPath: String? = null
            var actualName = fallbackName
            try {
                context.contentResolver.query(
                    uri,
                    arrayOf(MediaStore.MediaColumns.DATA, MediaStore.MediaColumns.DISPLAY_NAME),
                    null,
                    null,
                    null,
                )?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val dataIndex = cursor.getColumnIndex(MediaStore.MediaColumns.DATA)
                        if (dataIndex >= 0) {
                            val value = cursor.getString(dataIndex)
                            if (!value.isNullOrEmpty()) dataPath = value
                        }
                        val nameIndex = cursor.getColumnIndex(MediaStore.MediaColumns.DISPLAY_NAME)
                        if (nameIndex >= 0) {
                            val value = cursor.getString(nameIndex)
                            if (!value.isNullOrEmpty()) actualName = value
                        }
                    }
                }
            } catch (t: Throwable) {
                android.util.Log.w("TdeeegActivity", "query saved download path failed", t)
            }
            val found = dataPath
            if (found != null && found.isNotEmpty()) return found
            return File(downloadsDirectory(), actualName).absolutePath
        }

        @Suppress("DEPRECATION")
        private fun copyToLegacyDownloads(source: File, displayName: String): String {
            val dir = downloadsDirectory()
            if (!dir.exists() && !dir.mkdirs()) throw SaveFailed("mkdir_failed")
            val target = uniqueDownloadFile(dir, displayName)
            try {
                source.inputStream().use { input ->
                    FileOutputStream(target).use { output -> input.copyTo(output) }
                }
            } catch (t: Throwable) {
                try {
                    target.delete()
                } catch (_: Throwable) {
                    // 清理失败的半成品不覆盖原始错误。
                }
                throw t
            }
            return target.absolutePath
        }

        private fun uniqueDownloadFile(dir: File, displayName: String): File {
            var candidate = File(dir, displayName)
            if (!candidate.exists()) return candidate
            val dot = displayName.lastIndexOf('.')
            val stem = if (dot > 0) displayName.substring(0, dot) else displayName
            val extension = if (dot > 0) displayName.substring(dot) else ""
            var index = 1
            while (candidate.exists()) {
                candidate = File(dir, "$stem ($index)$extension")
                index++
            }
            return candidate
        }

        /**
         * 切换系统栏图标明暗：深色背景（深色主题 / 媒体查看器全屏浮层）用浅色图标。
         * Rust 侧只在状态变化时调一次（见 app_lifecycle::sync_system_bar_appearance）。
         */
        @JvmStatic
        fun setDarkSystemBars(dark: Boolean) {
            val activity = current?.get() ?: return
            activity.runOnUiThread { activity.applyBarAppearance(dark) }
        }

        /**
         * 显示 / 隐藏顶部状态栏（Android 视频查看器控制 UI 显隐联动）。
         * Rust 侧只在期望值变化时调一次（见 app_lifecycle::sync_video_viewer_status_bar）。
         */
        @JvmStatic
        fun setStatusBarVisible(visible: Boolean) {
            val activity = current?.get() ?: return
            activity.runOnUiThread { activity.applyStatusBarVisible(visible) }
        }

        /**
         * 视频查看器的旋转按钮：按当前方向在竖屏 ↔ 横屏（传感器横屏）之间切换。
         * 清单默认是 user 方向；这里只做本次查看期间的临时覆盖，
         * 退出查看器时由 restoreOrientation() 还原成 manifest 的 SCREEN_ORIENTATION_USER。
         */
        @JvmStatic
        fun toggleOrientation() {
            val activity = current?.get() ?: return
            activity.runOnUiThread {
                try {
                    if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                    val landscape = activity.resources.configuration.orientation ==
                        Configuration.ORIENTATION_LANDSCAPE
                    activity.requestedOrientation = if (landscape) {
                        ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
                    } else {
                        ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                    }
                    activity.viewerOrientationOverridden = true
                } catch (t: Throwable) {
                    android.util.Log.w("TdeeegActivity", "toggle orientation failed", t)
                }
            }
        }

        /** 退出视频查看器：恢复 manifest 的 user 方向（本次查看没旋转过就不动系统方向）。 */
        @JvmStatic
        fun restoreOrientation() {
            val activity = current?.get() ?: return
            activity.runOnUiThread {
                try {
                    if (!activity.viewerOrientationOverridden) return@runOnUiThread
                    activity.viewerOrientationOverridden = false
                    if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                    activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_USER
                } catch (t: Throwable) {
                    android.util.Log.w("TdeeegActivity", "restore orientation failed", t)
                }
            }
        }

        /**
         * 把文本写入系统剪贴板。egui-winit 的 Clipboard 在 Android 上没有系统后端，
         * Rust 的 output_hook 在帧尾调用这里。返回是否真的写入成功（调用线程不是
         * Android 主线程时切到主线程并等待结果，失败时 Rust 侧显示错误提示）。
         */
        @JvmStatic
        fun setClipboardText(text: String): Boolean {
            val activity = current?.get() ?: return false
            if (Looper.myLooper() == Looper.getMainLooper()) {
                return writeClipboardText(activity, text)
            }
            val done = CountDownLatch(1)
            val written = AtomicBoolean(false)
            try {
                activity.runOnUiThread {
                    try {
                        written.set(writeClipboardText(activity, text))
                    } finally {
                        done.countDown()
                    }
                }
            } catch (t: Throwable) {
                android.util.Log.w("TdeeegActivity", "post clipboard write failed", t)
                return false
            }
            return try {
                done.await(1500, TimeUnit.MILLISECONDS) && written.get()
            } catch (t: InterruptedException) {
                Thread.currentThread().interrupt()
                false
            }
        }

        private fun writeClipboardText(activity: TdeeegActivity, text: String): Boolean {
            return try {
                if (activity.isFinishing || activity.isDestroyed) return false
                val clipboard = activity.getSystemService(Context.CLIPBOARD_SERVICE)
                    as? ClipboardManager ?: return false
                clipboard.setPrimaryClip(ClipData.newPlainText("tdeeeg", text))
                true
            } catch (t: Throwable) {
                android.util.Log.w("TdeeegActivity", "set clipboard text failed", t)
                false
            }
        }

        /**
         * 读取系统剪贴板纯文本，供输入框触控工具条粘贴。只读取当前前台 Activity；
         * Android 10+ 的后台读取限制不适用于这里（用户刚点了应用内粘贴按钮）。
         */
        @JvmStatic
        fun getClipboardText(): String {
            val activity = current?.get() ?: return ""
            return try {
                if (activity.isFinishing || activity.isDestroyed) return ""
                val clipboard = activity.getSystemService(Context.CLIPBOARD_SERVICE)
                    as? ClipboardManager ?: return ""
                val clip = clipboard.primaryClip ?: return ""
                if (clip.itemCount <= 0) return ""
                val item = clip.getItemAt(0)
                item.text?.toString()?.takeIf { it.isNotEmpty() }?.let { return it }
                val mime = clip.description.getMimeType(0)?.lowercase().orEmpty()
                if (mime.startsWith("text/") && !mime.startsWith("text/uri-list")) {
                    return item.coerceToText(activity)?.toString().orEmpty()
                }
                ""
            } catch (t: Throwable) {
                android.util.Log.w("TdeeegActivity", "get clipboard text failed", t)
                ""
            }
        }

        /**
         * 读取剪贴板里的图片 / 文件 URI，并复制到 cacheDir 后返回 JSON 路径数组。
         * Android 已经把图片剪贴板统一建模为 content:// URI；这里不把 URI 文本
         * 塞进输入框，也不要求调用线程一定是主线程。
         */
        @JvmStatic
        fun getClipboardFiles(): String {
            val activity = current?.get() ?: return "[]"
            return try {
                if (activity.isFinishing || activity.isDestroyed) return "[]"
                val clipboard = activity.getSystemService(Context.CLIPBOARD_SERVICE)
                    as? ClipboardManager ?: return "[]"
                val clip = clipboard.primaryClip ?: return "[]"
                if (clip.itemCount <= 0) return "[]"
                val uris = LinkedHashSet<Uri>()
                for (index in 0 until clip.itemCount) {
                    val item = clip.getItemAt(index)
                    item.uri?.let { uris.add(it) }
                    item.intent?.let { intent ->
                        intent.data?.let { uris.add(it) }
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                            intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                                ?.let { uris.add(it) }
                            intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                                ?.forEach { uris.add(it) }
                        }
                    }
                    if (item.uri == null) {
                        item.text?.toString()?.lineSequence()?.forEach { raw ->
                            val value = raw.trim()
                            if (value.startsWith("content://") || value.startsWith("file://")) {
                                runCatching { Uri.parse(value) }.getOrNull()?.let { uris.add(it) }
                            }
                        }
                    }
                }
                if (uris.isEmpty()) return "[]"
                val batch = File(
                    File(activity.cacheDir, "clipboard_paste"),
                    "batch-${System.currentTimeMillis()}-${pickBatchCounter.incrementAndGet()}",
                )
                if (!batch.exists() && !batch.mkdirs()) return "[]"
                val paths = JSONArray()
                for ((index, uri) in uris.withIndex()) {
                    try {
                        if (uri.scheme != "content" && uri.scheme != "file") continue
                        val name = activity.pickedFileName(activity, uri)
                        val dir = File(batch, "item-$index")
                        if (!dir.exists() && !dir.mkdirs()) continue
                        val dest = File(dir, name)
                        val input = activity.contentResolver.openInputStream(uri) ?: continue
                        input.use { source ->
                            FileOutputStream(dest).use { output ->
                                source.copyTo(output, 64 * 1024)
                            }
                        }
                        if (dest.length() > 0L) {
                            paths.put(dest.absolutePath)
                        } else {
                            dest.delete()
                        }
                    } catch (t: Throwable) {
                        android.util.Log.w("TdeeegActivity", "copy clipboard file failed: $uri", t)
                    }
                }
                paths.toString()
            } catch (t: Throwable) {
                android.util.Log.w("TdeeegActivity", "get clipboard files failed", t)
                "[]"
            }
        }

        /**
         * 主动把输入法叫出来（仅 Android）。
         *
         * egui-winit 只在 TextEdit 的「允许输入法」状态从 false 变成 true 时调一次
         * showSoftInput；键盘被系统返回键收起后输入框焦点还在，再点输入框不会发生
         * 状态变化，于是键盘再也弹不回来。输入条每次被点击都由 Rust 调这里重新请求。
         * 调用方式与 android-activity 的 show_soft_input 保持一致（同一套 decorView +
         * SHOW_IMPLICIT），不抢焦点、不改变输入连接。
         */
        @JvmStatic
        fun showSoftKeyboard() {
            val activity = current?.get() ?: return
            activity.runOnUiThread {
                try {
                    if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                    val imm = activity.getSystemService(Context.INPUT_METHOD_SERVICE)
                        as? InputMethodManager ?: return@runOnUiThread
                    val bridge = activity.imeBridge
                    if (bridge != null) {
                        // 必须让桥拿到焦点，输入法才会绑定到它的 InputConnection；
                        // 直接对 decorView 调 showSoftInput 只会得到原生 KeyEvent。
                        if (!bridge.isFocused) {
                            bridge.requestFocus()
                        }
                        imm.showSoftInput(bridge, InputMethodManager.SHOW_IMPLICIT)
                    } else {
                        val view = activity.window?.decorView ?: return@runOnUiThread
                        imm.showSoftInput(view, InputMethodManager.SHOW_IMPLICIT)
                    }
                } catch (t: Throwable) {
                    android.util.Log.w("TdeeegActivity", "show soft keyboard failed", t)
                }
            }
        }

        /**
         * 收起输入法并清掉输入法桥的焦点（Rust 侧 TextEdit 失焦时调用）。
         * 否则桥还拿着焦点，之后输入法会继续往已经不存在的编辑目标送文本。
         */
        @JvmStatic
        fun hideSoftKeyboard() {
            val activity = current?.get() ?: return
            activity.runOnUiThread {
                try {
                    if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                    val imm = activity.getSystemService(Context.INPUT_METHOD_SERVICE)
                        as? InputMethodManager ?: return@runOnUiThread
                    val bridge = activity.imeBridge
                    if (bridge != null) {
                        imm.hideSoftInputFromWindow(bridge.windowToken, 0)
                        if (bridge.isFocused) {
                            bridge.clearFocus()
                        }
                    } else {
                        val view = activity.window?.decorView ?: return@runOnUiThread
                        imm.hideSoftInputFromWindow(view.windowToken, 0)
                    }
                } catch (t: Throwable) {
                    android.util.Log.w("TdeeegActivity", "hide soft keyboard failed", t)
                }
            }
        }
    }
}
