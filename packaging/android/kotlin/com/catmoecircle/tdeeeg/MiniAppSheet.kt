package com.catmoecircle.tdeeeg

import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.ValueAnimator
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Insets
import android.graphics.Typeface
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.text.TextUtils
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
import android.view.animation.PathInterpolator
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import android.window.OnBackInvokedDispatcher
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt

/**
 * Mini App 宿主面板：从底部滑入、可折叠的 WebView 抽屉。
 *
 * 形态：圆角顶边、X（左）+ 标题（居中）+ 收起箭头 + 更多（右）；页面声明 MainButton /
 * SecondaryButton 时底部追加原生按钮栏（文案 / 颜色 / active / progress / 次按钮位置由
 * Rust 同步）。展开态整屏铺满（edge-to-edge，状态栏区域也由标题栏底色填满），收起态贴在
 * 屏幕底部并改为宿主 App 的主题色；顶部栏配色随 Rust 的 ChromeState 变化。
 *
 * 图标：
 * - 关闭 / 收起箭头 / 更多 / 重载 / 条款 / 举报全是 `res/drawable/ic_miniapp_*.xml`
 *   矢量（Lucide 24px 描边，2px 圆头，和主程序 egui 外壳同一套图标语言），不再用 Unicode
 *   字形画图标。
 * - 更多菜单是 Activity 内自绘的圆角浮层卡片（非系统 PopupMenu），图标 + 文案 + 点击态，
 *   带淡入 / 缩放动画；收起态下从折叠栏上方展开。
 *
 * 为什么是独立 Activity 而不是把 WebView 塞进 NativeActivity：
 * NativeActivity 的渲染面是 SurfaceView，View（WebView）与 SurfaceView 的层级 / 裁剪
 * 在 Android 上不可靠；独立 Activity 自带窗口与输入分发，稳定得多。
 *
 * 与 Rust 的契约（静态方法 / 静态 native 回调，不依赖实例引用）：
 *   Rust → Kotlin（类名 com/catmoecircle/tdeeeg/MiniAppSheet，全部 @JvmStatic）：
 *     launch(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V
 *        首次打开：经 TdeeegActivity.current 取宿主 Activity 后 startActivity（Intent extras：
 *        url / title / bot / session）；已有存活面板时复用并 applyLaunch。
 *     open(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V   仅作用于已存在面板（旧契约）
 *     eval(Ljava/lang/String;)V / navigate(Ljava/lang/String;)V / reload()V / close()V / isOpen()Z
 *     applyChrome(JLjava/lang/String;)Z
 *        同步标题 / close_confirmation / 底栏 main、secondary 按钮 / bottom_bar_color；
 *        新增 header_bg、header_fg（展开态标题栏）、app_header_bg、app_header_fg（收起态，
 *        跟随宿主 App 主题）、app_bg、app_fg、app_accent、dark、page_bg、bar_bg（JSON，颜色 #rrggbb）。
 *     confirmExternal(Ljava/lang/String;)Z
 *        在抽屉 Activity 里弹原生 AlertDialog，确认后 ACTION_VIEW 交系统浏览器
 *   Kotlin → Rust（companion object 的 private external fun；JNI 短名带 Companion）：
 *     onPageMessage(JLjava/lang/String;)V            页面消息（JS 桥 / tdeeeg-ipc / 页面脚本）
 *     onPageLoaded(JLjava/lang/String;Z)V            主框架加载完成（url, canGoBack）
 *     onPageFailed(JLjava/lang/String;)V             主框架加载失败（错误描述）
 *     onTitleChanged(JLjava/lang/String;)V           文档标题变化
 *     onNavigation(JLjava/lang/String;)V             菜单已知外链 → App 确认后打开
 *     onShouldNavigate(JLjava/lang/String;)Z         同步导航策略：true = 允许 WebView 继续加载
 *     onClosed(J)V                                   抽屉销毁（App 据此清理会话）
 *     onMainButtonPressed(J)V / onSecondaryButtonPressed(J)V   原生底栏按钮点击
 *     JNI 符号带伴生对象前缀与 `$` 转义 `_00024`，例如
 *       Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onPageMessage
 *     （`$` 在 JNI 短名里转义成 `_00024`）。
 *   Rust 取 MiniAppSheet Class 不走原生线程 FindClass（找不到 APK 应用类），而是经已缓存的
 *   TdeeegActivity Class 调 `TdeeegActivity.miniAppHost()`（应用类加载器返回 MiniAppSheet::class.java）。
 *
 * 页面 → 宿主：
 *  - 标准 Telegram WebApp SDK 走 `window.TelegramWebviewProxy.postEvent(eventType, eventData)`；
 *    这里用 `addJavascriptInterface(WebViewProxy(), "TelegramWebviewProxy")` 在文档创建前就提供
 *    JS 对象，不依赖注入时机，封装成 bridge.rs 的 ["eventType","eventData"] 线格式。
 *  - 兼容旧示例 / 自定义页面：`tdeeegNative.post(s)` 与 `window.ipc.postMessage` shim（IPC_SHIM）
 *    把原始线格式字符串转给 onPageMessage；`tdeeeg-ipc:` 自定义 scheme 也转成 onPageMessage。
 *  - 标准 SDK 不需要 Rust 的 BRIDGE_SCRIPT 注入（那段脚本的 window.ipc 路径在 Android 上由
 *    IPC_SHIM + 本 JS 接口承担）。
 * 宿主 → 页面走 evaluateJavascript（Rust 调 eval）。
 */
class MiniAppSheet : Activity() {

    private var session: Long = 0L

    private lateinit var root: FrameLayout
    private lateinit var sheet: LinearLayout
    private var sheetBackground: GradientDrawable? = null
    private var topSpacer: View? = null
    private var bottomSpacer: View? = null
    private var divider: View? = null
    private var web: WebView? = null
    private var bottomBar: LinearLayout? = null

    private lateinit var titleView: TextView
    private lateinit var closeButton: ImageView
    private lateinit var collapseButton: ImageView
    private lateinit var menuButton: ImageView

    private var headerHeightPx: Int = 0

    private var collapsed: Boolean = false
    private var dark: Boolean = false

    /** 页面声明 web_app_setup_closing_behavior(need_confirmation=true)：关闭前弹原生确认框。 */
    private var closeConfirmation: Boolean = false

    // ── 系统栏 / 输入法 inset（最近一次 WindowInsets 回报）────────────────
    private var insetLeft: Int = 0
    private var insetTop: Int = 0
    private var insetRight: Int = 0
    private var insetBottom: Int = 0
    private var imeBottom: Int = 0

    // ── 配色（Rust 的 applyChrome 同步；初始值按系统深浅色兜底）──────────
    private var appDark: Boolean = false
    /** 展开态标题栏：页面声明的 header 色或 Mini App 主题的 header 色。 */
    private var expandedHeaderBg: Int = 0xFFF5F5F5.toInt()
    private var expandedHeaderFg: Int = 0xFF000000.toInt()
    /** 收起态标题栏：宿主 App 自己的主题色（跟随 App 切换）。 */
    private var appHeaderBg: Int = 0xFFF5F5F5.toInt()
    private var appHeaderFg: Int = 0xFF000000.toInt()
    private var appBg: Int = 0xFFF5F5F5.toInt()
    private var appFg: Int = 0xFF000000.toInt()
    private var appAccent: Int = 0xFF2AABEE.toInt()
    private var pageBg: Int = 0xFFFFFFFF.toInt()
    private var barBg: Int = 0xFFF5F5F5.toInt()
    /** 当前正在绘制的标题栏色（收起 / 展开 / 收到新配色时用动画过渡）。 */
    private var currentHeaderBg: Int = 0xFFF5F5F5.toInt()
    private var currentHeaderFg: Int = 0xFF000000.toInt()
    private var currentBottomBarBg: Int = 0xFFF5F5F5.toInt()

    // ── 动画与浮层 ──────────────────────────────────────────────────────
    private var enterAnimator: ValueAnimator? = null
    private var heightAnimator: ValueAnimator? = null
    private var headerColorAnimator: ValueAnimator? = null
    private var hasEntered: Boolean = false
    private var menuOverlay: View? = null
    private var menuCard: View? = null

    companion object {
        private const val TAG = "MiniAppSheet"
        private const val EXTRA_URL = "url"
        private const val EXTRA_TITLE = "title"
        private const val EXTRA_BOT = "bot"
        private const val EXTRA_SESSION = "session"

        /** 与 Rust miniapp_app.rs::miniapp_android_viewport 对齐的 dp 常量（视口估算）。 */
        private const val HEADER_HEIGHT_DP = 56
        private const val BOTTOM_BUTTON_HEIGHT_DP = 48
        private const val BOTTOM_BAR_PAD_TOP_DP = 6
        private const val BOTTOM_BAR_PAD_BOTTOM_DP = 8
        private const val BOTTOM_BUTTON_GAP_DP = 6
        private const val BOTTOM_BAR_SIDE_DP = 12

        private const val SHEET_CORNER_DP = 24
        private const val MENU_WIDTH_DP = 272
        private const val MENU_ROW_HEIGHT_DP = 52
        private const val ICON_BUTTON_DP = 48
        private const val ICON_DP = 24

        private const val COLLAPSE_MS = 280L
        private const val ENTER_MS = 360L
        private const val HEADER_COLOR_MS = 220L
        private const val MENU_ENTER_MS = 190L

        private val LIGHT_HEADER_BG = 0xFFF5F5F5.toInt()
        private val LIGHT_TEXT = 0xFF000000.toInt()
        private val DARK_HEADER_BG = 0xFF26324A.toInt()
        private val DARK_BG = 0xFF1E293B.toInt()
        private val DARK_TEXT = 0xFFFFFFFF.toInt()
        private val BRAND_BLUE = 0xFF2AABEE.toInt()

        /** 注入页面的 IPC 垫片：把 ipc.postMessage 接到 tdeeegNative。 */
        private const val IPC_SHIM =
            "window.ipc=window.ipc||{postMessage:function(s){tdeeegNative.post(s);}};"

        /** 当前面板（同时只允许一个 Mini App）。@Volatile：主线程写、Rust 原生线程读。 */
        @Volatile
        private var current: MiniAppSheet? = null

        // ── Rust → Kotlin 入口（静态，Rust 侧 JNI 只需类名 + 签名）──────────

        /**
         * 首次打开 Mini App 抽屉：取 TdeeegActivity.current（宿主 Activity）后 startActivity。
         * 已有存活面板时复用现有 Activity 并 applyLaunch（防同进程叠两个抽屉）。
         */
        @JvmStatic
        fun launch(url: String?, title: String?, bot: String?, session: Long) {
            val host = TdeeegActivity.current?.get() ?: return
            host.runOnUiThread {
                try {
                    if (host.isFinishing || host.isDestroyed) return@runOnUiThread
                    val existing = current
                    if (existing != null && !existing.isFinishing && !existing.isDestroyed) {
                        existing.applyLaunch(url ?: "", title ?: "", bot ?: "", session)
                        return@runOnUiThread
                    }
                    val intent = Intent(host, MiniAppSheet::class.java).apply {
                        putExtra(EXTRA_URL, url ?: "")
                        putExtra(EXTRA_TITLE, title ?: "")
                        putExtra(EXTRA_BOT, bot ?: "")
                        putExtra(EXTRA_SESSION, session)
                    }
                    host.startActivity(intent)
                } catch (t: Throwable) {
                    Log.w(TAG, "launch MiniAppSheet failed", t)
                }
            }
        }

        /** 旧契约：只作用于已存在的面板（重复打开 / 真机手动调）。 */
        @JvmStatic
        fun open(url: String?, title: String?, bot: String?, session: Long) {
            val activity = current ?: return
            activity.runOnUiThread {
                activity.applyLaunch(url ?: "", title ?: "", bot ?: "", session)
            }
        }

        @JvmStatic
        fun eval(script: String?) {
            val activity = current ?: return
            activity.runOnUiThread { activity.web?.evaluateJavascript(script ?: "", null) }
        }

        @JvmStatic
        fun navigate(url: String?) {
            val activity = current ?: return
            activity.runOnUiThread { activity.web?.loadUrl(url ?: "") }
        }

        @JvmStatic
        fun reload() {
            val activity = current ?: return
            activity.runOnUiThread { activity.web?.reload() }
        }

        @JvmStatic
        fun close() {
            val activity = current ?: return
            activity.runOnUiThread { activity.finish() }
        }

        @JvmStatic
        fun isOpen(): Boolean = current != null

        /**
         * 同步 Rust 的 ChromeState：标题、关闭确认开关、底栏主次按钮、配色与主题色。
         * 返回 false 表示还没有对应 session 的存活面板（Rust 下一帧重试，不记为已同步）。
         */
        @JvmStatic
        fun applyChrome(session: Long, json: String?): Boolean {
            val activity = current ?: return false
            if (activity.session != session || activity.isFinishing || activity.isDestroyed) {
                return false
            }
            val payload = json ?: return false
            activity.runOnUiThread { activity.applyChromePayload(payload) }
            return true
        }

        /**
         * 外部链接确认：抽屉 Activity 盖住了主 egui 窗口，主窗口 Modal 不可见，改在抽屉上弹
         * 原生 AlertDialog；确认后 ACTION_VIEW 交系统浏览器（不新增权限）。
         * 返回 true 表示已交给存活面板；只接受 http(s)。
         */
        @JvmStatic
        fun confirmExternal(url: String?): Boolean {
            val activity = current ?: return false
            val target = url ?: return false
            val schemeOk = target.startsWith("https://", ignoreCase = true) ||
                target.startsWith("http://", ignoreCase = true)
            if (!schemeOk || target.any { it.isISOControl() }) return false
            if (activity.isFinishing || activity.isDestroyed) return false
            activity.runOnUiThread { activity.showExternalConfirm(target) }
            return true
        }

        // ── Kotlin → Rust 回调（Rust 侧导出 Companion 前缀的同名符号）────────
        private external fun onPageMessage(session: Long, json: String)

        private external fun onPageLoaded(session: Long, url: String, canGoBack: Boolean)

        private external fun onPageFailed(session: Long, message: String)

        private external fun onTitleChanged(session: Long, title: String)

        private external fun onNavigation(session: Long, url: String)

        private external fun onShouldNavigate(session: Long, url: String): Boolean

        private external fun onClosed(session: Long)

        private external fun onMainButtonPressed(session: Long)

        private external fun onSecondaryButtonPressed(session: Long)

        private fun safePageMessage(session: Long, json: String) {
            try {
                onPageMessage(session, json)
            } catch (ignored: Throwable) {
                // Rust 侧还没接线 / 原生库存活异常时不崩（面板仍可独立测试）
            }
        }

        private fun safePageLoaded(session: Long, url: String, canGoBack: Boolean) {
            try {
                onPageLoaded(session, url, canGoBack)
            } catch (ignored: Throwable) {
            }
        }

        private fun safePageFailed(session: Long, message: String) {
            try {
                onPageFailed(session, message)
            } catch (ignored: Throwable) {
            }
        }

        private fun safeTitleChanged(session: Long, title: String) {
            try {
                onTitleChanged(session, title)
            } catch (ignored: Throwable) {
            }
        }

        private fun safeNavigation(session: Long, url: String) {
            try {
                onNavigation(session, url)
            } catch (ignored: Throwable) {
            }
        }

        /**
         * 同步策略回调：失败 / 未接线时返回 true（保持旧行为：http(s) 留 WebView 加载）。
         * Rust 侧对已登记会话返回 false 表示外链 / 被拦截，并自行排队对应事件。
         */
        private fun safeShouldNavigate(session: Long, url: String): Boolean {
            return try {
                onShouldNavigate(session, url)
            } catch (ignored: Throwable) {
                true
            }
        }

        private fun safeClosed(session: Long) {
            try {
                onClosed(session)
            } catch (ignored: Throwable) {
            }
        }

        private fun safeMainButtonPressed(session: Long) {
            try {
                onMainButtonPressed(session)
            } catch (ignored: Throwable) {
            }
        }

        private fun safeSecondaryButtonPressed(session: Long) {
            try {
                onSecondaryButtonPressed(session)
            } catch (ignored: Throwable) {
            }
        }
    }

    // ── Activity ────────────────────────────────────────────────
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        current = this
        dark = (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES
        appDark = dark
        applyEdgeToEdge()
        seedDefaultPalette(appDark)
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)

        val launch = intent
        val url = launch.getStringExtra(EXTRA_URL)
        val title = launch.getStringExtra(EXTRA_TITLE)
        val bot = launch.getStringExtra(EXTRA_BOT)
        session = launch.getLongExtra(EXTRA_SESSION, 0L)

        buildUi()
        applyLaunch(url ?: "", title ?: "", bot ?: "", session)
        registerBackCallback()
        // 首帧前先放到屏幕外，等根布局完成后再从底部滑入。
        root.post { if (!isFinishing && !isDestroyed) playEnterAnimation() }
    }

    /**
     * 整窗铺到状态栏 / 导航栏后面（与 TdeeegActivity 同一套 edge-to-edge）：
     * 状态栏区域由标题栏底色填满，导航手势条区域由底部安全区填满，不再出现黑条 / 灰条。
     */
    @Suppress("DEPRECATION")
    private fun applyEdgeToEdge() {
        val w = window
        w.addFlags(WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS)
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
            w.isStatusBarContrastEnforced = false
            w.isNavigationBarContrastEnforced = false
        }
        if (Build.VERSION.SDK_INT >= 28) {
            val lp = w.attributes
            lp.layoutInDisplayCutoutMode = if (Build.VERSION.SDK_INT >= 30) {
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            } else {
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
            w.attributes = lp
        }
    }

    private fun seedDefaultPalette(darkMode: Boolean) {
        if (darkMode) {
            expandedHeaderBg = DARK_HEADER_BG
            expandedHeaderFg = DARK_TEXT
            appHeaderBg = DARK_HEADER_BG
            appHeaderFg = DARK_TEXT
            appBg = DARK_BG
            appFg = DARK_TEXT
            appAccent = BRAND_BLUE
            pageBg = DARK_BG
            barBg = DARK_HEADER_BG
        } else {
            expandedHeaderBg = LIGHT_HEADER_BG
            expandedHeaderFg = LIGHT_TEXT
            appHeaderBg = LIGHT_HEADER_BG
            appHeaderFg = LIGHT_TEXT
            appBg = LIGHT_HEADER_BG
            appFg = LIGHT_TEXT
            appAccent = BRAND_BLUE
            pageBg = 0xFFFFFFFF.toInt()
            barBg = LIGHT_HEADER_BG
        }
        currentHeaderBg = expandedHeaderBg
        currentHeaderFg = expandedHeaderFg
        currentBottomBarBg = barBg
    }

    /**
     * API 33+ 开了应用级 enableOnBackInvokedCallback 后，系统走 OnBackInvokedCallback 而不是
     * onKeyDown / onBackPressed；这里注册同一套 handleBack（菜单 → 历史后退 → 折叠 → 关闭），
     * 低版本仍由 onKeyDown(KEYCODE_BACK) 接管。
     */
    private fun registerBackCallback() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            try {
                onBackInvokedDispatcher.registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                ) { handleBack() }
            } catch (t: Throwable) {
                Log.w(TAG, "register back callback failed", t)
            }
        }
    }

    private fun buildUi() {
        headerHeightPx = dp(HEADER_HEIGHT_DP)

        root = FrameLayout(this).also { container ->
            container.background = ColorDrawable(Color.TRANSPARENT)
            container.clipChildren = false
            container.clipToPadding = false
            container.isClickable = true
            container.setOnClickListener {
                dismissMoreMenu()
                if (!collapsed) collapse()
            }
        }

        sheet = LinearLayout(this).also { panel ->
            panel.orientation = LinearLayout.VERTICAL
            val drawable = GradientDrawable().apply {
                setColor(currentHeaderBg)
                cornerRadii = floatArrayOf(0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f)
            }
            sheetBackground = drawable
            panel.background = drawable
            panel.clipChildren = true
            panel.clipToPadding = true
            panel.elevation = dp(16).toFloat()
            panel.isClickable = true
            // 第一帧绘制前就藏到屏幕下方；root.post 里做真正的滑入。
            panel.translationY = resources.displayMetrics.heightPixels.toFloat()
        }

        topSpacer = View(this).also { spacer ->
            sheet.addView(
                spacer,
                LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0),
            )
        }

        // ── 标题栏：左容器（X + 等宽留白） + 标题 + 右容器（收起 + 更多） ──
        // 左右容器等宽（96dp），标题在整屏真正居中，不会被右侧两个按钮挤偏。
        val header = LinearLayout(this).also {
            it.orientation = LinearLayout.HORIZONTAL
            it.gravity = Gravity.CENTER_VERTICAL
            it.setPadding(dp(4), 0, dp(4), 0)
        }

        val leftGroup = LinearLayout(this).also {
            it.orientation = LinearLayout.HORIZONTAL
            it.gravity = Gravity.CENTER_VERTICAL
        }
        closeButton = iconButton(iconId("ic_miniapp_close"), "关闭")
        closeButton.setOnClickListener { requestClose() }
        leftGroup.addView(
            closeButton,
            LinearLayout.LayoutParams(dp(ICON_BUTTON_DP), dp(ICON_BUTTON_DP)),
        )
        leftGroup.addView(
            View(this),
            LinearLayout.LayoutParams(dp(ICON_BUTTON_DP), dp(ICON_BUTTON_DP)),
        )
        header.addView(
            leftGroup,
            LinearLayout.LayoutParams(dp(ICON_BUTTON_DP * 2), ViewGroup.LayoutParams.MATCH_PARENT),
        )

        titleView = TextView(this).also {
            it.setTextColor(currentHeaderFg)
            it.textSize = 17f
            it.typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            it.isSingleLine = true
            it.ellipsize = TextUtils.TruncateAt.END
            it.gravity = Gravity.CENTER
            it.includeFontPadding = false
        }
        header.addView(
            titleView,
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f),
        )

        val rightGroup = LinearLayout(this).also {
            it.orientation = LinearLayout.HORIZONTAL
            it.gravity = Gravity.CENTER_VERTICAL or Gravity.END
        }
        collapseButton = iconButton(iconId("ic_miniapp_chevron_down"), "折叠")
        collapseButton.setOnClickListener { if (collapsed) expand() else collapse() }
        rightGroup.addView(
            collapseButton,
            LinearLayout.LayoutParams(dp(ICON_BUTTON_DP), dp(ICON_BUTTON_DP)),
        )
        menuButton = iconButton(iconId("ic_miniapp_more"), "更多")
        menuButton.setOnClickListener { showMoreMenu() }
        rightGroup.addView(
            menuButton,
            LinearLayout.LayoutParams(dp(ICON_BUTTON_DP), dp(ICON_BUTTON_DP)),
        )
        header.addView(
            rightGroup,
            LinearLayout.LayoutParams(dp(ICON_BUTTON_DP * 2), ViewGroup.LayoutParams.MATCH_PARENT),
        )

        sheet.addView(
            header,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, headerHeightPx),
        )

        divider = View(this).also { line ->
            line.background = ColorDrawable(withAlpha(currentHeaderFg, 0x1A))
            sheet.addView(
                line,
                LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(1)),
            )
        }

        val wv = WebView(this)
        web = wv
        val settings = wv.settings
        settings.javaScriptEnabled = true
        settings.domStorageEnabled = true
        settings.databaseEnabled = true
        settings.mediaPlaybackRequiresUserGesture = true
        settings.setSupportZoom(false)
        settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        settings.userAgentString = settings.userAgentString + " tdeeeg-miniapp"
        wv.setBackgroundColor(pageBg)
        wv.overScrollMode = View.OVER_SCROLL_NEVER

        // 页面 → 宿主：两个 JS 接口在文档脚本执行前由 WebView 注入：
        //  - TelegramWebviewProxy：官方 SDK 的 postEvent(eventType, eventData) 出口；
        //  - tdeeegNative + IPC_SHIM 的 window.ipc：旧示例 / 自定义页面的 ipc.postMessage。
        wv.addJavascriptInterface(NativeBridge(), "tdeeegNative")
        wv.addJavascriptInterface(WebViewProxy(), "TelegramWebviewProxy")
        wv.webViewClient = object : WebViewClient() {
            override fun onPageStarted(view: WebView?, url: String?, icon: Bitmap?) {
                view?.evaluateJavascript(IPC_SHIM, null)
            }

            override fun onPageFinished(view: WebView?, url: String?) {
                view?.evaluateJavascript(IPC_SHIM, null)
                safePageLoaded(session, url ?: "", view?.canGoBack() ?: false)
            }

            override fun onReceivedError(
                view: WebView?,
                request: WebResourceRequest?,
                error: WebResourceError?,
            ) {
                if (request?.isForMainFrame == true) {
                    safePageFailed(session, error?.description?.toString() ?: "load failed")
                }
            }

            override fun shouldOverrideUrlLoading(
                view: WebView?,
                request: WebResourceRequest?,
            ): Boolean {
                if (request == null || !request.isForMainFrame) return false
                val uri = request.url ?: return false
                val scheme = uri.scheme ?: ""
                if (scheme.startsWith("tdeeeg-ipc")) {
                    val payload = uri.getQueryParameter("m") ?: uri.encodedQuery
                    if (payload != null) {
                        safePageMessage(session, Uri.decode(payload))
                    }
                    return true
                }
                // 所有主框架导航交 Rust policy 同步分类：同源（https）留 WebView，
                // 外部 https 取消并排队确认，其余（非 https / 内网 / Telegram 内部域名）拦截。
                // 原生回调不可用时 safeShouldNavigate 返回 true → 退回旧行为由 WebView 加载。
                return !safeShouldNavigate(session, uri.toString())
            }
        }
        wv.webChromeClient = object : WebChromeClient() {
            override fun onReceivedTitle(view: WebView?, title: String?) {
                val value = title ?: return
                if (value.isNotBlank()) safeTitleChanged(session, value)
            }

            override fun onPermissionRequest(request: PermissionRequest?) {
                // Mini App 目前不给摄像头/麦克风
                request?.deny()
            }
        }
        sheet.addView(wv, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))

        // 原生底栏：页面声明 MainButton / SecondaryButton 时由 Rust 的 applyChrome 填充。
        val bar = LinearLayout(this)
        bar.orientation = LinearLayout.VERTICAL
        bar.visibility = View.GONE
        bottomBar = bar
        sheet.addView(
            bar,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ),
        )

        // 最底部的安全区（手势条 / 输入法）：背景跟随底栏或页面，收起时跟随标题栏，
        // 由 sheet 自己铺到屏幕底边，不再让系统栏区域露出黑底或留下额外白条。
        bottomSpacer = View(this).also { spacer ->
            spacer.setBackgroundColor(bottomSpacerColor())
            sheet.addView(
                spacer,
                LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0),
            )
        }

        val sheetParams = FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.MATCH_PARENT,
        )
        sheetParams.gravity = Gravity.BOTTOM
        root.addView(sheet, sheetParams)

        root.setOnApplyWindowInsetsListener { _, insets ->
            onWindowInsets(insets)
            insets
        }

        setContentView(root)
        applyHeaderColorsNow(currentHeaderBg, currentHeaderFg)
        syncBottomBarVisibility()
        applyScrimFraction(0f)
        root.requestApplyInsets()
    }

    // ── 系统栏 / 输入法 inset ─────────────────────────────────────────────

    private fun onWindowInsets(insets: WindowInsets) {
        var left = 0
        var top = 0
        var right = 0
        var bottom = 0
        var ime = 0
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val bars: Insets = insets.getInsets(
                WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout(),
            )
            left = bars.left
            top = bars.top
            right = bars.right
            bottom = bars.bottom
            ime = insets.getInsets(WindowInsets.Type.ime()).bottom
        } else {
            @Suppress("DEPRECATION")
            val l = insets.systemWindowInsetLeft
            @Suppress("DEPRECATION")
            val t = insets.systemWindowInsetTop
            @Suppress("DEPRECATION")
            val r = insets.systemWindowInsetRight
            @Suppress("DEPRECATION")
            val b = insets.systemWindowInsetBottom
            @Suppress("DEPRECATION")
            val stableBottom = insets.stableInsetBottom.coerceAtLeast(0)
            left = l
            top = t
            right = r
            bottom = stableBottom
            // API 30 以下输入法高度并进 systemWindowInsetBottom；与导航栏高度的差额即输入法。
            ime = if (b > stableBottom) b else 0
        }
        insetLeft = left
        insetTop = top
        insetRight = right
        insetBottom = bottom
        imeBottom = ime
        sheet.setPadding(left, 0, right, 0)
        if (heightAnimator?.isRunning != true) {
            applyInsetsToViews()
        }
        applySystemBarIcons()
    }

    /** 把最近一次 inset 落到 spacer / sheet 高度上；高度动画期间由动画逐帧控制。 */
    private fun applyInsetsToViews() {
        if (!::sheet.isInitialized) return
        setViewHeight(topSpacer, if (collapsed) 0 else insetTop)
        setViewHeight(bottomSpacer, currentBottomInset())
        if (heightAnimator?.isRunning == true) return
        if (collapsed) {
            setSheetHeight(collapsedHeight())
            setCornerFraction(1f)
        } else {
            setSheetHeight(ViewGroup.LayoutParams.MATCH_PARENT)
            setCornerFraction(0f)
        }
    }

    private fun currentBottomInset(): Int =
        if (collapsed) insetBottom else maxOf(insetBottom, imeBottom)

    private fun collapsedHeight(): Int = headerHeightPx + insetBottom

    private fun setViewHeight(view: View?, height: Int) {
        val lp = view?.layoutParams ?: return
        if (lp.height == height) return
        lp.height = height
        view.layoutParams = lp
    }

    private fun setSheetHeight(height: Int) {
        if (!::sheet.isInitialized) return
        val lp = sheet.layoutParams ?: return
        if (lp.height == height) return
        lp.height = height
        sheet.layoutParams = lp
    }

    // ── 配色 ─────────────────────────────────────────────────────────────

    /** 解析 Rust / JSON 里的 #rrggbb；空值、null、非法值返回 null。 */
    private fun parseColor(raw: String?): Int? {
        if (raw.isNullOrEmpty() || raw == "null") return null
        val text = if (raw.startsWith("#")) raw else "#$raw"
        return try {
            Color.parseColor(text) or 0xFF000000.toInt()
        } catch (t: Throwable) {
            null
        }
    }

    private fun blend(from: Int, to: Int, fraction: Float): Int {
        val f = fraction.coerceIn(0f, 1f)
        fun channel(shift: Int): Int {
            val a = (from ushr shift) and 0xff
            val b = (to ushr shift) and 0xff
            return (a + (b - a) * f).roundToInt().coerceIn(0, 255)
        }
        return Color.argb(channel(24), channel(16), channel(8), channel(0))
    }

    private fun withAlpha(color: Int, alpha: Int): Int =
        (color and 0x00FFFFFF) or ((alpha and 0xFF) shl 24)

    private fun isLightColor(color: Int): Boolean {
        val r = ((color ushr 16) and 0xff) / 255.0
        val g = ((color ushr 8) and 0xff) / 255.0
        val b = (color and 0xff) / 255.0
        return 0.299 * r + 0.587 * g + 0.114 * b > 0.62
    }

    private fun contrastOn(background: Int): Int =
        if (isLightColor(background)) LIGHT_TEXT else DARK_TEXT

    private fun scrimAlphaTarget(): Int = if (appDark) 0x99 else 0x4D

    private fun applyScrimFraction(fraction: Float) {
        if (!::root.isInitialized) return
        val alpha = (scrimAlphaTarget() * fraction.coerceIn(0f, 1f)).roundToInt()
        root.setBackgroundColor(Color.argb(alpha, 0, 0, 0))
    }

    /** 当前底栏 / 内容区颜色：收起态跟随标题栏，展开态优先底栏色，再退回页面背景。 */
    private fun bottomSpacerColor(): Int = when {
        collapsed -> currentHeaderBg
        bottomBar?.visibility == View.VISIBLE -> currentBottomBarBg
        else -> pageBg
    }

    private fun updateBottomSpacerColor() {
        bottomSpacer?.setBackgroundColor(bottomSpacerColor())
    }

    private fun syncHeaderColors(animate: Boolean) {
        val targetBg = if (collapsed) appHeaderBg else expandedHeaderBg
        val targetFg = if (collapsed) appHeaderFg else expandedHeaderFg
        headerColorAnimator?.cancel()
        if (!animate || (currentHeaderBg == targetBg && currentHeaderFg == targetFg)) {
            applyHeaderColorsNow(targetBg, targetFg)
            return
        }
        val fromBg = currentHeaderBg
        val fromFg = currentHeaderFg
        val animator = ValueAnimator.ofFloat(0f, 1f)
        animator.duration = HEADER_COLOR_MS
        animator.interpolator = PathInterpolator(0.2f, 0f, 0f, 1f)
        animator.addUpdateListener { animation ->
            val f = animation.animatedValue as Float
            applyHeaderColorsNow(blend(fromBg, targetBg, f), blend(fromFg, targetFg, f))
        }
        animator.addListener(object : AnimatorListenerAdapter() {
            override fun onAnimationEnd(animation: Animator) {
                if (headerColorAnimator === animation) {
                    headerColorAnimator = null
                }
                if (!isFinishing && !isDestroyed) {
                    applyHeaderColorsNow(targetBg, targetFg)
                }
            }
        })
        headerColorAnimator = animator
        animator.start()
    }

    private fun applyHeaderColorsNow(background: Int, foreground: Int) {
        currentHeaderBg = background
        currentHeaderFg = foreground
        sheetBackground?.setColor(background)
        if (::titleView.isInitialized) {
            titleView.setTextColor(foreground)
            tintIconButton(closeButton, foreground)
            tintIconButton(collapseButton, foreground)
            tintIconButton(menuButton, foreground)
            divider?.background = ColorDrawable(withAlpha(foreground, 0x1A))
        }
        updateBottomSpacerColor()
        applySystemBarIcons()
    }

    private fun tintIconButton(button: ImageView, color: Int) {
        button.imageTintList = ColorStateList.valueOf(color)
        button.background = circularRipple(color)
    }

    private fun circularRipple(color: Int): RippleDrawable {
        val mask = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(Color.WHITE)
        }
        return RippleDrawable(
            ColorStateList.valueOf(withAlpha(color, 0x26)),
            null,
            mask,
        )
    }

    @Suppress("DEPRECATION")
    private fun applySystemBarIcons() {
        if (!::root.isInitialized) return
        val navBg = bottomSpacerColor()
        // 收起态状态栏没有被抽屉盖住，底下是压暗后的 App；按 App 明暗决定图标色。
        val statusBg = if (collapsed) appBg else currentHeaderBg
        val lightStatus = isLightColor(statusBg)
        val lightNav = isLightColor(navBg)
        if (Build.VERSION.SDK_INT >= 30) {
            val controller = window.insetsController ?: return
            val mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or
                WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            var appearance = 0
            if (lightStatus) appearance = appearance or WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
            if (lightNav) appearance = appearance or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            controller.setSystemBarsAppearance(appearance, mask)
        } else {
            // 旧系统只有 systemUiVisibility 这一套状态栏 / 导航栏明暗标志。
            var flags = window.decorView.systemUiVisibility
            flags = flags or View.SYSTEM_UI_FLAG_LAYOUT_STABLE or
                View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or
                View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
            flags = if (lightStatus) {
                flags or View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR
            } else {
                flags and View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR.inv()
            }
            flags = if (lightNav) {
                flags or View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR
            } else {
                flags and View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR.inv()
            }
            window.decorView.systemUiVisibility = flags
        }
    }

    private fun setCornerFraction(fraction: Float) {
        val radius = dp(SHEET_CORNER_DP) * fraction.coerceIn(0f, 1f)
        sheetBackground?.cornerRadii = floatArrayOf(radius, radius, radius, radius, 0f, 0f, 0f, 0f)
    }

    // ── 打开 / 收起 / 展开动效 ──────────────────────────────────────────

    /** 打开时整张抽屉从屏幕底部滑入（同时淡入背后遮罩），不再凭空出现。 */
    private fun playEnterAnimation() {
        if (isFinishing || isDestroyed) return
        val travel = if (root.height > 0) root.height else resources.displayMetrics.heightPixels
        sheet.translationY = travel.toFloat()
        applyScrimFraction(0f)
        val animator = ValueAnimator.ofFloat(0f, 1f)
        animator.duration = ENTER_MS
        animator.interpolator = DecelerateInterpolator(1.8f)
        animator.addUpdateListener { animation ->
            val f = animation.animatedValue as Float
            sheet.translationY = (1f - f) * travel
            applyScrimFraction(f)
        }
        animator.addListener(object : AnimatorListenerAdapter() {
            override fun onAnimationEnd(animation: Animator) {
                if (enterAnimator === animation) {
                    enterAnimator = null
                }
                if (!isFinishing && !isDestroyed) {
                    sheet.translationY = 0f
                    applyScrimFraction(1f)
                }
                hasEntered = true
            }
        })
        enterAnimator = animator
        animator.start()
    }

    /** 用户中途操作时直接落定入场，不让两个位移动画打架。 */
    private fun settleEnterAnimation() {
        enterAnimator?.cancel()
        enterAnimator = null
        if (::sheet.isInitialized) sheet.translationY = 0f
        if (hasEntered || ::root.isInitialized) applyScrimFraction(1f)
        hasEntered = true
    }

    private fun collapse() {
        if (collapsed) return
        settleEnterAnimation()
        dismissMoreMenu()
        collapsed = true
        syncBottomBarVisibility()
        syncHeaderColors(true)
        collapseButton.contentDescription = "展开"
        collapseButton.animate().rotation(180f).setDuration(COLLAPSE_MS)
            .setInterpolator(PathInterpolator(0.2f, 0f, 0f, 1f)).start()

        val startHeight = if (sheet.height > 0) sheet.height else root.height
        val startTop = topSpacer?.height ?: insetTop
        val startBottom = bottomSpacer?.height ?: currentBottomInset()
        animateSheetHeight(
            fromHeight = startHeight,
            toHeight = collapsedHeight(),
            fromTop = startTop,
            toTop = 0,
            fromBottom = startBottom,
            toBottom = insetBottom,
            collapsing = true,
        )
    }

    private fun expand() {
        if (!collapsed) return
        settleEnterAnimation()
        collapsed = false
        web?.visibility = View.VISIBLE
        divider?.visibility = View.VISIBLE
        syncBottomBarVisibility()
        syncHeaderColors(true)
        collapseButton.contentDescription = "折叠"
        collapseButton.animate().rotation(0f).setDuration(COLLAPSE_MS)
            .setInterpolator(PathInterpolator(0.2f, 0f, 0f, 1f)).start()

        val fullHeight = if (root.height > 0) root.height else resources.displayMetrics.heightPixels
        val startHeight = if (sheet.height > 0) sheet.height else collapsedHeight()
        val startTop = topSpacer?.height ?: 0
        val startBottom = bottomSpacer?.height ?: insetBottom
        animateSheetHeight(
            fromHeight = startHeight,
            toHeight = fullHeight,
            fromTop = startTop,
            toTop = insetTop,
            fromBottom = startBottom,
            toBottom = maxOf(insetBottom, imeBottom),
            collapsing = false,
        )
    }

    private fun animateSheetHeight(
        fromHeight: Int,
        toHeight: Int,
        fromTop: Int,
        toTop: Int,
        fromBottom: Int,
        toBottom: Int,
        collapsing: Boolean,
    ) {
        heightAnimator?.cancel()
        val animator = ValueAnimator.ofFloat(0f, 1f)
        animator.duration = COLLAPSE_MS
        animator.interpolator = PathInterpolator(0.2f, 0f, 0f, 1f)
        var canceled = false
        animator.addUpdateListener { animation ->
            val f = animation.animatedValue as Float
            setSheetHeight((fromHeight + (toHeight - fromHeight) * f).roundToInt())
            setViewHeight(topSpacer, (fromTop + (toTop - fromTop) * f).roundToInt())
            setViewHeight(bottomSpacer, (fromBottom + (toBottom - fromBottom) * f).roundToInt())
            setCornerFraction(if (collapsing) f else 1f - f)
        }
        animator.addListener(object : AnimatorListenerAdapter() {
            override fun onAnimationCancel(animation: Animator) {
                canceled = true
            }

            override fun onAnimationEnd(animation: Animator) {
                if (heightAnimator === animation) {
                    heightAnimator = null
                }
                if (canceled || isFinishing || isDestroyed) return
                if (collapsing) {
                    divider?.visibility = View.GONE
                    web?.visibility = View.INVISIBLE
                    setCornerFraction(1f)
                } else {
                    divider?.visibility = View.VISIBLE
                    setCornerFraction(0f)
                }
                applyInsetsToViews()
                applySystemBarIcons()
            }
        })
        heightAnimator = animator
        animator.start()
    }

    private fun applyLaunch(url: String, title: String, bot: String, session: Long) {
        this.session = session
        val named = title.isNotEmpty()
        titleView.text = if (named) title else if (bot.isEmpty()) "Mini App" else "@" + bot
        if (url.isEmpty()) {
            return
        }
        val currentWeb = web ?: return
        if (url == currentWeb.url) {
            currentWeb.reload()
        } else {
            currentWeb.loadUrl(url)
        }
    }

    /** 解析 Rust 同步的 ChromeState JSON 并刷新原生标题 / 关闭确认 / 配色 / 底栏。 */
    private fun applyChromePayload(json: String) {
        val payload = try {
            JSONObject(json)
        } catch (t: Throwable) {
            Log.w(TAG, "bad chrome payload", t)
            return
        }
        val title = payload.optString("title", "")
        if (title.isNotBlank()) {
            titleView.text = title
        }
        closeConfirmation = payload.optBoolean("close_confirmation", false)

        appDark = payload.optBoolean("dark", appDark)
        dark = appDark
        expandedHeaderBg = parseColor(payload.optString("header_bg")) ?: expandedHeaderBg
        expandedHeaderFg = parseColor(payload.optString("header_fg"))
            ?: if (parseColor(payload.optString("header_bg")) != null) {
                contrastOn(expandedHeaderBg)
            } else {
                expandedHeaderFg
            }
        appHeaderBg = parseColor(payload.optString("app_header_bg")) ?: appHeaderBg
        appHeaderFg = parseColor(payload.optString("app_header_fg"))
            ?: if (parseColor(payload.optString("app_header_bg")) != null) {
                contrastOn(appHeaderBg)
            } else {
                appHeaderFg
            }
        appBg = parseColor(payload.optString("app_bg")) ?: appBg
        appFg = parseColor(payload.optString("app_fg")) ?: appFg
        appAccent = parseColor(payload.optString("app_accent")) ?: appAccent
        pageBg = parseColor(payload.optString("page_bg")) ?: pageBg
        barBg = parseColor(payload.optString("bar_bg")) ?: barBg

        web?.setBackgroundColor(pageBg)
        rebuildBottomBar(
            payload.optJSONObject("main"),
            payload.optJSONObject("secondary"),
            parseColor(payload.optString("bar_bg")) ?: barBg,
        )
        syncHeaderColors(hasEntered)
        if (hasEntered) applyScrimFraction(1f)
        applySystemBarIcons()
    }

    /** 按主 / 次按钮与次按钮位置重建底栏（left/right 并排，top/bottom 两行）。 */
    private fun rebuildBottomBar(main: JSONObject?, secondary: JSONObject?, barBackground: Int?) {
        val bar = bottomBar ?: return
        bar.removeAllViews()
        currentBottomBarBg = barBackground ?: barBg
        if (main == null && secondary == null) {
            syncBottomBarVisibility()
            return
        }
        bar.setPadding(
            dp(BOTTOM_BAR_SIDE_DP),
            dp(BOTTOM_BAR_PAD_TOP_DP),
            dp(BOTTOM_BAR_SIDE_DP),
            dp(BOTTOM_BAR_PAD_BOTTOM_DP),
        )
        bar.setBackgroundColor(currentBottomBarBg)
        val mainView = main?.let { buildBarButton(it, true) }
        val secondaryView = secondary?.let { buildBarButton(it, false) }
        val position = secondary?.optString("position", "left") ?: "left"
        when {
            mainView != null && secondaryView != null -> when (position) {
                "top" -> {
                    addBottomRow(bar, secondaryView)
                    addBottomRow(bar, mainView)
                }
                "bottom" -> {
                    addBottomRow(bar, mainView)
                    addBottomRow(bar, secondaryView)
                }
                "right" -> addBottomRow(bar, mainView, secondaryView)
                else -> addBottomRow(bar, secondaryView, mainView)
            }
            mainView != null -> addBottomRow(bar, mainView)
            secondaryView != null -> addBottomRow(bar, secondaryView)
        }
        syncBottomBarVisibility()
    }

    private fun addBottomRow(bar: LinearLayout, vararg buttons: View) {
        val row = LinearLayout(this)
        row.orientation = LinearLayout.HORIZONTAL
        row.gravity = Gravity.CENTER_VERTICAL
        if (bar.childCount > 0) {
            val params = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            )
            params.topMargin = dp(BOTTOM_BUTTON_GAP_DP)
            bar.addView(row, params)
        } else {
            bar.addView(
                row,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                ),
            )
        }
        buttons.forEachIndexed { index, view ->
            val params = LinearLayout.LayoutParams(0, dp(BOTTOM_BUTTON_HEIGHT_DP), 1f)
            if (index > 0) {
                params.leftMargin = dp(8)
            }
            row.addView(view, params)
        }
    }

    private fun buildBarButton(button: JSONObject, main: Boolean): TextView {
        val text = button.optString("text", "")
        val active = button.optBoolean("active", true)
        val progress = button.optBoolean("progress", false)
        val background = parseColor(button.optString("bg", "")) ?: appAccent
        val foreground = parseColor(button.optString("fg", "")) ?: Color.WHITE
        val view = TextView(this)
        view.text = if (progress) "…" else text
        view.textSize = 15f
        view.typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        view.gravity = Gravity.CENTER
        view.setTextColor(foreground)
        view.background = roundedButton(background)
        view.isClickable = true
        view.isFocusable = true
        view.alpha = if (active && !progress) 1f else 0.5f
        view.contentDescription = text
        view.setOnClickListener {
            if (!active || progress || collapsed) return@setOnClickListener
            if (main) safeMainButtonPressed(session) else safeSecondaryButtonPressed(session)
        }
        return view
    }

    private fun roundedButton(color: Int): GradientDrawable {
        val drawable = GradientDrawable()
        drawable.shape = GradientDrawable.RECTANGLE
        drawable.setColor(color)
        drawable.cornerRadius = dp(12).toFloat()
        return drawable
    }

    private fun syncBottomBarVisibility() {
        val bar = bottomBar ?: return
        val show = !collapsed && bar.childCount > 0
        bar.visibility = if (show) View.VISIBLE else View.GONE
        updateBottomSpacerColor()
    }

    // ── 更多菜单（Activity 内浮层）──────────────────────────────────────

    /**
     * 现代圆角卡片菜单：三行图标 + 文案，淡入并轻微缩放展开。不依赖系统 PopupMenu，
     * 因此不受系统主题 / 厂商菜单样式影响；浅色 / 深色跟随 App 调色板。
     * 展开态贴在标题栏下方右对齐，收起态浮在折叠栏上方。
     */
    private fun showMoreMenu() {
        if (menuOverlay != null || isFinishing || isDestroyed) return
        val scrimColor = if (appDark) 0x99000000.toInt() else 0x66000000.toInt()
        val scrim = View(this).apply {
            background = ColorDrawable(scrimColor)
            alpha = 0f
            isClickable = true
            // 必须高过 sheet（16dp）才会画在它上面并先收到触摸；否则遮罩被全屏的
            // sheet 压在下面，点空白处既关不掉菜单也收不起面板。
            elevation = dp(20).toFloat()
            setOnTouchListener { _, event ->
                if (event.actionMasked == MotionEvent.ACTION_UP) {
                    handleMenuOutsideTap(event.rawX, event.rawY)
                }
                true
            }
        }
        root.addView(
            scrim,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ),
        )

        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(6), dp(6), dp(6), dp(6))
            background = menuCardBackground()
            elevation = dp(24).toFloat()
            isClickable = true
            isFocusable = true
        }
        addMenuRow(card, iconId("ic_miniapp_refresh"), "重新加载页面") {
            web?.reload()
        }
        addMenuRow(card, iconId("ic_miniapp_terms"), "使用条款") {
            safeNavigation(session, "https://telegram.org/tos/bot-developers")
        }
        addMenuRow(card, iconId("ic_miniapp_report"), "举报") {
            safeNavigation(session, "https://telegram.org/faq#q-how-do-i-report-a-bot")
        }

        val rootWidth = if (root.width > 0) root.width else resources.displayMetrics.widthPixels
        val rootHeight = if (root.height > 0) root.height else resources.displayMetrics.heightPixels
        val cardWidth = minOf(dp(MENU_WIDTH_DP), rootWidth - dp(24))
            .coerceAtLeast(dp(180))
        val params = FrameLayout.LayoutParams(cardWidth, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
            gravity = Gravity.TOP or Gravity.END
            rightMargin = dp(12)
            topMargin = dp(4)
        }
        root.addView(card, params)
        // 先量一次卡片高度，收起态才能准确浮在折叠栏上方。
        card.measure(
            View.MeasureSpec.makeMeasureSpec(cardWidth, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED),
        )
        val cardHeight = card.measuredHeight
        val top = if (collapsed) {
            (rootHeight - collapsedHeight() - cardHeight - dp(8))
                .coerceAtLeast(insetTop + dp(8))
        } else {
            insetTop + headerHeightPx + dp(4)
        }
        params.topMargin = top
        card.layoutParams = params
        card.pivotX = cardWidth.toFloat()
        card.pivotY = 0f
        card.alpha = 0f
        card.scaleX = 0.94f
        card.scaleY = 0.94f
        card.translationY = -dp(8).toFloat()

        menuOverlay = scrim
        menuCard = card
        scrim.animate()
            .alpha(1f)
            .setDuration(MENU_ENTER_MS)
            .setInterpolator(DecelerateInterpolator())
            .start()
        card.animate()
            .alpha(1f)
            .scaleX(1f)
            .scaleY(1f)
            .translationY(0f)
            .setDuration(MENU_ENTER_MS)
            .setInterpolator(DecelerateInterpolator(1.6f))
            .start()
    }

    private fun dismissMoreMenu() {
        val scrim = menuOverlay ?: return
        val card = menuCard
        menuOverlay = null
        menuCard = null
        scrim.animate().cancel()
        card?.animate()?.cancel()
        if (card != null && card.parent === root) {
            root.removeView(card)
        }
        if (scrim.parent === root) {
            root.removeView(scrim)
        }
    }

    /**
     * 菜单打开时点空白 / 标题栏按钮：先收菜单，再按点击落点继续原动作。
     * - 点收起 / 展开箭头：直接折叠或展开，不用先关菜单再点第二次；
     * - 点关闭：走关闭确认；
     * - 点菜单按钮 / 其它空白：展开态直接折叠（收起态只关菜单）。
     */
    private fun handleMenuOutsideTap(rawX: Float, rawY: Float) {
        val onCollapse = isPointInView(collapseButton, rawX, rawY)
        val onClose = !onCollapse && isPointInView(closeButton, rawX, rawY)
        val onMenu = !onCollapse && !onClose && isPointInView(menuButton, rawX, rawY)
        dismissMoreMenu()
        when {
            onCollapse -> if (collapsed) expand() else collapse()
            onClose -> requestClose()
            onMenu -> Unit
            !collapsed -> collapse()
        }
    }

    private fun isPointInView(view: View, rawX: Float, rawY: Float): Boolean {
        if (!view.isAttachedToWindow || view.width <= 0 || view.height <= 0) return false
        val location = IntArray(2)
        view.getLocationOnScreen(location)
        return rawX >= location[0] && rawX < location[0] + view.width &&
            rawY >= location[1] && rawY < location[1] + view.height
    }

    private fun menuCardBackground(): GradientDrawable {
        val surface = if (appDark) blend(appHeaderBg, Color.WHITE, 0.06f) else Color.WHITE
        return GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            setColor(surface)
            cornerRadius = dp(22).toFloat()
            setStroke(dp(1), if (appDark) 0x24FFFFFF else 0x0F000000)
        }
    }

    private fun addMenuRow(
        card: LinearLayout,
        iconRes: Int,
        label: String,
        action: () -> Unit,
    ) {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(10), 0, dp(12), 0)
            isClickable = true
            isFocusable = true
            contentDescription = label
            background = roundedRipple(dp(16), withAlpha(appFg, 0x1F))
        }
        val iconWrap = FrameLayout(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(withAlpha(appAccent, if (appDark) 0x40 else 0x24))
            }
        }
        val icon = ImageView(this).apply {
            setImageResource(iconRes)
            imageTintList = ColorStateList.valueOf(appAccent)
            scaleType = ImageView.ScaleType.CENTER
        }
        iconWrap.addView(
            icon,
            FrameLayout.LayoutParams(dp(20), dp(20), Gravity.CENTER),
        )
        row.addView(
            iconWrap,
            LinearLayout.LayoutParams(dp(36), dp(36)),
        )
        row.addView(
            View(this),
            LinearLayout.LayoutParams(dp(14), dp(1)),
        )
        val text = TextView(this).apply {
            text = label
            textSize = 16f
            setTextColor(appFg)
            gravity = Gravity.CENTER_VERTICAL
            isSingleLine = true
            includeFontPadding = false
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        }
        row.addView(
            text,
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f),
        )
        row.setOnClickListener {
            dismissMoreMenu()
            action()
        }
        card.addView(
            row,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                dp(MENU_ROW_HEIGHT_DP),
            ),
        )
    }

    private fun roundedRipple(radiusDp: Int, rippleColor: Int): RippleDrawable {
        val mask = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            setColor(Color.WHITE)
            cornerRadius = dp(radiusDp).toFloat()
        }
        return RippleDrawable(
            ColorStateList.valueOf(rippleColor),
            ColorDrawable(Color.TRANSPARENT),
            mask,
        )
    }

    // ── 对话框 ─────────────────────────────────────────────────────────

    private fun dialogThemeId(): Int =
        if (dark) android.R.style.Theme_DeviceDefault_Dialog_Alert
        else android.R.style.Theme_DeviceDefault_Light_Dialog_Alert

    /** X 按钮 / 返回键无可回退层级时：app 要求关闭确认就先弹原生确认框。 */
    private fun requestClose() {
        dismissMoreMenu()
        if (!closeConfirmation) {
            finish()
            return
        }
        try {
            AlertDialog.Builder(this, dialogThemeId())
                .setTitle("关闭 Mini App？")
                .setPositiveButton("关闭") { _, _ -> finish() }
                .setNegativeButton("取消", null)
                .show()
        } catch (t: Throwable) {
            Log.w(TAG, "close confirm dialog failed", t)
            finish()
        }
    }

    private fun showExternalConfirm(target: String) {
        try {
            AlertDialog.Builder(this, dialogThemeId())
                .setTitle("打开外部链接？")
                .setMessage(target)
                .setPositiveButton("打开") { _, _ -> openInBrowser(target) }
                .setNegativeButton("取消", null)
                .show()
        } catch (t: Throwable) {
            Log.w(TAG, "external confirm dialog failed", t)
        }
    }

    private fun openInBrowser(target: String) {
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(target)))
        } catch (t: Throwable) {
            Log.w(TAG, "open external link failed", t)
            Toast.makeText(this, "无法打开链接", Toast.LENGTH_SHORT).show()
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        dismissMoreMenu()
        // 旋转 / 折叠屏 / 键盘变化后，收起态要重新按新宽度与 inset 贴底。
        root.post { applyInsetsToViews() }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && ::sheet.isInitialized) {
            applySystemBarIcons()
        }
    }

    /** 返回键：菜单打开先关菜单；WebView 历史可回退且未折叠 → 回退；未折叠 → 折叠；否则关闭。 */
    private fun handleBack() {
        if (menuOverlay != null) {
            dismissMoreMenu()
            return
        }
        val currentWeb = web
        if (currentWeb != null && currentWeb.canGoBack() && !collapsed) {
            currentWeb.goBack()
            return
        }
        if (!collapsed) {
            collapse()
            return
        }
        requestClose()
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK) {
            handleBack()
            return true
        }
        return super.onKeyDown(keyCode, event)
    }

    override fun onPause() {
        super.onPause()
        web?.onPause()
    }

    override fun onResume() {
        super.onResume()
        web?.onResume()
    }

    override fun onDestroy() {
        enterAnimator?.cancel()
        enterAnimator = null
        heightAnimator?.cancel()
        heightAnimator = null
        headerColorAnimator?.cancel()
        headerColorAnimator = null
        dismissMoreMenu()
        if (current === this) {
            current = null
        }
        val closed = session
        val currentWeb = web
        if (currentWeb != null) {
            if (::sheet.isInitialized) {
                sheet.removeView(currentWeb)
            }
            currentWeb.destroy()
            web = null
        }
        super.onDestroy()
        safeClosed(closed)
    }

    /** 页面侧 IPC：把旧示例 / 自定义页面的 window.ipc.postMessage 转成 Rust 回调。 */
    private inner class NativeBridge {
        @JavascriptInterface
        fun post(json: String?) {
            safePageMessage(session, json ?: "")
        }
    }

    /**
     * 官方 Telegram WebApp SDK 的 window.TelegramWebviewProxy 出口：
     * postEvent(eventType, eventData) → 封装成 bridge.rs 的 ["eventType","eventDataJson"]。
     */
    private inner class WebViewProxy {
        @JavascriptInterface
        fun postEvent(eventType: String?, eventData: String?) {
            val name = eventType ?: return
            if (name.isEmpty()) return
            val payload = JSONArray().put(name).put(eventData ?: "{}")
            safePageMessage(session, payload.toString())
        }
    }

    /** 线性图标按钮：24dp 矢量图标 + 48dp 触控区 + 圆形水波纹，颜色随标题栏前景色更新。 */
    private fun iconButton(iconRes: Int, description: String): ImageView {
        val button = ImageView(this)
        button.setImageResource(iconRes)
        button.scaleType = ImageView.ScaleType.CENTER
        button.setPadding(dp(12), dp(12), dp(12), dp(12))
        button.imageTintList = ColorStateList.valueOf(currentHeaderFg)
        button.background = circularRipple(currentHeaderFg)
        button.contentDescription = description
        button.isClickable = true
        button.isFocusable = true
        return button
    }

    /**
     * 按资源名取 drawable：出包链路只有 aapt2 + kotlinc，不生成 R.java；
     * 图标文件仍在 `packaging/android/res/drawable/ic_miniapp_*.xml`，由 aapt2 编进 APK。
     */
    private fun iconId(name: String): Int =
        resources.getIdentifier(name, "drawable", packageName)

    private fun dp(value: Int): Int = Math.round(value * resources.displayMetrics.density)
}
