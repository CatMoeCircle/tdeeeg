package com.catmoecircle.tdeeeg

import android.content.Context
import android.graphics.Color
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection

/**
 * Android 输入法桥的编辑目标。
 *
 * winit 0.30 的 Android 后端（android-activity NativeActivity）只处理原生 KeyEvent，
 * 没有把 InputConnection 的文本提交转给 Rust。软键盘在有输入连接时走
 * setComposingText / commitText，字母、词语、中文候选和自动纠错都不会产生
 * KeyEvent——表现就是数字（部分输入法会退化发按键事件）能打，字母 / 中文打不出来。
 *
 * 这里在窗口里挂一个 1×1 的透明可聚焦 View，由 TdeeegActivity 在 TextEdit 获得焦点时
 * 让它拿到焦点；系统输入法就会把 InputConnection 连到它身上。所有编辑操作经 JNI
 * 交给 Rust（src/app_lifecycle.rs），由 Rust 注入 egui 的输入事件。
 */
internal class ImeBridgeView(context: Context) : View(context) {
    init {
        isFocusable = true
        isFocusableInTouchMode = true
        setBackgroundColor(Color.TRANSPARENT)
        importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE
        // 不要让输入法在横屏时弹全屏提取框（我们自己在画布上画输入框），也不要抢占
        // 回车键做 Search / Go —— 统一把回车交给 egui，由页面决定发送还是换行。
        outAttrs.imeOptions = EditorInfo.IME_ACTION_NONE or
            EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_FULLSCREEN
        return BridgeInputConnection()
    }

    /**
     * 把 InputConnection 的编辑操作转给 Rust，并让 BaseInputConnection 自己的影子
     * 缓冲区保持同步（输入法通过 getTextBeforeCursor 等查询时会用到）。
     */
    private inner class BridgeInputConnection :
        BaseInputConnection(this@ImeBridgeView, true) {
        private var composing = false
        private var lastComposing = ""

        override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
            val value = text?.toString().orEmpty()
            updateComposing(value)
            super.setComposingText(value, newCursorPosition)
            return true
        }

        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            val value = text?.toString().orEmpty()
            val wasComposing = composing || lastComposing.isNotEmpty()
            composing = false
            lastComposing = ""
            if (value.isEmpty()) {
                if (wasComposing) nativePreedit("")
            } else if (value == "\n" || value == "\r" || value == "\r\n") {
                if (wasComposing) nativePreedit("")
                nativeEnter()
            } else {
                // egui 的 IME Commit 会先清掉当前预编辑区间再插入提交文本，无需先发 Preedit("")。
                nativeCommit(value)
            }
            super.commitText(value, newCursorPosition)
            return true
        }

        override fun finishComposingText(): Boolean {
            if (composing || lastComposing.isNotEmpty()) {
                val value = lastComposing
                composing = false
                lastComposing = ""
                if (value.isEmpty()) nativePreedit("") else nativeCommit(value)
            }
            super.finishComposingText()
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            if (composing && beforeLength > 0 && afterLength == 0) {
                updateComposing(lastComposing.dropLast(beforeLength))
            } else {
                sendDeletes(beforeLength, afterLength, codePoints = false)
            }
            super.deleteSurroundingText(beforeLength, afterLength)
            return true
        }

        override fun deleteSurroundingTextInCodePoints(
            beforeLength: Int,
            afterLength: Int,
        ): Boolean {
            if (composing && beforeLength > 0 && afterLength == 0) {
                updateComposing(dropLastCodePoints(lastComposing, beforeLength))
            } else {
                sendDeletes(beforeLength, afterLength, codePoints = true)
            }
            super.deleteSurroundingTextInCodePoints(beforeLength, afterLength)
            return true
        }

        override fun performEditorAction(actionCode: Int): Boolean {
            if (composing || lastComposing.isNotEmpty()) {
                finishComposingText()
            }
            nativeEnter()
            return true
        }

        override fun sendKeyEvent(event: KeyEvent?): Boolean {
            if (event == null || event.action != KeyEvent.ACTION_DOWN) {
                return true
            }
            when (event.keyCode) {
                KeyEvent.KEYCODE_DEL -> {
                    if (composing || lastComposing.isNotEmpty()) {
                        updateComposing(dropLastCodePoints(lastComposing, 1))
                    } else {
                        nativeDeleteBefore(1)
                    }
                }
                KeyEvent.KEYCODE_FORWARD_DEL -> {
                    if (!composing && lastComposing.isEmpty()) nativeDeleteAfter(1)
                }
                KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> {
                    if (composing || lastComposing.isNotEmpty()) finishComposingText()
                    nativeEnter()
                }
                KeyEvent.KEYCODE_DPAD_LEFT -> nativeKey(KEY_LEFT)
                KeyEvent.KEYCODE_DPAD_RIGHT -> nativeKey(KEY_RIGHT)
                KeyEvent.KEYCODE_DPAD_UP -> nativeKey(KEY_UP)
                KeyEvent.KEYCODE_DPAD_DOWN -> nativeKey(KEY_DOWN)
                KeyEvent.KEYCODE_MOVE_HOME -> nativeKey(KEY_HOME)
                KeyEvent.KEYCODE_MOVE_END -> nativeKey(KEY_END)
                KeyEvent.KEYCODE_TAB -> nativeKey(KEY_TAB)
                KeyEvent.KEYCODE_ESCAPE -> nativeKey(KEY_ESCAPE)
                else -> {
                    val codePoint = event.unicodeChar
                    if (codePoint != 0) {
                        nativeCommit(String(Character.toChars(codePoint)))
                    }
                }
            }
            return true
        }

        private fun updateComposing(value: String) {
            composing = value.isNotEmpty()
            lastComposing = value
            nativePreedit(value)
        }

        private fun sendDeletes(beforeLength: Int, afterLength: Int, codePoints: Boolean) {
            if (beforeLength > 0 || afterLength > 0) {
                nativeDeleteSurrounding(beforeLength, afterLength, codePoints)
            }
        }

        private fun dropLastCodePoints(text: String, count: Int): String {
            if (count <= 0 || text.isEmpty()) return text
            val total = text.codePointCount(0, text.length)
            val keep = (total - count).coerceAtLeast(0)
            if (keep == 0) return ""
            return text.substring(0, text.offsetByCodePoints(0, keep))
        }
    }

    // Rust 侧：src/app_lifecycle.rs 的 Java_com_catmoecircle_tdeeeg_ImeBridgeView_native*。
    private external fun nativeCommit(text: String)
    private external fun nativePreedit(text: String)
    private external fun nativeDeleteBefore(count: Int)
    private external fun nativeDeleteAfter(count: Int)
    private external fun nativeDeleteSurrounding(beforeLength: Int, afterLength: Int, codePoints: Boolean)
    private external fun nativeEnter()
    private external fun nativeKey(code: Int)

    private companion object {
        // 与 src/app_lifecycle.rs 的 android_ime_event_to_egui 一一对应。
        const val KEY_LEFT = 0
        const val KEY_RIGHT = 1
        const val KEY_UP = 2
        const val KEY_DOWN = 3
        const val KEY_HOME = 4
        const val KEY_END = 5
        const val KEY_TAB = 6
        const val KEY_ESCAPE = 7
    }
}
