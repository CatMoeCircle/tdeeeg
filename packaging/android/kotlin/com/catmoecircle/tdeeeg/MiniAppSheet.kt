package com.catmoecircle.tdeeeg

import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.ValueAnimator
import android.app.Activity
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Insets
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.text.TextUtils
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.TextView

/**
 * Mini App 宿主面板：底部可折叠的 WebView 抽屉。
 *
 * 形态：X + 机器人名 + 折叠箭头 + 三点菜单，圆角白底。
 *
 * 为什么是独立 Activity 而不是把 WebView 塞进 NativeActivity：
 * NativeActivity 的渲染面是 SurfaceView，View（WebView）与 SurfaceView 的层级 / 裁剪
 * 在 Android 上不可靠；独立 Activity 自带窗口与输入分发，稳定得多。
 *
 * 与 Rust 的契约（静态方法 / 静态 native 回调，不依赖实例引用）：
 *   Rust → Kotlin（类名 com/catmoecircle/tdeeeg/MiniAppSheet，全部 @JvmStatic）：
 *     open(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V
 *     eval(Ljava/lang/String;)V / reload()V / close()V / isOpen()Z
 *   Kotlin → Rust：onPageMessage(session, json) / onClosed(session) / onNavigation(session, url)
 *     Kotlin 没有类级静态成员，三个 native 回调落在伴生对象上，JNI 导出符号因此带 Companion：
 *       Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onPageMessage
 *       Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onClosed
 *       Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onNavigation
 *     （'$' 在 JNI 短名里转义成 "_00024"）。Rust 侧接线时按这组符号导出同名函数。
 * 页面 → 宿主走 window.ipc.postMessage（注入脚本时垫一层转到 tdeeegNative 接口），
 * 宿主 → 页面走 evaluateJavascript。
 */
class MiniAppSheet : Activity() {

    private var session: Long = 0L

    private lateinit var sheet: LinearLayout
    private var web: WebView? = null

    private lateinit var titleView: TextView
    private lateinit var collapseButton: TextView

    private var headerHeightPx: Int = 0

    /** 展开时的实际高度（首次拿到窗口高度后填），折叠动画用它做终点。 */
    private var expandedHeightPx: Int = -1

    private var collapsed: Boolean = false
    private var dark: Boolean = false

    companion object {
        private const val EXTRA_URL = "url"
        private const val EXTRA_TITLE = "title"
        private const val EXTRA_BOT = "bot"
        private const val EXTRA_SESSION = "session"

        /** 注入页面的 IPC 垫片：把 ipc.postMessage 接到 tdeeegNative。 */
        private const val IPC_SHIM =
            "window.ipc=window.ipc||{postMessage:function(s){tdeeegNative.post(s);}};"

        /** 当前面板（同时只允许一个 Mini App）。 */
        @Volatile
        private var current: MiniAppSheet? = null

        // ── Rust → Kotlin 入口（静态，Rust 侧 JNI 只需类名 + 签名）──────────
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

        // ── Kotlin → Rust 回调（Rust 侧导出 Companion 前缀的同名符号）────────
        private external fun onPageMessage(session: Long, json: String)

        private external fun onClosed(session: Long)

        private external fun onNavigation(session: Long, url: String)

        private fun safePageMessage(session: Long, json: String) {
            try {
                onPageMessage(session, json)
            } catch (ignored: Throwable) {
                // Rust 侧还没接线时不崩（面板仍可独立测试）
            }
        }

        private fun safeClosed(session: Long) {
            try {
                onClosed(session)
            } catch (ignored: Throwable) {
            }
        }

        private fun safeNavigation(session: Long, url: String) {
            try {
                onNavigation(session, url)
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
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
        window.statusBarColor = Color.TRANSPARENT
        window.navigationBarColor = Color.TRANSPARENT

        val launch = intent
        val url = launch.getStringExtra(EXTRA_URL)
        val title = launch.getStringExtra(EXTRA_TITLE)
        val bot = launch.getStringExtra(EXTRA_BOT)
        session = launch.getLongExtra(EXTRA_SESSION, 0L)

        buildUi()
        applyLaunch(url ?: "", title ?: "", bot ?: "", session)
    }

    private fun buildUi() {
        headerHeightPx = dp(56)

        val root = FrameLayout(this)
        // 抽屉拉开时背后压暗（不拦截点击——点遮罩即折叠）
        root.setBackgroundColor(if (dark) 0x88000000.toInt() else 0x33000000.toInt())
        root.setOnClickListener { collapse() }

        sheet = LinearLayout(this)
        sheet.orientation = LinearLayout.VERTICAL
        sheet.background = roundedSheet(if (dark) 0xFF1C1C1E.toInt() else 0xFFFFFFFF.toInt())

        // 头部：X（左） 标题（中） 折叠箭头 + 三点（右）
        val header = LinearLayout(this)
        header.orientation = LinearLayout.HORIZONTAL
        header.gravity = Gravity.CENTER_VERTICAL
        header.setPadding(dp(4), 0, dp(4), 0)

        val closeButton = iconButton("✕", "关闭")
        closeButton.setOnClickListener { finish() }
        header.addView(closeButton, LinearLayout.LayoutParams(dp(48), dp(48)))

        titleView = TextView(this)
        titleView.setTextColor(if (dark) 0xFFFFFFFF.toInt() else 0xFF000000.toInt())
        titleView.textSize = 17f
        titleView.typeface = Typeface.DEFAULT_BOLD
        titleView.isSingleLine = true
        titleView.ellipsize = TextUtils.TruncateAt.END
        titleView.gravity = Gravity.CENTER
        header.addView(
            titleView,
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
        )

        collapseButton = iconButton("⌄", "折叠")
        collapseButton.setOnClickListener { if (collapsed) expand() else collapse() }
        header.addView(collapseButton, LinearLayout.LayoutParams(dp(48), dp(48)))

        val menuButton = iconButton("⋮", "更多")
        menuButton.setOnClickListener { anchor -> showMenu(anchor) }
        header.addView(menuButton, LinearLayout.LayoutParams(dp(48), dp(48)))

        sheet.addView(
            header,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, headerHeightPx),
        )

        val divider = View(this)
        divider.setBackgroundColor(if (dark) 0x1FFFFFFF.toInt() else 0x1F000000.toInt())
        sheet.addView(
            divider,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(1)),
        )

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
        wv.setBackgroundColor(if (dark) 0xFF1C1C1E.toInt() else 0xFFFFFFFF.toInt())

        // 页面 → 宿主：注入脚本前先垫一层 window.ipc，让 bridge.rs 里现成的
        // ipc.postMessage 路径直接可用，不用改 JS 桥。
        wv.addJavascriptInterface(NativeBridge(), "tdeeegNative")
        wv.webViewClient = object : WebViewClient() {
            override fun onPageStarted(view: WebView?, url: String?, icon: Bitmap?) {
                view?.evaluateJavascript(IPC_SHIM, null)
            }

            override fun shouldOverrideUrlLoading(
                view: WebView?,
                request: WebResourceRequest?,
            ): Boolean {
                val uri = request?.url ?: return false
                val scheme = uri.scheme ?: ""
                if (scheme.startsWith("tdeeeg-ipc")) {
                    val payload = uri.getQueryParameter("m") ?: uri.encodedQuery
                    if (payload != null) {
                        safePageMessage(session, Uri.decode(payload))
                    }
                    return true
                }
                if (scheme != "http" && scheme != "https") {
                    // tg:// / mailto: 之类交给宿主决定（Rust 侧再按 policy 打开外部）
                    safeNavigation(session, uri.toString())
                    return true
                }
                return false // http(s) 留在面板里
            }

            override fun onPageFinished(view: WebView?, url: String?) {
                view?.evaluateJavascript(IPC_SHIM, null)
            }
        }
        wv.webChromeClient = object : WebChromeClient() {
            override fun onPermissionRequest(request: PermissionRequest?) {
                // Mini App 目前不给摄像头/麦克风
                request?.deny()
            }
        }
        sheet.addView(wv, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))

        // 用 MATCH_PARENT 而不是屏幕像素高度：屏幕高度含状态栏/导航栏，
        // 直接用会把抽屉顶到窗口外面，头部被裁掉（真机上表现为整屏黑、只剩内容区）。
        val sheetParams = FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.MATCH_PARENT,
        )
        sheetParams.gravity = Gravity.BOTTOM
        root.addView(sheet, sheetParams)

        // 半透明主题下窗口是整屏（含状态栏/手势条区域）：把内容垫到状态栏下面，
        // 否则头部会被状态栏压住（真机上表现为「只有页面、没有标题栏」）。
        root.setOnApplyWindowInsetsListener { _, insets ->
            val top: Int
            val bottom: Int
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val bars: Insets = insets.getInsets(
                    WindowInsets.Type.statusBars() or WindowInsets.Type.navigationBars(),
                )
                top = bars.top
                bottom = bars.bottom
            } else {
                top = insets.systemWindowInsetTop
                bottom = insets.systemWindowInsetBottom
            }
            sheet.setPadding(0, top, 0, bottom)
            insets
        }

        setContentView(root)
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

    private fun showMenu(anchor: View) {
        val menu = PopupMenu(this, anchor)
        menu.menu.add(0, 1, 0, "重新加载页面")
        menu.menu.add(0, 2, 1, "使用条款")
        menu.menu.add(0, 3, 2, "举报")
        menu.setOnMenuItemClickListener { item ->
            when (item.itemId) {
                1 -> {
                    web?.reload()
                    true
                }
                2 -> {
                    safeNavigation(session, "https://telegram.org/tos/bot-developers")
                    true
                }
                3 -> {
                    safeNavigation(session, "https://telegram.org/faq#q-how-do-i-report-a-bot")
                    true
                }
                else -> false
            }
        }
        menu.show()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!::sheet.isInitialized) {
            return
        }
        if (hasFocus && expandedHeightPx < 0 && sheet.height > 0) {
            expandedHeightPx = sheet.height
        }
        // 真机排查用：把关键控件的实测尺寸打进 logcat
        if (hasFocus && sheet.childCount > 0) {
            val header = sheet.getChildAt(0)
            val currentWeb = web
            Log.i(
                "MiniAppSheet",
                "sheet=" + sheet.width + "x" + sheet.height +
                    " paddingTop=" + sheet.paddingTop +
                    " header=" + header.width + "x" + header.height +
                    " title=" + titleView.text +
                    " web=" + (currentWeb?.width ?: 0) + "x" + (currentWeb?.height ?: 0),
            )
        }
    }

    private fun collapse() {
        if (collapsed) {
            return
        }
        if (expandedHeightPx < 0 && sheet.height > 0) {
            expandedHeightPx = sheet.height
        }
        collapsed = true
        // 折叠高度 = 头部高度 + 上下 inset：sheet 的 paddingTop 是状态栏留白，
        // 只留 56dp 的话头部会被 padding 顶出可视区（折叠后看不到 × / 箭头，展不回来）。
        val collapsedHeight = headerHeightPx + sheet.paddingTop + sheet.paddingBottom
        animateHeight(
            if (expandedHeightPx > 0) expandedHeightPx else sheet.height,
            collapsedHeight,
        )
        collapseButton.text = "⌃"
        web?.visibility = View.INVISIBLE
    }

    private fun expand() {
        if (!collapsed) {
            return
        }
        collapsed = false
        web?.visibility = View.VISIBLE
        val target = if (expandedHeightPx > 0) expandedHeightPx else sheet.height
        animateHeight(headerHeightPx + sheet.paddingTop + sheet.paddingBottom, target)
        collapseButton.text = "⌄"
    }

    private fun animateHeight(from: Int, to: Int) {
        val animator = ValueAnimator.ofInt(from, to)
        animator.duration = 180
        animator.addUpdateListener { animation ->
            val params = sheet.layoutParams
            params.height = animation.animatedValue as Int
            sheet.layoutParams = params
        }
        // 展开结束后改回 MATCH_PARENT：之后旋转 / 键盘弹出时高度能自适应
        if (!collapsed) {
            animator.addListener(object : AnimatorListenerAdapter() {
                override fun onAnimationEnd(animation: Animator) {
                    val params = sheet.layoutParams
                    params.height = ViewGroup.LayoutParams.MATCH_PARENT
                    sheet.layoutParams = params
                }
            })
        }
        animator.start()
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK) {
            val currentWeb = web
            if (currentWeb != null && currentWeb.canGoBack() && !collapsed) {
                currentWeb.goBack()
                return true
            }
            if (!collapsed) {
                collapse()
                return true
            }
            finish()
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

    /** 页面侧 IPC：把 bridge.rs 的 ipc.postMessage 转成 Rust 回调。 */
    private inner class NativeBridge {
        @JavascriptInterface
        fun post(json: String?) {
            safePageMessage(session, json ?: "")
        }
    }

    /** 图标按钮：直接用字形画（不引入任何 drawable / 图标资源）。 */
    private fun iconButton(glyph: String, description: String): TextView {
        val button = TextView(this)
        button.text = glyph
        button.textSize = 20f
        button.setTextColor(if (dark) 0xFFFFFFFF.toInt() else 0xFF000000.toInt())
        button.gravity = Gravity.CENTER
        button.contentDescription = description
        button.isClickable = true
        button.isFocusable = true
        button.setBackgroundColor(Color.TRANSPARENT)
        return button
    }

    private fun roundedSheet(color: Int): GradientDrawable {
        val drawable = GradientDrawable()
        drawable.setColor(color)
        val radius = dp(20).toFloat()
        drawable.cornerRadii = floatArrayOf(radius, radius, radius, radius, 0f, 0f, 0f, 0f)
        return drawable
    }

    private fun dp(value: Int): Int = Math.round(value * resources.displayMetrics.density)
}
