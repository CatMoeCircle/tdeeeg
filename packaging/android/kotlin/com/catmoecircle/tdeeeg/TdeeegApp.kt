package com.catmoecircle.tdeeeg

import android.app.Activity
import android.app.Application
import android.os.Bundle

/**
 * 进程级入口（AndroidManifest 的 application.name）。
 *
 * 视频解码使用静态链接进 `libtdeeeg_lib.so` 的 FFmpeg（libav*）；
 * MediaCodec 硬解由 FFmpeg 通过 NDK 的 AMediaCodec 接口调用，不需要 Java 侧配合，
 * 也不需要 native-lib-dir 交接文件。
 *
 * 这里只做两件事：
 *   1. 给系统媒体会话（MediaPlaybackSession）注入 Application Context；
 *   2. 把应用整体的前后台切换转给 Rust（ActivityLifecycleCallbacks → native）：
 *      所有 Activity 都 stop 了 = 应用进入后台，Rust 侧把正在播的视频原地暂停，
 *      回到前台后保持暂停；音乐则由系统媒体会话接管，继续后台播放。
 *
 * 为什么用 Application 的回调而不是改 NativeActivity：Activity 是系统类
 * （android.app.NativeActivity），Manifest 直接引用它；Application 的
 * registerActivityLifecycleCallbacks 能观察到进程里所有 Activity（NativeActivity、
 * MiniAppSheet）的 start/stop，且不需要任何 Java 胶水层。计数归零才通知后台，
 * 所以 NativeActivity 上面盖一个 MiniAppSheet 不会被当成「应用退到后台」。
 */
class TdeeegApp : Application() {
    /** 已 start、还没 stop 的 Activity 数。归零 = 应用整体退到后台。 */
    private var startedActivities = 0

    override fun onCreate() {
        super.onCreate()
        // 让 Kotlin 侧声明的 native 方法（TdeeegActivity / TdeeegApp）能解析到 Rust 符号：
        // 系统 NativeActivity 加载的 .so 挂在框架类加载器下，应用类加载器的 native 方法
        // 默认查不到（真机上表现为 UnsatisfiedLinkError）；这里用应用类加载器预先 load 一次。
        // 同一个 APK 里的 .so 只会映射一份，android_main 里的 Rust 状态与这里的 JNI 调用是同一份。
        try {
            System.loadLibrary("tdeeeg_lib")
        } catch (t: Throwable) {
            android.util.Log.w("TdeeegApp", "preload libtdeeeg_lib failed: $t")
        }
        // 系统媒体会话要用 Context 建 MediaSession / NotificationChannel / 启动前台服务。
        MediaPlaybackSession.attach(this)
        // 把 MediaPlaybackSession 的 Class 对象交给 Rust 缓存成全局引用：
        // android_main / 后台音乐 worker 都是原生线程，JNI FindClass 默认走系统类加载器，
        // 找不到 APK 里的应用类；由 Application 直接把已经加载好的 Class 传过去最可靠。
        try {
            if (nativeOnMediaBridgeAttached(MediaPlaybackSession::class.java)) {
                android.util.Log.i("TdeeegApp", "media bridge class cached")
            } else {
                android.util.Log.w("TdeeegApp", "cache media bridge class returned false")
            }
        } catch (t: Throwable) {
            android.util.Log.w("TdeeegApp", "register media bridge class failed: $t")
        }
        // 把 TdeeegActivity 的 Class 交给 Rust 缓存：系统栏图标明暗 / 原生返回键结束 Activity
        // 都从原生线程调用它的静态方法，FindClass 默认找不到应用类。
        try {
            if (!nativeOnActivityClassAttached(TdeeegActivity::class.java)) {
                android.util.Log.w("TdeeegApp", "cache activity class returned false")
            }
        } catch (t: Throwable) {
            android.util.Log.w("TdeeegApp", "register activity class failed: $t")
        }
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: Activity) {
                startedActivities += 1
                if (startedActivities == 1) {
                    callNative { nativeOnAppForeground() }
                }
            }

            override fun onActivityStopped(activity: Activity) {
                startedActivities = (startedActivities - 1).coerceAtLeast(0)
                if (startedActivities == 0) {
                    callNative { nativeOnAppBackground() }
                }
            }

            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {}
            override fun onActivityResumed(activity: Activity) {}
            override fun onActivityPaused(activity: Activity) {}
            override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) {}
            override fun onActivityDestroyed(activity: Activity) {}
        })
    }

    /**
     * 原生库已在上面 onCreate 预加载；这里仍包一层 try/catch 兜底（例如只起了别的组件、
     * 或预加载失败的极端情况），生命周期回调不能因为 JNI 异常把进程带崩。
     */
    private fun callNative(block: () -> Unit) {
        try {
            block()
        } catch (ignored: Throwable) {
            // 原生库尚未加载（例如只起了别的 Activity）：忽略。
        }
    }

    // Rust 侧：src/app_lifecycle.rs 的 Java_com_catmoecircle_tdeeeg_TdeeegApp_nativeOnApp*。
    private external fun nativeOnAppForeground()

    private external fun nativeOnAppBackground()

    // Rust 侧：src/smtc.rs 的 Java_com_catmoecircle_tdeeeg_TdeeegApp_nativeOnMediaBridgeAttached。
    private external fun nativeOnMediaBridgeAttached(bridgeClass: Class<*>): Boolean

    // Rust 侧：src/app_lifecycle.rs 的 Java_com_catmoecircle_tdeeeg_TdeeegApp_nativeOnActivityClassAttached。
    private external fun nativeOnActivityClassAttached(activityClass: Class<*>): Boolean
}
