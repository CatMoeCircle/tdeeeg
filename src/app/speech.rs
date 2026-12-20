//! 语音转文字的免费额度（TDLib `updateSpeechRecognitionTrial`）。
//!
//! 会员直接发；非会员按
//! 「本周还剩几次」决定是发请求，还是提示「已用完 + 何时重置 / 订阅 Premium」。
//! 这里做的是**入口门控**：TDLib 不认的请求照样会回错误，回包侧照旧 toast。

use serde_json::Value;

use super::App;

/// TDLib `updateSpeechRecognitionTrial` 的本地镜像。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpeechTrial {
    /// 免费额度下单条语音最长秒数（0 = 未知）。
    pub max_media_duration: i32,
    /// 每周免费次数（0 = 该账户没有免费额度，只能订阅 Premium）。
    pub weekly_count: i32,
    /// 本周还剩几次。
    pub left_count: i32,
    /// 下次额度重置的 Unix 秒（0 = 未知）。
    pub next_reset_date: i32,
    /// 是否已经收到过这条 update：没收到时不要拦请求，交给 TDLib 判。
    pub known: bool,
}

impl SpeechTrial {
    /// `updateSpeechRecognitionTrial` → 本地镜像。
    pub(crate) fn from_json(update: &Value) -> Self {
        let int = |key: &str| update.get(key).and_then(Value::as_i64).unwrap_or(0) as i32;
        Self {
            max_media_duration: int("max_media_duration"),
            weekly_count: int("weekly_count"),
            left_count: int("left_count"),
            next_reset_date: int("next_reset_date"),
            known: true,
        }
    }
}

/// 入口门控：返回 `Some(原因)` 表示这次不该发 `recognizeSpeech`，直接把原因 toast 出去。
///
/// 会员 / 状态未知 / 还有剩余次数 / 该账户没有免费额度（weekly_count == 0）都不拦：
/// 最后一种交给 TDLib 的「需要 Premium」错误回包，避免我们自己编造额度规则。
pub(crate) fn trial_block_reason(premium: bool, trial: &SpeechTrial) -> Option<String> {
    if premium || !trial.known || trial.left_count > 0 || trial.weekly_count <= 0 {
        return None;
    }
    let head = crate::i18n::tr_plural(
        "TranscriptionTrialEnd",
        "本周的 {0} 次免费语音转文字已用完。",
        i64::from(trial.weekly_count),
    );
    let tail = if trial.next_reset_date > 0 {
        crate::i18n::tr(
            "TranscriptionTrialEndWaitOrBuy",
            "额度将在 {0} 重置；订阅 **Telegram Premium** 可立即继续。",
        )
        .replace(
            "{0}",
            &crate::data::text::day_label(trial.next_reset_date as i64),
        )
    } else {
        crate::i18n::tr(
            "TranscriptionTrialEndBuy",
            "订阅 **Telegram Premium** 可继续使用。",
        )
    };
    // Toast 是纯文本宿主：语言包文案里的 ** 加粗标记要去掉。
    Some(format!("{head} {tail}").replace("**", ""))
}

/// 还剩几次免费额度时的提示（额度被用掉一次后提示剩余）。
pub(crate) fn trial_remaining_note(premium: bool, trial: &SpeechTrial) -> Option<String> {
    if premium || !trial.known || trial.left_count <= 0 {
        return None;
    }
    let text = if trial.next_reset_date > 0 {
        crate::i18n::tr_plural(
            "TranscriptionTrialLeftUntil",
            "本周还剩 {0} 次免费语音转文字，额度将在 {1} 重置。",
            i64::from(trial.left_count),
        )
        .replace(
            "{1}",
            &crate::data::text::day_label(trial.next_reset_date as i64),
        )
    } else {
        crate::i18n::tr_plural(
            "TranscriptionTrialLeft",
            "本周还剩 {0} 次免费语音转文字。",
            i64::from(trial.left_count),
        )
    };
    Some(text.replace("**", ""))
}

impl App {
    /// `updateSpeechRecognitionTrial` 落库；额度被用掉一次时提示剩余次数。
    pub(crate) fn note_speech_trial(&mut self, update: &Value) {
        let previous = self.speech_trial;
        let trial = SpeechTrial::from_json(update);
        self.speech_trial = trial;
        // 只在「额度真的少了一次」时提示，别每次发请求都弹。
        let consumed = previous.known && trial.left_count < previous.left_count;
        if consumed {
            if let Some(note) = trial_remaining_note(self.composer_premium(), &self.speech_trial) {
                crate::ui::components::toast::info(note);
            }
        }
    }
}
