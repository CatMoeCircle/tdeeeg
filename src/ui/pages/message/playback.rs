//! Real playback snapshot shared by message audio, voice and video widgets.
use eframe::egui::{Context, Id};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Snapshot {
    pub message_id: u64,
    /// 同一消息内的播放来源：普通语音 / 音频等于消息 id，富文本语音条等于块 key。
    pub source_key: u64,
    pub playing: bool,
    pub position_ms: i64,
    pub duration_ms: i64,
}

impl Snapshot {
    /// 这份快照是不是当前控件的播放来源。
    ///
    /// 富文本一条消息可能有多条语音，只用消息 id 会把另一条语音的进度画到本块上。
    pub fn matches(self, message_id: u64, source_key: u64) -> bool {
        self.message_id == message_id && self.source_key == source_key
    }

    /// Playback ratio in 0..=1. Unknown duration stays at zero instead of
    /// manufacturing progress from wall-clock time.
    pub fn ratio(self) -> f32 {
        if self.duration_ms <= 0 {
            0.0
        } else {
            (self.position_ms.max(0) as f32 / self.duration_ms as f32).clamp(0.0, 1.0)
        }
    }
}
pub fn set(ctx: &Context, snapshot: Option<Snapshot>) {
    ctx.data_mut(|data| data.insert_temp(Id::unique("tdeeeg-real-playback"), snapshot));
}
pub fn get(ctx: &Context) -> Option<Snapshot> {
    ctx.data(|data| {
        data.get_temp::<Option<Snapshot>>(Id::unique("tdeeeg-real-playback"))
            .flatten()
    })
}
