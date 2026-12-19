//! 对话列表单测：触屏滑动判定与收尾动画、emoji 文本测量、右键菜单条目与宿主。

mod swipe_tests {
    use super::super::scroll_switch::{ScrollFolderSwitch, ScrollInput, ScrollPos};
    use super::super::swipe::FolderSwipe;
    use super::super::*;
    use eframe::egui;
    use eframe::egui::{Pos2, Rect, Vec2};

    /// 触屏事件间隔：约 60Hz 一帧，VelocityTracker 按真实帧时间采样。
    const FRAME: f64 = 0.016;

    /// 测试里绝大多数调用都是「开启 + 指针在列表上」，只变滚筒/触屏状态。
    fn scroll_input(wheel_delta: f32, touch_input: bool, touch_released: bool) -> ScrollInput {
        ScrollInput {
            enabled: true,
            pointer_over_list: true,
            wheel_delta,
            touch_input,
            touch_released,
        }
    }

    fn scroll_input_disabled(
        wheel_delta: f32,
        touch_input: bool,
        touch_released: bool,
    ) -> ScrollInput {
        ScrollInput {
            enabled: false,
            pointer_over_list: true,
            wheel_delta,
            touch_input,
            touch_released,
        }
    }

    /// 测试统一用 500pt 视口、第 1/5 组。
    fn scroll_pos(offset: f32) -> ScrollPos {
        ScrollPos {
            offset,
            max_offset: 500.0,
            active: 1,
            count: 5,
        }
    }
    /// 滚到底部的用例：offset 已经在视口底部。
    fn scroll_pos_bottom() -> ScrollPos {
        ScrollPos {
            offset: 500.0,
            max_offset: 500.0,
            active: 1,
            count: 5,
        }
    }

    fn list() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(330.0, 620.0))
    }

    /// 500pt 页宽的列表页：1:1 跟手与快速轻扫用例用。
    fn list_500() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(500.0, 620.0))
    }

    /// 拖拽落在哪个列表页：当前分组、分组数、列表区域。
    #[derive(Clone, Copy)]
    struct SwipePage {
        active: usize,
        count: usize,
        rect: Rect,
    }

    /// 从 `from` 线性拖到 `to`（`steps` 帧、每帧 16ms），不松手；返回最后一帧时刻。
    fn drag(
        swipe: &mut FolderSwipe,
        id: egui::TouchId,
        from: Pos2,
        to: Pos2,
        start_time: f64,
        steps: u32,
        page: SwipePage,
    ) -> f64 {
        swipe.start_touch(
            id,
            from,
            start_time,
            page.rect,
            88.0,
            page.active,
            page.count,
        );
        let mut now = start_time;
        for i in 1..=steps {
            now += FRAME;
            let k = i as f32 / steps as f32;
            swipe.move_touch(
                id,
                Pos2::new(from.x + (to.x - from.x) * k, from.y + (to.y - from.y) * k),
                now,
                page.active,
                page.count,
                page.rect.width(),
            );
        }
        now
    }

    #[test]
    fn drag_progress_is_one_to_one_across_the_full_page_width() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(1);
        let rect = list_500();
        // 500pt 页宽，dx = -269 = 19（起判位移）+ 250（半页）：页面正好跟手半页。
        let _now = drag(
            &mut swipe,
            id,
            Pos2::new(400.0, 300.0),
            Pos2::new(131.0, 300.0),
            1.0,
            20,
            SwipePage {
                active: 0,
                count: 5,
                rect,
            },
        );
        let page = swipe.page_slide().expect("横向滑动应该带动列表页");
        assert_eq!((page.from, page.to), (0, 1));
        assert!(
            (page.progress - 0.5).abs() < 0.001,
            "progress={}",
            page.progress
        );
        let h = swipe.highlight(0);
        assert_eq!((h.from, h.to), (0, 1));
        assert!((h.t - 0.5).abs() < 0.001);
        // 两页各半：from 页左移半页（250pt），to 页从右侧半页处滑入。
        let width = rect.width();
        let from_x = -page.progress * width;
        let to_x = (1.0 - page.progress) * width;
        assert!((from_x + 250.0).abs() < 0.5, "from_x={from_x}");
        assert!((to_x - 250.0).abs() < 0.5, "to_x={to_x}");
    }

    #[test]
    fn slow_drag_under_one_third_springs_back() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(2);
        let rect = list_500();
        // 500pt 页宽，dx = -100 → t = (100-19)/500 = 0.162 < 1/3；10 帧拖完，速度远不够甩动。
        let now = drag(
            &mut swipe,
            id,
            Pos2::new(400.0, 300.0),
            Pos2::new(300.0, 300.0),
            1.0,
            10,
            SwipePage {
                active: 0,
                count: 5,
                rect,
            },
        );
        let before = swipe.highlight(0);
        assert_eq!((before.from, before.to), (0, 1));
        assert!((before.t - (100.0 - 19.0) / 500.0).abs() < 0.001);
        assert!(before.t < 1.0 / 3.0);

        assert_eq!(
            swipe.end_touch(
                id,
                egui::TouchPhase::End,
                Pos2::new(300.0, 300.0),
                now + FRAME
            ),
            None,
            "慢拖不到 1/3 页宽应当回弹"
        );
        // 回弹动画把进度从当前值收回 0。
        swipe.advance_anim(now + FRAME + 0.08);
        let mid = swipe.highlight(0);
        assert!(
            mid.t < before.t,
            "回弹中进度应该往回走：{} -> {}",
            before.t,
            mid.t
        );
        swipe.advance_anim(now + FRAME + 1.0);
        assert_eq!(swipe.highlight(0), FolderHighlight::at(0));
        assert!(swipe.page_slide().is_none());
    }

    #[test]
    fn slow_drag_past_one_third_commits_next() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(3);
        let rect = list();
        // 330pt 页宽，dx = -150 → t = (150-19)/330 = 0.397 > 1/3；慢拖（无甩动速度）也提交。
        let now = drag(
            &mut swipe,
            id,
            Pos2::new(300.0, 300.0),
            Pos2::new(150.0, 300.0),
            1.0,
            10,
            SwipePage {
                active: 0,
                count: 5,
                rect,
            },
        );
        let h = swipe.highlight(0);
        assert_eq!((h.from, h.to), (0, 1));
        assert!((h.t - (150.0 - 19.0) / 330.0).abs() < 0.001);
        let page = swipe.page_slide().expect("横向滑动应该带动列表页");
        assert_eq!((page.from, page.to), (0, 1));
        assert!((page.progress - h.t).abs() < 0.001);

        assert_eq!(
            swipe.end_touch(
                id,
                egui::TouchPhase::End,
                Pos2::new(150.0, 300.0),
                now + FRAME
            ),
            Some(1)
        );
        // 松手瞬间仍在 from/to 之间，随后由收尾动画补到 1。
        let h = swipe.highlight(0);
        assert_eq!((h.from, h.to), (0, 1));
        // 收尾时长夹在 150~600ms：140ms 时还没走完，650ms 时一定已经落定。
        swipe.advance_anim(now + FRAME + 0.14);
        assert!(swipe.highlight(1).t < 1.0, "收尾不应短于 150ms");
        swipe.advance_anim(now + FRAME + 0.65);
        assert_eq!(swipe.highlight(1), FolderHighlight::at(1));
    }

    #[test]
    fn quick_flick_under_commit_line_commits_by_velocity() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(4);
        let rect = list_500();
        swipe.start_touch(id, Pos2::new(400.0, 300.0), 1.0, rect, 88.0, 0, 5);
        // 20ms 内左移 40pt：t = (40-19)/500 = 0.042 < 1/3，但速度约 1500pt/s ≥ 1200。
        swipe.move_touch(id, Pos2::new(360.0, 300.0), 1.020, 0, 5, rect.width());
        let h = swipe.highlight(0);
        assert_eq!((h.from, h.to), (0, 1));
        assert!(h.t < 1.0 / 3.0);
        assert_eq!(
            swipe.end_touch(id, egui::TouchPhase::End, Pos2::new(340.0, 300.0), 1.040),
            Some(1),
            "位移不足 1/3 但快速左扫应当提交"
        );
        swipe.advance_anim(2.0);
        assert_eq!(swipe.highlight(1), FolderHighlight::at(1));
    }

    #[test]
    fn quick_flick_under_touch_slop_commits_by_velocity() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(5);
        let rect = list_500();
        swipe.start_touch(id, Pos2::new(400.0, 300.0), 1.0, rect, 88.0, 0, 5);
        // 只走了 10pt（<19pt 起判），axis 始终 Undecided；16ms 内再滑 8pt 松手。
        swipe.move_touch(id, Pos2::new(390.0, 300.0), 1.008, 0, 5, rect.width());
        assert!(!swipe.is_dragging());
        assert!(swipe.page_slide().is_none());
        assert_eq!(
            swipe.end_touch(id, egui::TouchPhase::End, Pos2::new(382.0, 300.0), 1.016),
            Some(1),
            "没走够起判位移的快速轻扫也要按速度方向翻页"
        );
        // 提交后高亮从 from 补到 to。
        let h = swipe.highlight(0);
        assert_eq!((h.from, h.to), (0, 1));
        swipe.advance_anim(2.0);
        assert_eq!(swipe.highlight(1), FolderHighlight::at(1));
    }

    #[test]
    fn drag_halfway_then_pause_springs_back() {
        let rect = list_500();
        let id = egui::TouchId(6);
        let from = Pos2::new(400.0, 300.0);
        let to = Pos2::new(300.0, 300.0);

        // 对照：同样 100pt / 64ms 立刻松手，速度约 1250pt/s → 甩动提交。
        let mut quick = FolderSwipe::default();
        let page = SwipePage {
            active: 0,
            count: 5,
            rect,
        };
        let qnow = drag(&mut quick, id, from, to, 1.0, 4, page);
        assert_eq!(
            quick.end_touch(id, egui::TouchPhase::End, to, qnow + FRAME),
            Some(1)
        );

        // 拖到 t≈0.162（不到 1/3）后手指停住 300ms 再松手：最近 100ms 没有位移，
        // 速度归零，按进度回弹而不是提交。
        let mut swipe = FolderSwipe::default();
        let now = drag(&mut swipe, id, from, to, 1.0, 4, page);
        let before = swipe.highlight(0).t;
        assert!((before - (100.0 - 19.0) / 500.0).abs() < 0.001);
        swipe.move_touch(id, to, now + 0.30, 0, 5, rect.width());
        assert_eq!(
            swipe.end_touch(id, egui::TouchPhase::End, to, now + 0.30 + FRAME),
            None,
            "停住再松手速度归零，不能按甩动提交"
        );
        swipe.advance_anim(now + 0.30 + FRAME + 1.0);
        assert_eq!(swipe.highlight(0), FolderHighlight::at(0));
        assert!(swipe.page_slide().is_none());
    }

    #[test]
    fn boundary_stays_put_even_with_a_fast_flick() {
        let rect = list_500();
        let id = egui::TouchId(7);
        // 末组继续左滑：目标分组不存在，纯速度也不翻页。
        let mut last = FolderSwipe::default();
        last.start_touch(id, Pos2::new(400.0, 300.0), 1.0, rect, 88.0, 4, 5);
        last.move_touch(id, Pos2::new(390.0, 300.0), 1.008, 4, 5, rect.width());
        assert_eq!(
            last.end_touch(id, egui::TouchPhase::End, Pos2::new(382.0, 300.0), 1.016),
            None
        );
        assert!(last.page_slide().is_none());
        assert_eq!(last.highlight(4), FolderHighlight::at(4));

        // 首组继续右滑：同样停在原地。
        let mut first = FolderSwipe::default();
        first.start_touch(id, Pos2::new(100.0, 300.0), 1.0, rect, 88.0, 0, 5);
        first.move_touch(id, Pos2::new(110.0, 300.0), 1.008, 0, 5, rect.width());
        assert_eq!(
            first.end_touch(id, egui::TouchPhase::End, Pos2::new(118.0, 300.0), 1.016),
            None
        );
        assert!(first.page_slide().is_none());
        assert_eq!(first.highlight(0), FolderHighlight::at(0));
    }

    #[test]
    fn vertical_drag_does_not_switch() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(8);
        swipe.start_touch(id, Pos2::new(300.0, 300.0), 1.0, list(), 88.0, 1, 5);
        swipe.move_touch(id, Pos2::new(302.0, 360.0), 1.016, 1, 5, 330.0);
        assert!(!swipe.is_dragging());
        assert_eq!(
            swipe.end_touch(id, egui::TouchPhase::End, Pos2::new(302.0, 360.0), 1.032),
            None
        );
        let h = swipe.highlight(1);
        assert_eq!((h.from, h.to, h.t), (1, 1, 0.0));
    }

    #[test]
    fn vertical_scroll_with_lateral_drift_does_not_switch() {
        // 只想上下滚列表：手指往下走 60，横向被带偏 100。
        // 旧判据（横向 > 纵向 × 1.4）会在松手时切走一个分组。
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(9);
        swipe.start_touch(id, Pos2::new(300.0, 300.0), 1.0, list(), 88.0, 1, 5);
        swipe.move_touch(id, Pos2::new(305.0, 308.0), 1.016, 1, 5, 330.0);
        // 纵向先走够 18pt：这一下就把本次手势锁成纵向滚动。
        swipe.move_touch(id, Pos2::new(312.0, 318.0), 1.032, 1, 5, 330.0);
        assert!(!swipe.is_dragging(), "纵向手势不能抢成横向滑动");
        // 后面横向再漂多远都不改判。
        swipe.move_touch(id, Pos2::new(360.0, 330.0), 1.048, 1, 5, 330.0);
        swipe.move_touch(id, Pos2::new(400.0, 360.0), 1.064, 1, 5, 330.0);
        assert!(!swipe.is_dragging());
        assert!(swipe.page_slide().is_none(), "纵向滚动时列表页不能平移");
        assert_eq!(swipe.highlight(1), FolderHighlight::at(1));
        assert_eq!(
            swipe.end_touch(id, egui::TouchPhase::End, Pos2::new(400.0, 360.0), 1.080),
            None
        );
        // 松手后也没有残留动画。
        swipe.advance_anim(2.0);
        assert!(swipe.page_slide().is_none());
        assert_eq!(swipe.highlight(1), FolderHighlight::at(1));
    }

    #[test]
    fn strong_vertical_hop_locks_rolling_immediately() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(10);
        swipe.start_touch(id, Pos2::new(300.0, 300.0), 1.0, list(), 88.0, 1, 5);
        // 第一下就是纵向：30pt 直接锁死。
        swipe.move_touch(id, Pos2::new(300.0, 330.0), 1.016, 1, 5, 330.0);
        assert!(!swipe.is_dragging());
        // 之后横向猛甩 120pt 也不切。
        swipe.move_touch(id, Pos2::new(420.0, 340.0), 1.032, 1, 5, 330.0);
        assert!(!swipe.is_dragging());
        assert!(swipe.page_slide().is_none());
        assert_eq!(
            swipe.end_touch(id, egui::TouchPhase::End, Pos2::new(420.0, 340.0), 1.048),
            None
        );
    }

    #[test]
    fn horizontal_swipe_still_switches_when_it_starts_sideways() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(11);
        swipe.start_touch(id, Pos2::new(300.0, 300.0), 1.0, list(), 88.0, 1, 5);
        // 起手就是横向：20pt 横向 + 2pt 纵向 → 锁横向（核心起判 19pt）。
        swipe.move_touch(id, Pos2::new(280.0, 302.0), 1.016, 1, 5, 330.0);
        assert!(swipe.is_dragging());
        swipe.move_touch(id, Pos2::new(160.0, 306.0), 1.120, 1, 5, 330.0);
        // dx = -140 → t = (140 - 19) / 330 ≈ 0.367 > 1/3，慢放也提交。
        assert_eq!(
            swipe.end_touch(id, egui::TouchPhase::End, Pos2::new(160.0, 306.0), 1.136),
            Some(2)
        );
    }

    #[test]
    fn sideways_start_that_turns_vertical_hands_back_to_list() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(12);
        swipe.start_touch(id, Pos2::new(300.0, 300.0), 1.0, list(), 88.0, 1, 5);
        swipe.move_touch(id, Pos2::new(330.0, 302.0), 1.016, 1, 5, 330.0);
        assert!(swipe.is_dragging());
        // 往下翻了 70pt：|dy| ≥ 10 且 ≥ |dx|×2 → 明显改走纵向，交还列表滚动并复位。
        swipe.move_touch(id, Pos2::new(330.0, 370.0), 1.032, 1, 5, 330.0);
        assert!(!swipe.is_dragging(), "改成纵向滚动后不再跟手切分组");
        assert!(swipe.page_slide().is_none());
        assert_eq!(swipe.highlight(1), FolderHighlight::at(1));
        assert_eq!(
            swipe.end_touch(id, egui::TouchPhase::End, Pos2::new(330.0, 370.0), 1.048),
            None
        );
    }

    #[test]
    fn swipe_right_at_first_folder_stays() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(13);
        swipe.start_touch(id, Pos2::new(100.0, 300.0), 1.0, list(), 88.0, 0, 5);
        swipe.move_touch(id, Pos2::new(180.0, 300.0), 1.016, 0, 5, 330.0);
        let h = swipe.highlight(0);
        assert_eq!((h.from, h.to, h.t), (0, 0, 0.0));
        assert!(swipe.page_slide().is_none(), "边界不能平移页面");
        assert_eq!(
            swipe.end_touch(id, egui::TouchPhase::End, Pos2::new(180.0, 300.0), 1.032),
            None
        );
        assert_eq!(swipe.highlight(0), FolderHighlight::at(0));
    }

    #[test]
    fn swipe_right_selects_previous_folder() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(14);
        // 330pt 页宽，dx = +160 → t = (160-19)/330 ≈ 0.427 > 1/3，慢拖也提交到上一组。
        let now = drag(
            &mut swipe,
            id,
            Pos2::new(100.0, 300.0),
            Pos2::new(260.0, 300.0),
            1.0,
            10,
            SwipePage {
                active: 2,
                count: 5,
                rect: list(),
            },
        );
        let h = swipe.highlight(2);
        assert_eq!((h.from, h.to), (2, 1));
        assert_eq!(
            swipe.end_touch(
                id,
                egui::TouchPhase::End,
                Pos2::new(260.0, 300.0),
                now + FRAME
            ),
            Some(1)
        );
        swipe.advance_anim(now + FRAME + 1.0);
        assert_eq!(swipe.highlight(1), FolderHighlight::at(1));
    }

    #[test]
    fn touch_on_header_is_ignored() {
        let mut swipe = FolderSwipe::default();
        let id = egui::TouchId(15);
        swipe.start_touch(id, Pos2::new(200.0, 40.0), 1.0, list(), 88.0, 0, 5);
        swipe.move_touch(id, Pos2::new(100.0, 40.0), 1.016, 0, 5, 330.0);
        assert!(!swipe.is_dragging());
        assert_eq!(swipe.highlight(0), FolderHighlight::at(0));
    }

    #[test]
    fn scroll_overscroll_switches_to_previous_after_hold() {
        let mut sw = ScrollFolderSwitch::default();
        // 顶部继续向上：第一帧累计一半，浮窗出现但不切换
        let out = sw.update_impl(
            scroll_input(80.0, false, false),
            scroll_pos(0.0),
            false,
            1.0,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        let visual = out.visual.expect("应该出现阈值浮窗");
        assert_eq!(visual.dir, 1);
        assert_eq!(visual.target, 0);
        assert!((visual.progress - 0.5).abs() < 0.001);

        // 过阈值后进入 300ms 确认停留
        let out = sw.update_impl(
            scroll_input(80.0, false, false),
            scroll_pos(0.0),
            false,
            1.016,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        assert!((out.visual.unwrap().progress - 1.0).abs() < 0.001);

        let out = sw.update_impl(
            scroll_input(0.0, false, false),
            scroll_pos(0.0),
            false,
            1.10,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        let out = sw.update_impl(
            scroll_input(0.0, false, false),
            scroll_pos(0.0),
            false,
            1.35,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, Some(0));
    }

    #[test]
    fn scroll_bottom_switches_to_next() {
        let mut sw = ScrollFolderSwitch::default();
        let out = sw.update_impl(
            scroll_input(-180.0, false, false),
            scroll_pos_bottom(),
            false,
            1.0,
            0.016,
            None,
        );
        let visual = out.visual.expect("底部应该出现阈值浮窗");
        assert_eq!(visual.dir, -1);
        assert_eq!(visual.target, 2);
        assert!((visual.progress - 1.0).abs() < 0.001);
        let out = sw.update_impl(
            scroll_input(0.0, false, false),
            scroll_pos_bottom(),
            false,
            1.35,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, Some(2));
    }

    #[test]
    fn disabled_scroll_switch_does_nothing() {
        let mut sw = ScrollFolderSwitch::default();
        let out = sw.update_impl(
            scroll_input_disabled(200.0, false, false),
            scroll_pos(0.0),
            false,
            1.0,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        assert!(out.visual.is_none());
    }

    #[test]
    fn scroll_stop_holds_then_drains_back() {
        let mut sw = ScrollFolderSwitch::default();
        let out = sw.update_impl(
            scroll_input(80.0, false, false),
            scroll_pos(0.0),
            false,
            1.0,
            0.016,
            None,
        );
        assert!((out.visual.unwrap().progress - 0.5).abs() < 0.001);

        // 停手 0.2s：浮窗保持，进度不动
        let out = sw.update_impl(
            scroll_input(0.0, false, false),
            scroll_pos(0.0),
            false,
            1.2,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        assert!((out.visual.unwrap().progress - 0.5).abs() < 0.001);

        // 停手 0.55s：开始倒退，进度从当前值往回走
        let out = sw.update_impl(
            scroll_input(0.0, false, false),
            scroll_pos(0.0),
            false,
            1.55,
            0.016,
            None,
        );
        assert!((out.visual.unwrap().progress - 0.5).abs() < 0.001);
        let out = sw.update_impl(
            scroll_input(0.0, false, false),
            scroll_pos(0.0),
            false,
            1.70,
            0.016,
            None,
        );
        assert!((out.visual.unwrap().progress - 0.25).abs() < 0.001);
        let out = sw.update_impl(
            scroll_input(0.0, false, false),
            scroll_pos(0.0),
            false,
            1.86,
            0.016,
            None,
        );
        assert!(out.visual.is_none());
    }

    #[test]
    fn touch_threshold_is_higher_than_wheel() {
        let mut sw = ScrollFolderSwitch::default();
        let out = sw.update_impl(
            scroll_input(200.0, true, false),
            scroll_pos(0.0),
            false,
            1.0,
            0.016,
            None,
        );
        let visual = out.visual.expect("触屏过冲应该出现浮窗");
        assert!((visual.progress - 0.625).abs() < 0.001);
        assert_eq!(out.switch_to, None);
    }

    #[test]
    fn touch_waits_for_release() {
        let mut sw = ScrollFolderSwitch::default();
        let out = sw.update_impl(
            scroll_input(200.0, true, false),
            scroll_pos(0.0),
            false,
            1.0,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        let out = sw.update_impl(
            scroll_input(120.0, true, false),
            scroll_pos(0.0),
            false,
            1.1,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None, "触屏满阈值不能自动切换");
        let visual = out.visual.expect("满阈值应显示「松开切换」");
        assert!(visual.touch);
        assert!((visual.progress - 1.0).abs() < 0.001);
        // 手指没松：再停一会儿也不切
        let out = sw.update_impl(
            scroll_input(0.0, true, false),
            scroll_pos(0.0),
            false,
            1.4,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        // 松手 → 切换
        let out = sw.update_impl(
            scroll_input(0.0, true, true),
            scroll_pos(0.0),
            false,
            1.42,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, Some(0));
    }

    #[test]
    fn fast_touch_release_keeps_popup_visible_before_switch() {
        let mut sw = ScrollFolderSwitch::default();
        let _ = sw.update_impl(
            scroll_input(320.0, true, false),
            scroll_pos(0.0),
            false,
            1.0,
            0.016,
            None,
        );
        // 高速滑动：刚满阈值就松手，不能立刻切走，先让浮窗露出来
        let out = sw.update_impl(
            scroll_input(0.0, true, true),
            scroll_pos(0.0),
            false,
            1.05,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        assert!(out.visual.is_some());
        let out = sw.update_impl(
            scroll_input(0.0, true, false),
            scroll_pos(0.0),
            false,
            1.20,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        let out = sw.update_impl(
            scroll_input(0.0, true, false),
            scroll_pos(0.0),
            false,
            1.25,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, Some(0));
    }

    #[test]
    fn touch_reverse_cancels() {
        let mut sw = ScrollFolderSwitch::default();
        let out = sw.update_impl(
            scroll_input(100.0, true, false),
            scroll_pos(0.0),
            false,
            1.0,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        // 反向滑动 → 取消，不再切换
        let out = sw.update_impl(
            scroll_input(-20.0, true, false),
            scroll_pos(0.0),
            false,
            1.1,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None);
        assert!(out.visual.map(|v| v.cancelled).unwrap_or(false));
        let out = sw.update_impl(
            scroll_input(0.0, true, true),
            scroll_pos(0.0),
            false,
            1.2,
            0.016,
            None,
        );
        assert_eq!(out.switch_to, None, "取消后松手也不能切换");
        // 等倒退收完，浮窗彻底消失
        let out = sw.update_impl(
            scroll_input(0.0, true, false),
            scroll_pos(0.0),
            false,
            2.0,
            0.016,
            None,
        );
        assert!(out.visual.is_none());
    }
}

mod emoji_tests {
    use super::super::metrics::paint_text;
    use eframe::egui;

    #[test]
    fn chat_list_paint_text_uses_apple_color_glyphs() {
        let _guard = crate::ui::components::emoji::RASTERIZE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::ui::components::emoji::RASTERIZE_CALLS
            .store(0, std::sync::atomic::Ordering::Relaxed);
        let ctx = egui::Context::default();
        crate::ui::components::emoji::install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(240.0, 80.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_pass(input, |ctx| {
            ctx.root_ui(|ui| {
                paint_text(
                    ui,
                    egui::pos2(10.0, 10.0),
                    "😀 🎉 🇨🇳",
                    18.0,
                    egui::Color32::WHITE,
                    220.0,
                );
            });
        });
        let _ = ctx.tessellate(output.shapes, 1.0);
        let calls = crate::ui::components::emoji::RASTERIZE_CALLS
            .load(std::sync::atomic::Ordering::Relaxed);
        output.textures_delta.clear();
        assert!(
            calls > 0,
            "chat list emoji should invoke Apple rasterizer, not tofu"
        );
    }
}

mod menu_tests {
    use super::super::context_menu::{
        menu_entry_action, ChatMenuRequest, CHAT_MENU_HOST, CHAT_MENU_REQUEST,
    };
    use super::super::*;
    use crate::store::models::{ChatItem, ChatKind, TdFolder};
    use eframe::egui::{self, Pos2, Rect, Vec2};

    fn chat(kind: ChatKind) -> ChatItem {
        ChatItem {
            id: 42,
            title: "Alice".to_owned(),
            kind,
            ..Default::default()
        }
    }

    fn input<'a>(folders: &'a [TdFolder], copy_json: bool) -> ChatListMenuInput<'a> {
        ChatListMenuInput {
            source: FolderSource::Main,
            folders,
            copy_json,
        }
    }

    fn entries(items: &[ChatMenuItemSpec]) -> Vec<ChatMenuEntry> {
        let mut out = Vec::new();
        for item in items {
            match item {
                ChatMenuItemSpec::Item { entry, .. } => out.push(*entry),
                ChatMenuItemSpec::Submenu { children, .. } => out.extend(entries(children)),
                ChatMenuItemSpec::Separator => {}
            }
        }
        out
    }

    fn labels(items: &[ChatMenuItemSpec]) -> Vec<String> {
        items
            .iter()
            .filter_map(|item| match item {
                ChatMenuItemSpec::Item { label, .. } => Some(label.clone()),
                _ => None,
            })
            .collect()
    }

    fn folder(id: i32, name: &str) -> TdFolder {
        TdFolder {
            id,
            name: name.to_owned(),
            icon_name: "Custom".to_owned(),
        }
    }

    #[test]
    fn private_chat_menu_matches_web_order() {
        let folders: [TdFolder; 0] = [];
        let items = chat_menu_items(&chat(ChatKind::Private), &input(&folders, false));
        assert_eq!(
            entries(&items),
            vec![
                ChatMenuEntry::Archive,
                ChatMenuEntry::Pin,
                ChatMenuEntry::MarkUnread,
                ChatMenuEntry::CreateFolder,
                ChatMenuEntry::Mute,
                ChatMenuEntry::ClearHistory,
                ChatMenuEntry::DeleteChat,
            ]
        );
        // `labels()` 读的是菜单 spec 里存的原始文案：走语言包 key 的两项在这里
        // 已经是 tr(key) 的结果，其余是中文原文（等待 build_menu 里的 tr_own 解析）。
        assert_eq!(
            labels(&items),
            vec![
                "归档".to_string(),
                "置顶".to_string(),
                crate::i18n::tr("MarkAsUnread", "标为未读"),
                "新建分组".to_string(),
                "静音".to_string(),
                crate::i18n::tr("ClearHistory", "清空历史记录"),
                "删除会话".to_string(),
            ]
        );
    }

    #[test]
    fn archived_chat_can_be_restored_and_has_no_mute_item() {
        let folders: [TdFolder; 0] = [];
        let mut item = chat(ChatKind::Private);
        item.archived = true;
        item.muted = true;
        let items = chat_menu_items(&item, &input(&folders, false));
        assert_eq!(
            entries(&items),
            vec![
                ChatMenuEntry::Unarchive,
                ChatMenuEntry::Pin,
                ChatMenuEntry::MarkUnread,
                ChatMenuEntry::CreateFolder,
                ChatMenuEntry::ClearHistory,
                ChatMenuEntry::DeleteChat,
            ]
        );
    }

    /// 这一项始终给出，按当前是否已读切换
    /// 「标为已读 / 标为未读」（V1：入口可见性 = 权限判定）。
    #[test]
    fn read_chat_offers_mark_unread_and_unread_offers_mark_read() {
        let folders: [TdFolder; 0] = [];

        let unread = {
            let mut item = chat(ChatKind::Private);
            item.unread = 3;
            item
        };
        let unread_entries = entries(&chat_menu_items(&unread, &input(&folders, false)));
        assert!(unread_entries.contains(&ChatMenuEntry::MarkRead));
        assert!(!unread_entries.contains(&ChatMenuEntry::MarkUnread));

        let marked = {
            let mut item = chat(ChatKind::Private);
            item.marked_as_unread = true;
            item
        };
        let marked_entries = entries(&chat_menu_items(&marked, &input(&folders, false)));
        assert!(marked_entries.contains(&ChatMenuEntry::MarkRead));
        assert!(!marked_entries.contains(&ChatMenuEntry::MarkUnread));

        let read = chat(ChatKind::Private);
        let read_entries = entries(&chat_menu_items(&read, &input(&folders, false)));
        assert!(!read_entries.contains(&ChatMenuEntry::MarkRead));
        assert!(read_entries.contains(&ChatMenuEntry::MarkUnread));
    }

    /// 快捷方式 / 服务通知 / MTProto 代理这类特殊列表位置不给标记入口。
    #[test]
    fn special_list_positions_hide_mark_read_and_unread() {
        let folders: [TdFolder; 0] = [];
        let mut item = chat(ChatKind::Private);
        item.has_position_source = true;
        let got = entries(&chat_menu_items(&item, &input(&folders, false)));
        assert!(!got.contains(&ChatMenuEntry::MarkRead));
        assert!(!got.contains(&ChatMenuEntry::MarkUnread));
    }

    /// 频道 / 特殊列表
    /// 位置不给清空历史；私聊 / 群组给。
    #[test]
    fn clear_history_is_gated_by_chat_kind_and_position() {
        let folders: [TdFolder; 0] = [];
        for kind in [
            ChatKind::Private,
            ChatKind::Group,
            ChatKind::Bot,
            ChatKind::Secret,
        ] {
            let got = entries(&chat_menu_items(&chat(kind), &input(&folders, false)));
            assert!(
                got.contains(&ChatMenuEntry::ClearHistory),
                "{kind:?} 应能清空历史"
            );
        }
        let channel = entries(&chat_menu_items(
            &chat(ChatKind::Channel),
            &input(&folders, false),
        ));
        assert!(!channel.contains(&ChatMenuEntry::ClearHistory));

        let mut special = chat(ChatKind::Private);
        special.has_position_source = true;
        let got = entries(&chat_menu_items(&special, &input(&folders, false)));
        assert!(!got.contains(&ChatMenuEntry::ClearHistory));
    }

    /// 新条目映射到正确的纯数据动作。
    #[test]
    fn mark_unread_and_clear_history_actions() {
        let item = chat(ChatKind::Private);
        match menu_entry_action(ChatMenuEntry::MarkUnread, &item, FolderSource::Main) {
            ChatListMenuAction::ToggleRead { chat, read } => {
                assert_eq!(chat.id, 42);
                assert!(!read);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        match menu_entry_action(ChatMenuEntry::ClearHistory, &item, FolderSource::Main) {
            ChatListMenuAction::ClearHistory(chat) => assert_eq!(chat.id, 42),
            other => panic!("unexpected action: {other:?}"),
        }
    }

    /// 加入分组子菜单跳过当前所在文件夹。
    #[test]
    fn folder_submenu_skips_current_folder_source() {
        let folders = [folder(7, "Work"), folder(9, "News")];
        let item = chat(ChatKind::Private);
        let input = ChatListMenuInput {
            source: FolderSource::Folder(7),
            folders: &folders,
            copy_json: false,
        };
        let items = chat_menu_items(&item, &input);
        let submenu = items.iter().find_map(|spec| match spec {
            ChatMenuItemSpec::Submenu { children, .. } => Some(children),
            _ => None,
        });
        let children = submenu.expect("应该有加入分组子菜单");
        assert_eq!(
            entries(children),
            vec![ChatMenuEntry::FolderAdd(9), ChatMenuEntry::ManageFolders,],
            "当前文件夹 7 不应出现在子菜单里"
        );
    }

    #[test]
    fn group_and_channel_offer_leave() {
        let folders: [TdFolder; 0] = [];
        let group = chat_menu_items(&chat(ChatKind::Group), &input(&folders, false));
        assert_eq!(entries(&group).last(), Some(&ChatMenuEntry::LeaveGroup));
        assert_eq!(labels(&group).last().map(String::as_str), Some("退出群组"));

        let channel = chat_menu_items(&chat(ChatKind::Channel), &input(&folders, false));
        assert_eq!(entries(&channel).last(), Some(&ChatMenuEntry::LeaveChannel));
        assert_eq!(
            labels(&channel).last().map(String::as_str),
            Some("退出频道")
        );
    }

    #[test]
    fn folder_submenu_lists_add_and_remove_by_membership() {
        let folders = [folder(7, "Work"), folder(9, "News")];
        let mut item = chat(ChatKind::Private);
        item.folder_ids = vec![7];
        let items = chat_menu_items(&item, &input(&folders, false));
        let submenu = items.iter().find_map(|spec| match spec {
            ChatMenuItemSpec::Submenu {
                label, children, ..
            } => Some((label.clone(), children)),
            _ => None,
        });
        let (label, children) = submenu.expect("应该有加入分组子菜单");
        assert_eq!(label, "加入分组");
        assert_eq!(
            entries(children),
            vec![
                ChatMenuEntry::FolderRemove(7),
                ChatMenuEntry::FolderAdd(9),
                ChatMenuEntry::ManageFolders,
            ]
        );
        assert!(labels(children).iter().any(|text| text == "从「Work」移出"));
    }

    #[test]
    fn saved_messages_has_no_menu() {
        let folders: [TdFolder; 0] = [];
        assert!(chat_menu_items(&chat(ChatKind::Saved), &input(&folders, true)).is_empty());
    }

    #[test]
    fn copy_json_item_is_gated_by_developer_flag() {
        let folders: [TdFolder; 0] = [];
        let off = chat_menu_items(&chat(ChatKind::Private), &input(&folders, false));
        assert!(!entries(&off).contains(&ChatMenuEntry::CopyJson));

        let on = chat_menu_items(&chat(ChatKind::Private), &input(&folders, true));
        assert_eq!(entries(&on).last(), Some(&ChatMenuEntry::CopyJson));
    }

    /// 复制 JSON 子项按会话类型给出。
    #[test]
    fn copy_json_entries_follow_the_chat_type() {
        let folders: [TdFolder; 0] = [];

        let mut private = chat(ChatKind::Private);
        private.user_id = Some(7);
        let items = entries(&chat_menu_items(&private, &input(&folders, true)));
        assert_eq!(
            items[items.len() - 3..],
            [
                ChatMenuEntry::CopyJson,
                ChatMenuEntry::CopyJsonUser,
                ChatMenuEntry::CopyJsonUserFull,
            ]
        );

        let mut supergroup = chat(ChatKind::Channel);
        supergroup.supergroup_id = Some(9);
        let items = entries(&chat_menu_items(&supergroup, &input(&folders, true)));
        assert_eq!(
            items[items.len() - 3..],
            [
                ChatMenuEntry::CopyJson,
                ChatMenuEntry::CopyJsonSupergroup,
                ChatMenuEntry::CopyJsonSupergroupFull,
            ]
        );

        let mut basic = chat(ChatKind::Group);
        basic.basic_group_id = Some(5);
        let items = entries(&chat_menu_items(&basic, &input(&folders, true)));
        assert_eq!(
            items[items.len() - 3..],
            [
                ChatMenuEntry::CopyJson,
                ChatMenuEntry::CopyJsonBasicGroup,
                ChatMenuEntry::CopyJsonBasicGroupFull,
            ]
        );

        let mut secret = chat(ChatKind::Secret);
        secret.user_id = Some(7);
        secret.secret_chat_id = Some(3);
        let items = entries(&chat_menu_items(&secret, &input(&folders, true)));
        assert_eq!(
            items[items.len() - 4..],
            [
                ChatMenuEntry::CopyJson,
                ChatMenuEntry::CopyJsonUser,
                ChatMenuEntry::CopyJsonUserFull,
                ChatMenuEntry::CopyJsonSecretChat,
            ]
        );
    }

    /// 置顶菜单按「当前 list」判断状态：分组内单独置顶与主列表置顶互不影响。
    #[test]
    fn pin_menu_uses_the_current_list_position() {
        let folders = [folder(7, "Work")];
        let mut item = chat(ChatKind::Private);
        item.folder_ids = vec![7];
        item.set_folder_position(7, 5, true);

        // 分组里置顶、主列表没置顶：分组菜单是「取消置顶」，主列表菜单是「置顶」。
        let in_folder = ChatListMenuInput {
            source: FolderSource::Folder(7),
            folders: &folders,
            copy_json: false,
        };
        assert!(entries(&chat_menu_items(&item, &in_folder)).contains(&ChatMenuEntry::Unpin));
        assert!(
            entries(&chat_menu_items(&item, &input(&folders, false))).contains(&ChatMenuEntry::Pin)
        );

        // 反过来：主列表置顶、分组没置顶。
        let mut item = chat(ChatKind::Private);
        item.folder_ids = vec![7];
        item.set_folder_position(7, 5, false);
        item.pinned = true;
        assert!(entries(&chat_menu_items(&item, &in_folder)).contains(&ChatMenuEntry::Pin));
        assert!(entries(&chat_menu_items(&item, &input(&folders, false)))
            .contains(&ChatMenuEntry::Unpin));
    }

    #[test]
    fn pin_action_keeps_current_folder_scope() {
        let mut item = chat(ChatKind::Private);
        item.archived = true;
        match menu_entry_action(ChatMenuEntry::Pin, &item, FolderSource::Folder(7)) {
            ChatListMenuAction::Pin {
                chat_id,
                source,
                archived,
                pinned,
            } => {
                assert_eq!(chat_id, 42);
                assert_eq!(source, FolderSource::Folder(7));
                assert!(archived);
                assert!(pinned);
            }
            other => panic!("unexpected action: {other:?}"),
        }
    }

    #[test]
    fn context_menu_host_opens_and_closes() {
        let folders: [TdFolder; 0] = [];
        let input = ChatListMenuInput {
            source: FolderSource::Main,
            folders: &folders,
            copy_json: false,
        };
        let ctx = egui::Context::default();
        CHAT_MENU_REQUEST.with(|pending| {
            *pending.borrow_mut() = Some(ChatMenuRequest {
                chat: chat(ChatKind::Private),
                position: Pos2::new(40.0, 40.0),
            });
        });
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let mut output = ctx.run_pass(raw, |ctx| {
            ctx.root_ui(|ui| {
                assert!(show_chat_context_menu(ui, &input).is_none());
            });
        });
        output.textures_delta.clear();
        assert!(
            CHAT_MENU_HOST.with(|host| host
                .borrow()
                .as_ref()
                .is_some_and(|host| host.menu.is_open())),
            "右键请求应该在宿主里打开菜单"
        );

        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        raw.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let mut output = ctx.run_pass(raw, |ctx| {
            ctx.root_ui(|ui| {
                assert!(show_chat_context_menu(ui, &input).is_none());
            });
        });
        output.textures_delta.clear();
        assert!(
            CHAT_MENU_HOST.with(|host| host.borrow().is_none()),
            "Esc 之后菜单宿主应该清空"
        );
    }

    #[test]
    fn context_menu_host_closes_on_wheel_scroll() {
        let folders: [TdFolder; 0] = [];
        let input = ChatListMenuInput {
            source: FolderSource::Main,
            folders: &folders,
            copy_json: false,
        };
        let ctx = egui::Context::default();
        CHAT_MENU_REQUEST.with(|pending| {
            *pending.borrow_mut() = Some(ChatMenuRequest {
                chat: chat(ChatKind::Private),
                position: Pos2::new(40.0, 40.0),
            });
        });
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut output = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                ctx.root_ui(|ui| {
                    assert!(show_chat_context_menu(ui, &input).is_none());
                });
            },
        );
        output.textures_delta.clear();
        assert!(
            CHAT_MENU_HOST.with(|host| host
                .borrow()
                .as_ref()
                .is_some_and(|host| host.menu.is_open())),
            "右键请求应该打开会话列表菜单"
        );

        let mut raw = egui::RawInput {
            screen_rect: Some(screen),
            events: vec![
                egui::Event::PointerMoved(Pos2::new(700.0, 500.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -40.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        raw.screen_rect = Some(screen);
        let mut output = ctx.run_pass(raw, |ctx| {
            ctx.root_ui(|ui| {
                assert!(show_chat_context_menu(ui, &input).is_none());
            });
        });
        output.textures_delta.clear();
        assert!(
            CHAT_MENU_HOST.with(|host| host.borrow().is_none()),
            "滚动时对话列表右键菜单应关闭并清空宿主"
        );
    }
}

mod row_tests {
    use super::super::row::{avatar_radius_for, badge_on_left_for, row_badges, RowBadge};
    use crate::settings::Settings;
    use crate::store::models::{ChatItem, ChatKind};
    use crate::ui::components::icons::Icon;

    fn chat(kind: ChatKind) -> ChatItem {
        ChatItem {
            id: 1,
            title: "聊天".to_owned(),
            kind,
            ..Default::default()
        }
    }

    /// 话题模式群组头像：未开启「跟随头像圆角」时按 25%（radius 50）画，
    /// 开启后跟随全局；普通会话始终跟随全局。
    #[test]
    fn forum_avatar_radius_follows_setting() {
        let mut settings = Settings::default();
        let mut item = chat(ChatKind::Group);
        item.is_forum = true;
        assert_eq!(avatar_radius_for(&item, &settings), 50);

        settings.appearance_extra.forum_avatar_follows_radius = true;
        assert_eq!(avatar_radius_for(&item, &settings), settings.avatar_radius);

        // list 布局的论坛群（view_as_topics）同样算话题模式。
        item.is_forum = false;
        item.view_as_topics = Some(true);
        settings.appearance_extra.forum_avatar_follows_radius = false;
        assert_eq!(avatar_radius_for(&item, &settings), 50);

        item.view_as_topics = None;
        assert_eq!(avatar_radius_for(&item, &settings), settings.avatar_radius);
    }

    /// 未读角标在预览行左侧：「仅静音会话」只对静音会话生效，关掉总开关后全部回到右侧。
    #[test]
    fn badge_on_left_respects_muted_only() {
        let mut settings = Settings::default();
        assert!(!badge_on_left_for(&settings, false));
        assert!(!badge_on_left_for(&settings, true));

        settings.appearance_extra.badge_on_left = true;
        assert!(badge_on_left_for(&settings, false));
        assert!(badge_on_left_for(&settings, true));

        settings.appearance_extra.badge_on_left_muted_only = true;
        assert!(!badge_on_left_for(&settings, false));
        assert!(badge_on_left_for(&settings, true));

        settings.appearance_extra.badge_on_left = false;
        assert!(!badge_on_left_for(&settings, true));
    }

    /// 徽标优先级：emoji 状态替代 Premium 与蓝 V，DIRECT / 静音铃独立追加。
    #[test]
    fn badges_follow_web_priority_chain() {
        let mut item = chat(ChatKind::Private);
        item.verified = true;
        item.premium = true;
        item.emoji_status = Some(7);
        item.is_direct_messages_group = true;
        item.muted = true;
        let badges = row_badges(&item);
        assert_eq!(badges.first(), Some(&RowBadge::EmojiStatus(7)));
        assert!(!badges
            .iter()
            .any(|badge| matches!(badge, RowBadge::Premium)));
        assert!(!badges
            .iter()
            .any(|badge| matches!(badge, RowBadge::Verified)));
        assert!(badges.contains(&RowBadge::Direct));
        assert!(matches!(
            badges.last(),
            Some(RowBadge::Icon(Icon::BellOff, _, _))
        ));
    }

    /// 诈骗 / 虚假替代 emoji 状态与蓝 V，但不吞掉 DIRECT 标。
    #[test]
    fn scam_badge_replaces_other_badges_but_not_direct() {
        let mut item = chat(ChatKind::Channel);
        item.verified = true;
        item.emoji_status = Some(8);
        item.scam = true;
        item.is_direct_messages_group = true;
        let badges = row_badges(&item);
        assert!(matches!(
            badges.first(),
            Some(RowBadge::Icon(Icon::ShieldAlert, _, _))
        ));
        assert!(!badges
            .iter()
            .any(|badge| matches!(badge, RowBadge::EmojiStatus(_))));
        assert!(badges.contains(&RowBadge::Direct));
    }

    /// 机构认证 emoji 替代名称后的蓝 V（网页 isChatBlueVerified 条件）。
    #[test]
    fn org_verification_replaces_blue_v() {
        let mut item = chat(ChatKind::Channel);
        item.verified = true;
        item.verification_icon = Some(55);
        let badges = row_badges(&item);
        assert!(!badges
            .iter()
            .any(|badge| matches!(badge, RowBadge::Verified)));
    }

    /// 蓝 V 走印章字形（`RowBadge::Verified`）。
    #[test]
    fn verified_badge_uses_telegram_seal() {
        let mut item = chat(ChatKind::Channel);
        item.verified = true;
        let badges = row_badges(&item);
        assert_eq!(badges.first(), Some(&RowBadge::Verified));
    }
}
