//! 页面层级：右栏同一时刻只显示一页，进入新页面会离开被它替换的详情层。
//!
//! 资料页、群编辑、设置二级页与会话详情各自有独立状态，绘制、窄屏详情判定与
//! 返回键都从 [`App::visible_detail_page`] 取当前真正显示的那一页，避免多处各写
//! 一套优先级。

use super::*;

/// 详情页返回历史里的一页。会话与资料页共用同一条栈：资料页也可以夹在
/// 两次会话跳转之间，返回时按进入顺序逐层恢复。
#[derive(Clone, Debug)]
pub(crate) enum DetailFrame {
    /// 会话详情（含可选的论坛话题 / 频道私信话题）。
    Chat {
        chat_id: i64,
        topic: Option<crate::store::topics::TopicRef>,
        /// 这个会话所在的根路由，返回时一起恢复。
        route: Route,
    },
    /// 资料页。`route` / `settings_page` 记录它被打开时所在的根页面，
    /// 这样从设置或联系人打开资料页，再跳到会话后仍能逐层回到原位置。
    Profile {
        data: ProfileData,
        route: Route,
        settings_page: SettingsPage,
        /// 是否是底部导航「个人资料」根页（窄屏返回后仍保持根 tab 身份）。
        root_tab: bool,
    },
}

/// 即将打开的详情页。用于判断当前页是否就是目标页，避免同一页重复入栈。
#[derive(Clone, Debug)]
pub(crate) enum DetailTarget {
    Chat {
        chat_id: i64,
        topic: Option<crate::store::topics::TopicRef>,
    },
    Profile {
        profile_id: i64,
    },
}

impl DetailFrame {
    fn matches_target(&self, target: &DetailTarget) -> bool {
        match (self, target) {
            (
                Self::Chat { chat_id, topic, .. },
                DetailTarget::Chat {
                    chat_id: target_chat,
                    topic: target_topic,
                },
            ) => chat_id == target_chat && topic == target_topic,
            (Self::Profile { data, .. }, DetailTarget::Profile { profile_id }) => {
                data.id == *profile_id
            }
            _ => false,
        }
    }
}

/// 详情页的返回历史：后进先出。放在独立结构里，压栈 / 弹栈规则可直接测试。
#[derive(Default)]
pub(crate) struct DetailHistory {
    frames: Vec<DetailFrame>,
}

impl DetailHistory {
    pub(crate) fn clear(&mut self) {
        self.frames.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub(crate) fn push(&mut self, frame: DetailFrame) {
        self.frames.push(frame);
    }

    pub(crate) fn pop(&mut self) -> Option<DetailFrame> {
        self.frames.pop()
    }

    pub(crate) fn retain_chat_removed(&mut self, removed_chat_id: i64) {
        self.frames.retain(|frame| match frame {
            DetailFrame::Chat { chat_id, .. } => *chat_id != removed_chat_id,
            DetailFrame::Profile { data, .. } => data.chat_id != Some(removed_chat_id),
        });
    }

    #[cfg(test)]
    pub(crate) fn snapshot_chat_ids(&self) -> Vec<i64> {
        self.frames
            .iter()
            .map(|frame| match frame {
                DetailFrame::Chat { chat_id, .. } => *chat_id,
                DetailFrame::Profile { data, .. } => data.id,
            })
            .collect()
    }
}

/// 记录一次详情页跳转：目标与当前页相同不入栈，否则把当前页压入返回历史。
pub(crate) fn record_detail_frame(
    history: &mut DetailHistory,
    current: Option<DetailFrame>,
    target: &DetailTarget,
) {
    let Some(frame) = current else {
        return;
    };
    if frame.matches_target(target) {
        return;
    }
    history.push(frame);
}

/// 右栏当前实际显示的页。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DetailPage {
    /// 群 / 频道编辑页（压在资料页与会话之上）。
    GroupEdit,
    /// 资料页（压在设置页与会话之上）。
    Profile,
    /// 设置页（主页或二级页）。
    Settings(SettingsPage),
    /// 会话详情。
    Chat,
    /// 没有详情层时的根页面。
    Root(Route),
}

/// 由各详情状态算出右栏实际显示页。
///
/// 群编辑在资料页之上，资料页盖住路由页；其余按当前根路由判断：设置路由只显示
/// 设置页，会话列表 / 归档在选中会话时显示会话，联系人 / 个人资料根页不被残留的
/// 选中会话覆盖。
pub(crate) fn visible_detail_page(
    group_edit: bool,
    profile_open: bool,
    route: Route,
    settings_page: SettingsPage,
    selected_chat: bool,
) -> DetailPage {
    if group_edit {
        DetailPage::GroupEdit
    } else if profile_open {
        DetailPage::Profile
    } else {
        match route {
            Route::Settings => DetailPage::Settings(settings_page),
            Route::Chats | Route::Archived if selected_chat => DetailPage::Chat,
            Route::Chats | Route::Archived | Route::Contacts | Route::Profile => {
                DetailPage::Root(route)
            }
        }
    }
}

impl App {
    /// 当前实际显示的资料页或会话详情，用于压入返回历史。
    fn take_current_detail_frame(&mut self) -> Option<DetailFrame> {
        match self.visible_detail_page() {
            DetailPage::Profile => {
                let data = self.profile_page.take()?;
                let (route, settings_page) = self
                    .profile_origin
                    .unwrap_or((self.route, self.settings_page));
                Some(DetailFrame::Profile {
                    data,
                    route,
                    settings_page,
                    root_tab: self.profile_root_tab,
                })
            }
            DetailPage::Chat => {
                let chat_id = self.selected_chat?;
                Some(DetailFrame::Chat {
                    chat_id,
                    topic: self.topics.current.filter(|topic| topic.chat_id == chat_id),
                    route: self.route,
                })
            }
            DetailPage::GroupEdit | DetailPage::Settings(_) | DetailPage::Root(_) => None,
        }
    }

    fn visible_chat_is(&self, chat_id: i64, topic: Option<crate::store::topics::TopicRef>) -> bool {
        self.visible_detail_page() == DetailPage::Chat
            && self.selected_chat == Some(chat_id)
            && self
                .topics
                .current
                .filter(|current| current.chat_id == chat_id)
                == topic
    }

    /// 打开会话前，把当前可见的详情页压入返回历史；同一个会话 / 话题不重复压栈。
    pub(crate) fn push_current_detail_for_chat(
        &mut self,
        chat_id: i64,
        topic: Option<crate::store::topics::TopicRef>,
    ) {
        if self.visible_chat_is(chat_id, topic) {
            return;
        }
        let current = self.take_current_detail_frame();
        record_detail_frame(
            &mut self.detail_history,
            current,
            &DetailTarget::Chat { chat_id, topic },
        );
    }

    /// 打开资料页前，把当前可见的详情页压入返回历史；同一个资料页不重复压栈。
    pub(crate) fn push_current_detail_for_profile(&mut self, profile_id: i64) {
        if self.visible_detail_page() == DetailPage::Profile
            && self
                .profile_page
                .as_ref()
                .is_some_and(|data| data.id == profile_id)
        {
            return;
        }
        let current = self.take_current_detail_frame();
        record_detail_frame(
            &mut self.detail_history,
            current,
            &DetailTarget::Profile { profile_id },
        );
    }

    /// 清空详情返回历史（根栏目切换、从列表主动打开会话、删除会话等）。
    pub(crate) fn clear_detail_history(&mut self) {
        self.detail_history.clear();
    }

    /// 从会话 / 资料页的详情层返回上一页；历史为空时返回 false，由调用方回根页。
    pub(crate) fn back_detail(&mut self) -> bool {
        let Some(frame) = self.detail_history.pop() else {
            return false;
        };
        match frame {
            DetailFrame::Chat {
                chat_id,
                topic,
                route,
            } => {
                self.route = route;
                // 从当前会话打开的资料页：原会话还留在下面，直接收起资料页即可，
                // 不重新载入消息、不丢阅读位置。
                let chat_still_open = self.profile_page.is_some()
                    && self.selected_chat == Some(chat_id)
                    && self
                        .topics
                        .current
                        .filter(|current| current.chat_id == chat_id)
                        == topic;
                if chat_still_open {
                    self.close_profile();
                    self.close_group_edit();
                } else {
                    self.open_chat_with_topic_now(chat_id, topic);
                }
            }
            DetailFrame::Profile {
                data,
                route,
                settings_page,
                root_tab,
            } => {
                self.close_group_edit();
                self.route = route;
                self.settings_page = settings_page;
                self.profile_origin = Some((route, settings_page));
                self.restore_profile_page(data);
                self.profile_root_tab = root_tab;
            }
        }
        true
    }

    /// 从会话详情返回：有历史就弹回上一页，否则退出到会话列表。
    pub(crate) fn back_chat(&mut self) -> bool {
        if self.back_detail() {
            return true;
        }
        self.save_reading_position();
        self.draft_leave_chat();
        self.set_selected_chat(None);
        self.messages.clear();
        false
    }

    /// 右栏当前实际显示的页。
    pub(crate) fn visible_detail_page(&self) -> DetailPage {
        visible_detail_page(
            self.group_edit_active(),
            self.profile_page.is_some(),
            self.route,
            self.settings_page,
            self.selected_chat.is_some(),
        )
    }

    /// 设置页是否是当前实际显示的一页（资料页 / 群编辑盖住右栏时不算）。
    pub(crate) fn settings_page_visible(&self) -> bool {
        matches!(self.visible_detail_page(), DetailPage::Settings(_))
    }

    /// 立即切到某个设置页：先离开资料页与群编辑，再把设置页放到右栏。
    pub(crate) fn navigate_settings_now(&mut self, page: SettingsPage) {
        self.close_profile();
        self.close_group_edit();
        self.detail_history.clear();
        self.profile_origin = None;
        self.route = Route::Settings;
        self.settings_page = page;
    }

    /// 打开设置页（二级页带前进转场；主页直接切换）。
    pub(crate) fn open_settings_page(&mut self, page: SettingsPage) {
        if page == SettingsPage::Home {
            self.navigate_settings_now(page);
            return;
        }
        self.request_page_transition(
            crate::ui::layout::page_transition::Direction::Forward,
            move |app| app.navigate_settings_now(page),
        );
    }

    /// 设置页返回上一级：二级页 → 父页，一级页 → 设置主页。
    pub(crate) fn back_settings_page(&mut self) {
        let page = self.settings_page.parent();
        if page == SettingsPage::Home {
            self.navigate_settings_now(page);
        } else {
            self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Back,
                move |app| app.navigate_settings_now(page),
            );
        }
    }

    /// 根栏目切换（侧栏 / 底部导航 / 深链）：清掉右栏详情层，只保留根页面。
    pub(crate) fn navigate_root_now(&mut self, route: Route) {
        self.close_profile();
        self.close_group_edit();
        self.detail_history.clear();
        self.profile_origin = None;
        self.route = route;
        // 根栏目切换即清空返回栈：设置二级页也不跨栏目残留。
        if route == Route::Settings {
            self.settings_page = SettingsPage::Home;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_page_is_replaced_by_other_settings_page() {
        // 从设置进入资料页：右栏显示资料页。
        assert_eq!(
            visible_detail_page(false, true, Route::Settings, SettingsPage::Home, false),
            DetailPage::Profile
        );
        // 再点其他设置页：资料页离开后显示目标设置页，而不是继续盖在上面。
        assert_eq!(
            visible_detail_page(false, false, Route::Settings, SettingsPage::Theme, false),
            DetailPage::Settings(SettingsPage::Theme)
        );
    }

    #[test]
    fn group_edit_stays_above_profile_and_chat() {
        assert_eq!(
            visible_detail_page(true, true, Route::Settings, SettingsPage::Home, true),
            DetailPage::GroupEdit
        );
    }

    #[test]
    fn profile_stays_above_settings_and_chat() {
        assert_eq!(
            visible_detail_page(false, true, Route::Settings, SettingsPage::Privacy, true),
            DetailPage::Profile
        );
    }

    #[test]
    fn root_routes_without_detail_show_root_page() {
        assert_eq!(
            visible_detail_page(false, false, Route::Chats, SettingsPage::Home, false),
            DetailPage::Root(Route::Chats)
        );
        assert_eq!(
            visible_detail_page(false, false, Route::Archived, SettingsPage::Home, false),
            DetailPage::Root(Route::Archived)
        );
    }

    #[test]
    fn chat_detail_wins_over_root_but_not_settings() {
        assert_eq!(
            visible_detail_page(false, false, Route::Chats, SettingsPage::Home, true),
            DetailPage::Chat
        );
        assert_eq!(
            visible_detail_page(false, false, Route::Settings, SettingsPage::Home, true),
            DetailPage::Settings(SettingsPage::Home)
        );
        assert_eq!(
            visible_detail_page(false, false, Route::Contacts, SettingsPage::Home, true),
            DetailPage::Root(Route::Contacts)
        );
        assert_eq!(
            visible_detail_page(false, false, Route::Profile, SettingsPage::Home, true),
            DetailPage::Root(Route::Profile)
        );
    }

    fn chat(chat_id: i64, topic: Option<crate::store::topics::TopicRef>) -> DetailFrame {
        DetailFrame::Chat {
            chat_id,
            topic,
            route: Route::Chats,
        }
    }

    fn profile(id: i64, chat_id: Option<i64>) -> DetailFrame {
        let mut data = crate::store::profile::for_contact(&crate::store::models::ContactItem {
            id,
            name: format!("user-{id}"),
            ..Default::default()
        });
        data.chat_id = chat_id;
        DetailFrame::Profile {
            data,
            route: Route::Chats,
            settings_page: SettingsPage::Home,
            root_tab: false,
        }
    }

    #[test]
    fn detail_history_pops_in_reverse_order_across_chats_and_profiles() {
        let mut history = DetailHistory::default();
        history.push(chat(1, None));
        history.push(profile(9, Some(1)));
        history.push(chat(2, None));
        assert!(matches!(
            history.pop(),
            Some(DetailFrame::Chat { chat_id: 2, .. })
        ));
        assert!(matches!(history.pop(), Some(DetailFrame::Profile { .. })));
        assert!(matches!(
            history.pop(),
            Some(DetailFrame::Chat { chat_id: 1, .. })
        ));
        assert!(history.is_empty());
    }

    #[test]
    fn chat_history_entry_keeps_its_topic() {
        let topic = crate::store::topics::TopicRef {
            chat_id: 7,
            id: crate::store::topics::TopicId::Forum(3),
        };
        let mut history = DetailHistory::default();
        record_detail_frame(
            &mut history,
            Some(chat(1, None)),
            &DetailTarget::Chat {
                chat_id: 7,
                topic: Some(topic),
            },
        );
        let Some(DetailFrame::Chat {
            chat_id,
            topic: saved,
            ..
        }) = history.pop()
        else {
            panic!("expected chat frame");
        };
        assert_eq!((chat_id, saved), (1, None));
        // 同一会话但不同话题是不同的页面，要把当前页压栈。
        let mut history = DetailHistory::default();
        record_detail_frame(
            &mut history,
            Some(chat(7, None)),
            &DetailTarget::Chat {
                chat_id: 7,
                topic: Some(topic),
            },
        );
        assert!(matches!(
            history.pop(),
            Some(DetailFrame::Chat {
                chat_id: 7,
                topic: None,
                ..
            })
        ));
    }

    #[test]
    fn opening_chat_b_c_keeps_each_previous_chat_in_order() {
        // 从列表打开 A 时栈为空；A → B → C 每次把当前会话压栈。
        let mut history = DetailHistory::default();
        record_detail_frame(
            &mut history,
            Some(chat(1, None)),
            &DetailTarget::Chat {
                chat_id: 2,
                topic: None,
            },
        );
        record_detail_frame(
            &mut history,
            Some(chat(2, None)),
            &DetailTarget::Chat {
                chat_id: 3,
                topic: None,
            },
        );
        assert_eq!(history.snapshot_chat_ids(), vec![1, 2]);
        // 当前页 C 不在历史里；历史保存的是返回时要恢复的上一页。
        assert!(matches!(
            history.pop(),
            Some(DetailFrame::Chat { chat_id: 2, .. })
        ));
        assert!(matches!(
            history.pop(),
            Some(DetailFrame::Chat { chat_id: 1, .. })
        ));
        assert!(history.is_empty());
    }

    #[test]
    fn profile_between_chats_stays_in_the_same_back_history() {
        // A → 资料页 → B → 资料页 → C：返回依次 C → 资料页 → B → 资料页 → A。
        let mut history = DetailHistory::default();
        record_detail_frame(
            &mut history,
            Some(chat(1, None)),
            &DetailTarget::Profile { profile_id: 90 },
        );
        record_detail_frame(
            &mut history,
            Some(profile(90, Some(1))),
            &DetailTarget::Chat {
                chat_id: 2,
                topic: None,
            },
        );
        record_detail_frame(
            &mut history,
            Some(chat(2, None)),
            &DetailTarget::Profile { profile_id: 91 },
        );
        record_detail_frame(
            &mut history,
            Some(profile(91, Some(2))),
            &DetailTarget::Chat {
                chat_id: 3,
                topic: None,
            },
        );
        assert!(matches!(history.pop(), Some(DetailFrame::Profile { data, .. }) if data.id == 91));
        assert!(matches!(
            history.pop(),
            Some(DetailFrame::Chat { chat_id: 2, .. })
        ));
        assert!(matches!(history.pop(), Some(DetailFrame::Profile { data, .. }) if data.id == 90));
        assert!(matches!(
            history.pop(),
            Some(DetailFrame::Chat { chat_id: 1, .. })
        ));
        assert!(history.is_empty());
    }

    #[test]
    fn opening_same_chat_or_same_profile_does_not_push_duplicate() {
        let mut history = DetailHistory::default();
        record_detail_frame(
            &mut history,
            Some(chat(7, None)),
            &DetailTarget::Chat {
                chat_id: 7,
                topic: None,
            },
        );
        record_detail_frame(
            &mut history,
            Some(profile(9, Some(1))),
            &DetailTarget::Profile { profile_id: 9 },
        );
        assert!(history.is_empty());
        // 不同目标才入栈。
        record_detail_frame(
            &mut history,
            Some(profile(9, Some(1))),
            &DetailTarget::Profile { profile_id: 10 },
        );
        assert!(matches!(history.pop(), Some(DetailFrame::Profile { data, .. }) if data.id == 9));
    }

    #[test]
    fn removing_a_chat_drops_history_entries_pointing_at_it() {
        let mut history = DetailHistory::default();
        history.push(chat(1, None));
        history.push(profile(90, Some(1)));
        history.push(chat(2, None));
        history.push(profile(91, Some(2)));
        history.retain_chat_removed(1);
        // chat 1 与以 chat 1 为来源的资料页都失效；chat 2 与它的资料页保留。
        assert_eq!(history.snapshot_chat_ids(), vec![2, 91]);
        assert!(matches!(history.pop(), Some(DetailFrame::Profile { data, .. }) if data.id == 91));
        assert!(matches!(
            history.pop(),
            Some(DetailFrame::Chat { chat_id: 2, .. })
        ));
        assert!(history.is_empty());
    }
}
