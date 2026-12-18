//! 手机单栏主对话页的下拉归档入口。
//!
//! 归档位置在手机上只有「对话列表 / 隐藏」：选对话列表时入口平时收起，在主列表
//! 顶部向下拉 **足够长**（露出达到行高的 85%）并保持至少 200ms 后松手才露出；
//! 重复下拉不会重新把它拖出；列表向上滚、归档行滚出顶部后切回 `HIDDEN` 收起。

use eframe::egui::{self, Pos2, Rect};

const SNAP_HEIGHT: f32 = 0.85;
/// 避免快速轻扫误触。
const MIN_PULL_SECONDS: f64 = 0.20;
/// 跟手露出时最多占一整行高度。
const PULL_SPAN: f32 = super::ARCHIVE_ROW_H;
/// 手指滑多远才能把整行归档拉出。下拉带视差阻尼（列表跟手系数 0.45→0.25，
/// 归档区额外偏移 0.2），手指位移约为露出高度的 2.2 倍；85% 阈值约需 135pt。
const PULL_TRAVEL: f32 = PULL_SPAN * 2.2;
/// 松手后补完 / 收回动画时长。
const SETTLE_SECONDS: f32 = 0.18;
/// 手指向下移动超过这个距离才开始跟手露出。
const PULL_START: f32 = 8.0;
/// 归档行几乎完全滚出顶部时切回隐藏态，列表同时减去归档行高度避免跳动。
const OFFSCREEN_MARGIN: f32 = 4.0;

#[derive(Clone, Copy, Debug)]
struct ArchiveTouch {
    id: egui::TouchId,
    start: Pos2,
    pulling: bool,
    /// 开始跟手下拉的时刻。
    started_at: f64,
}

#[derive(Clone, Copy, Debug)]
struct RevealAnim {
    from: f32,
    to: f32,
    t: f32,
    start_time: f64,
    duration: f32,
}

/// 归档入口露出状态。
///
/// 隐藏态只有在顶部下拉足够长且保持够久才会进入已露出态；已露出态下归档行
/// 作为列表顶部的普通行存在，直到它向上滚出顶部。
#[derive(Default)]
pub struct ArchiveReveal {
    touch: Option<ArchiveTouch>,
    anim: Option<RevealAnim>,
    shown: bool,
    reveal: f32,
}

impl ArchiveReveal {
    pub fn reveal(&self) -> f32 {
        self.reveal.clamp(0.0, 1.0)
    }

    pub fn is_dragging(&self) -> bool {
        self.touch.is_some_and(|touch| touch.pulling)
    }

    #[cfg(test)]
    fn is_shown(&self) -> bool {
        self.shown
    }

    pub fn reset(&mut self) {
        self.touch = None;
        self.anim = None;
        self.shown = false;
        self.reveal = 0.0;
    }

    /// 读取本帧原始触摸事件并推进动画。
    ///
    /// `scroll_y` = 当前分组上一帧的滚动偏移（`None` 表示刚切分组、偏移还不可信）。
    /// 返回 `true` 表示本帧刚把已露出的归档行收回（列表需要扣除归档行高度补偿滚动）。
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        list_rect: Rect,
        header_bottom: f32,
        scroll_y: Option<f32>,
        enabled: bool,
    ) -> bool {
        let now = ctx.input(|input| input.time);
        let at_top = scroll_y.is_some_and(|y| y <= 0.5);
        if !enabled {
            // 暂时不显示（切分组 / 搜索 / 进会话等）：取消进行中的手势，但已露出态
            self.touch = None;
            self.anim = None;
            self.reveal = if self.shown { 1.0 } else { 0.0 };
            return false;
        }
        self.advance_anim(now);

        // 已露出：入口就是列表顶部的普通行，重复下拉不再参与露出手势；
        // 但一旦它向上滚出顶部，就收起并让调用方
        // 扣掉归档行高度，回到「顶部隐藏、需要重新下拉」的状态。
        if self.shown {
            if scroll_y.is_some_and(|y| y > PULL_SPAN - OFFSCREEN_MARGIN) {
                self.shown = false;
                self.anim = None;
                self.reveal = 0.0;
                return true;
            }
            if self.anim.is_some() {
                ctx.request_repaint();
            }
            return false;
        }

        ctx.input(|input| {
            for event in &input.events {
                let egui::Event::Touch { id, phase, pos, .. } = event else {
                    continue;
                };
                match phase {
                    egui::TouchPhase::Start => {
                        if self.touch.is_none()
                            && at_top
                            && list_rect.contains(*pos)
                            && pos.y >= header_bottom
                        {
                            self.touch = Some(ArchiveTouch {
                                id: *id,
                                start: *pos,
                                pulling: false,
                                started_at: now,
                            });
                        }
                    }
                    egui::TouchPhase::Move => {
                        let Some(touch) = &mut self.touch else {
                            continue;
                        };
                        if touch.id != *id {
                            continue;
                        }
                        let dx = pos.x - touch.start.x;
                        let dy = pos.y - touch.start.y;
                        if !touch.pulling {
                            if dy <= -10.0 {
                                // 手指向上：这是普通列表滚动，不再候选下拉。
                                self.touch = None;
                                continue;
                            }
                            if dx.abs() > 12.0 && dx.abs() > dy.abs() {
                                // 横向整页切换手势，不抢。
                                self.touch = None;
                                continue;
                            }
                            if dy >= PULL_START && dy > dx.abs() * 1.2 {
                                touch.pulling = true;
                                touch.started_at = now;
                                self.anim = None;
                            }
                        }
                        if touch.pulling {
                            let dist = (pos.y - touch.start.y).max(0.0);
                            self.reveal = (dist / PULL_TRAVEL).clamp(0.0, 1.0);
                        }
                    }
                    egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                        let Some(touch) = self.touch else {
                            continue;
                        };
                        if touch.id != *id {
                            continue;
                        }
                        self.touch = None;
                        if touch.pulling {
                            let dist = pos.y - touch.start.y;
                            let progress = (dist / PULL_TRAVEL).clamp(0.0, 1.0);
                            let held = now - touch.started_at >= MIN_PULL_SECONDS;
                            let keep =
                                *phase == egui::TouchPhase::End && progress >= SNAP_HEIGHT && held;
                            if keep {
                                self.shown = true;
                            }
                            self.start_anim(if keep { 1.0 } else { 0.0 }, now);
                        }
                    }
                }
            }
        });

        if self.anim.is_some() || self.is_dragging() {
            ctx.request_repaint();
        }
        false
    }

    fn start_anim(&mut self, to: f32, now: f64) {
        if (to - self.reveal).abs() <= 0.001 {
            self.reveal = to;
            self.anim = None;
            return;
        }
        self.anim = Some(RevealAnim {
            from: self.reveal,
            to,
            t: self.reveal,
            start_time: now,
            duration: SETTLE_SECONDS,
        });
    }

    fn advance_anim(&mut self, now: f64) {
        let Some(anim) = &mut self.anim else {
            return;
        };
        let p = (((now - anim.start_time) as f32) / anim.duration).clamp(0.0, 1.0);
        let eased = p * p * (3.0 - 2.0 * p);
        anim.t = anim.from + (anim.to - anim.from) * eased;
        self.reveal = anim.t;
        if p >= 1.0 {
            self.reveal = anim.to;
            self.anim = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(phase: egui::TouchPhase, pos: Pos2) -> egui::Event {
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(3),
            phase,
            pos,
            force: None,
        }
    }

    fn run(
        ctx: &egui::Context,
        reveal: &mut ArchiveReveal,
        events: Vec<egui::Event>,
        now: f64,
        scroll_y: Option<f32>,
    ) -> bool {
        let mut collapsed = false;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(390.0, 780.0))),
                time: Some(now),
                events,
                ..Default::default()
            },
            |_| {
                collapsed = reveal.update(
                    ctx,
                    Rect::from_min_max(Pos2::new(0.0, 100.0), Pos2::new(390.0, 700.0)),
                    100.0,
                    scroll_y,
                    true,
                );
            },
        );
        out.textures_delta.clear();
        collapsed
    }

    fn pos(y: f32) -> Pos2 {
        Pos2::new(180.0, y)
    }

    /// 在顶部完成一次从 `from_y` 到 `to_y` 的下拉，持续时间 `hold`，然后松手。
    fn pull_and_release(
        ctx: &egui::Context,
        reveal: &mut ArchiveReveal,
        from_y: f32,
        to_y: f32,
        start_at: f64,
        hold: f64,
    ) {
        let _ = run(
            ctx,
            reveal,
            vec![touch(egui::TouchPhase::Start, pos(from_y))],
            start_at,
            Some(0.0),
        );
        let _ = run(
            ctx,
            reveal,
            vec![touch(egui::TouchPhase::Move, pos(from_y + 10.0))],
            start_at + 0.02,
            Some(0.0),
        );
        let _ = run(
            ctx,
            reveal,
            vec![touch(egui::TouchPhase::Move, pos(to_y))],
            start_at + hold,
            Some(0.0),
        );
        let end_at = start_at + hold + 0.01;
        let _ = run(
            ctx,
            reveal,
            vec![touch(egui::TouchPhase::End, pos(to_y))],
            end_at,
            Some(0.0),
        );
    }

    #[test]
    fn long_pull_at_top_reveals_archive_after_release() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut reveal = ArchiveReveal::default();
        // 下拉 140pt：露出约 88%（≥ 85%），且从开始下拉到松手超过 200ms。
        pull_and_release(&ctx, &mut reveal, 200.0, 340.0, 0.0, 0.30);
        assert!(reveal.is_shown(), "达到阈值并保持够久后应进入已露出");
        assert!(!reveal.is_dragging());
        let _ = run(&ctx, &mut reveal, vec![], 0.70, Some(0.0));
        assert!((reveal.reveal() - 1.0).abs() < 0.001, "松手后应完全露出");
    }

    #[test]
    fn short_pull_snaps_back_and_scrolled_list_does_not_open() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut reveal = ArchiveReveal::default();
        // 只拉 120pt（露出约 76% < 85%），即使保持够久也不露出。
        pull_and_release(&ctx, &mut reveal, 200.0, 320.0, 0.0, 0.30);
        assert!(!reveal.is_shown(), "未达到 85% 露出不应显示");
        let _ = run(&ctx, &mut reveal, vec![], 0.70, Some(0.0));
        assert!(reveal.reveal() < 0.001, "拉得不够会弹回");

        // 列表不在顶部时向下拉不触发。
        let _ = run(
            &ctx,
            &mut reveal,
            vec![touch(egui::TouchPhase::Start, pos(250.0))],
            0.80,
            Some(500.0),
        );
        let _ = run(
            &ctx,
            &mut reveal,
            vec![touch(egui::TouchPhase::Move, pos(340.0))],
            1.10,
            Some(500.0),
        );
        assert!(reveal.reveal() < 0.001);
        assert!(!reveal.is_shown());
    }

    #[test]
    fn quick_pull_shorter_than_min_time_snaps_back() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut reveal = ArchiveReveal::default();
        pull_and_release(&ctx, &mut reveal, 200.0, 340.0, 0.0, 0.10);
        assert!(!reveal.is_shown(), "快速轻扫不应露出归档");
        let _ = run(&ctx, &mut reveal, vec![], 0.50, Some(0.0));
        assert!(reveal.reveal() < 0.001, "未保持够久应弹回");
    }

    #[test]
    fn revealed_archive_is_sticky_on_second_pull_then_collapses_when_scrolled_off() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut reveal = ArchiveReveal::default();
        pull_and_release(&ctx, &mut reveal, 200.0, 340.0, 0.0, 0.30);
        let _ = run(&ctx, &mut reveal, vec![], 0.70, Some(0.0));
        assert!(reveal.is_shown());
        assert!((reveal.reveal() - 1.0).abs() < 0.001);

        // 再次在顶部下拉：不能把已露出的归档行从 0 重新拖出 / 收起。
        let _ = run(
            &ctx,
            &mut reveal,
            vec![touch(egui::TouchPhase::Start, pos(250.0))],
            0.80,
            Some(0.0),
        );
        let _ = run(
            &ctx,
            &mut reveal,
            vec![touch(egui::TouchPhase::Move, pos(300.0))],
            0.82,
            Some(0.0),
        );
        assert!((reveal.reveal() - 1.0).abs() < 0.001, "再次下拉不应重拖");
        assert!(!reveal.is_dragging());
        let _ = run(
            &ctx,
            &mut reveal,
            vec![touch(egui::TouchPhase::Move, pos(340.0))],
            1.10,
            Some(0.0),
        );
        let _ = run(
            &ctx,
            &mut reveal,
            vec![touch(egui::TouchPhase::End, pos(340.0))],
            1.12,
            Some(0.0),
        );
        assert!((reveal.reveal() - 1.0).abs() < 0.001);

        // 归档行还有大半可见：仍保持 SHOWED；恰好在滚动起始帧偏移未知时也不误收。
        assert!(!run(&ctx, &mut reveal, vec![], 1.20, Some(30.0)));
        assert!((reveal.reveal() - 1.0).abs() < 0.001);
        assert!(reveal.is_shown());
        assert!(!run(&ctx, &mut reveal, vec![], 1.30, None));
        assert!((reveal.reveal() - 1.0).abs() < 0.001);

        let collapsed = run(
            &ctx,
            &mut reveal,
            vec![],
            1.40,
            Some(PULL_SPAN - OFFSCREEN_MARGIN + 1.0),
        );
        assert!(collapsed, "归档行滚出顶部时应收起并要求列表补偿");
        assert!(!reveal.is_shown());
        assert!(reveal.reveal() < 0.001);

        // 回到顶部后仍保持隐藏（需要重新长下拉才会露出）。
        assert!(!run(&ctx, &mut reveal, vec![], 1.60, Some(0.0)));
        assert!(reveal.reveal() < 0.001);
        assert!(!reveal.is_shown());

        // 重新长下拉可以再次露出。
        pull_and_release(&ctx, &mut reveal, 200.0, 340.0, 1.70, 0.30);
        let _ = run(&ctx, &mut reveal, vec![], 2.40, Some(0.0));
        assert!(reveal.is_shown());
        assert!((reveal.reveal() - 1.0).abs() < 0.001);

        // 显式 reset 后才回到隐藏态。
        reveal.reset();
        assert!(!reveal.is_shown());
        assert!(reveal.reveal() < 0.001);
    }
}
