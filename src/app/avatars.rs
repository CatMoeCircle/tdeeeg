//! 动态头像的 App 侧数据流：补齐视频句柄、回写用户 / 会话 / 消息快照。
//!
//! TDLib 只有 full info 的 `chatPhoto` 带 `animation` / `small_animation`：
//! - `user.profile_photo`（`profilePhoto`）只有 `has_animation`；
//! - `chat.photo`（`chatPhotoInfo`）只有 `has_animation`；
//! - `userFullInfo.photo` / `supergroupFullInfo.photo` / `basicGroupFullInfo.photo`
//!   才带可下载的视频文件。
//!
//! 聊天列表和消息里显示的是前两种静态快照，所以要在发现 `has_animation` 时
//! 按需补一次 full info，把视频句柄补到同一张照片上。渲染仍由
//! `ui::components::avatars` 负责。

use super::*;
use crate::tdlib::api::td_api as td;

impl App {
    /// 本帧真正画到屏幕上的头像里，哪些还需要补拉动态头像的 full info。
    ///
    /// 只有画出来的头像才补拉：频道消息的转发来源 / via bot / 回应者对应的用户
    /// 可能根本没有绘制头像，不能一收到 update 就去请求（官方也是按需加载）。
    pub(super) fn pump_avatar_animation_requests(&mut self) {
        for file_id in crate::ui::components::avatars::take_animation_requests() {
            if let Some(user_id) = self.users.values().find_map(|user| {
                user.photo
                    .as_ref()
                    .filter(|photo| photo.file_id == file_id)
                    .map(|_| user.id)
            }) {
                self.request_user_avatar_animation(user_id);
                continue;
            }
            // 群 / 频道头像：按会话行的静态 file_id 找回 supergroup / basicGroup。
            let mut targets: Vec<(Option<i64>, Option<i64>)> = Vec::new();
            self.chats.for_each_ordered(|item| {
                if item
                    .photo
                    .as_ref()
                    .is_some_and(|photo| photo.file_id == file_id)
                {
                    targets.push((item.supergroup_id, item.basic_group_id));
                }
            });
            for item in &self.archived_chats {
                if item
                    .photo
                    .as_ref()
                    .is_some_and(|photo| photo.file_id == file_id)
                {
                    targets.push((item.supergroup_id, item.basic_group_id));
                }
            }
            for (supergroup_id, basic_group_id) in targets {
                if let Some(supergroup_id) = supergroup_id {
                    self.request_supergroup_avatar_animation(supergroup_id);
                }
                if let Some(basic_group_id) = basic_group_id {
                    self.request_basic_group_avatar_animation(basic_group_id);
                }
            }
        }
    }

    /// 写入用户缓存，并保留同一张照片已从 full info 拿到的动态头像句柄。
    ///
    /// `updateUser` / `getUser` 反复整份覆盖 `profile_photo`（只有静态文件），
    /// 不继承就会把聊天列表 / 消息里已经能播的动画打回静图。返回写入后的快照，
    /// 调用方继续用同一份刷新 `ChatStore` 与消息发送者。
    pub(super) fn store_user(&mut self, mut user: UserInfo) -> UserInfo {
        let photo_changed = match (
            self.users
                .get(&user.id)
                .and_then(|current| current.photo.as_ref()),
            user.photo.as_mut(),
        ) {
            (Some(previous), Some(next)) => {
                let changed = !next.same_photo(previous);
                next.adopt_animation_from(previous);
                changed
            }
            (None, Some(_)) => true,
            (Some(_), None) => true,
            (None, None) => false,
        };
        let animation_removed = user
            .photo
            .as_ref()
            .is_some_and(|photo| !photo.has_animation && photo.animation.is_none());
        if photo_changed || animation_removed {
            // 换了头像：旧的补拉结果不再属于新照片，允许按新头像重新请求。
            self.requested_avatar_full.remove(&(0, user.id));
        }
        let user_id = user.id;
        if std::env::var_os("TD_TRACE").is_some()
            && user
                .photo
                .as_ref()
                .is_some_and(|photo| photo.has_animation || photo.animation.is_some())
        {
            if let Some(photo) = user.photo.as_ref() {
                eprintln!(
                    "[avatar-anim] user upsert id={user_id} photo_id={} has={} anim={:?} changed={photo_changed}",
                    photo.id,
                    photo.has_animation,
                    photo.animation.as_ref().map(|item| item.file_id)
                );
            }
        }
        self.users.insert(user_id, user.clone());
        user
    }

    /// 用户头像带 `has_animation` 但还没有视频句柄时，补拉一次 `getUserFullInfo`。
    ///
    /// 调用方是渲染侧的按需请求（[Self::pump_avatar_animation_requests]）与
    /// 资料页等明确要显示该用户头像的入口；不能在收到 update 时无条件调用。
    pub(super) fn request_user_avatar_animation(&mut self, user_id: i64) {
        if self.mock || user_id <= 0 {
            return;
        }
        let Some(user) = self.users.get(&user_id) else {
            return;
        };
        // `have_access == false`：用户不可访问，id 不能传给任何方法，头像动画也无从补拉。
        if user.inaccessible {
            return;
        }
        let needs = user
            .photo
            .as_ref()
            .is_some_and(|photo| photo.has_animation && photo.animation.is_none());
        if !needs {
            return;
        }
        // getUserFullInfo 只对确有访问权限的用户有效：自己、联系人 / 双向联系人、机器人。
        // 仅在频道贴文作者、消息发送者、回应者里出现的陌生人只有最小 access_hash，
        // 请求 full info 会固定返回 400 "Have no access to the user"，这里直接跳过，
        // 避免无意义地刷日志。
        let has_access = self.self_user_id == Some(user_id)
            || user.is_contact
            || user.is_mutual_contact
            || user.is_bot;
        if !has_access || !self.requested_avatar_full.insert((0, user_id)) {
            return;
        }
        let pushed = self.queue.push(
            format!("getUserFullInfo:{user_id}"),
            Priority::Normal,
            td::get_user_full_info(user_id),
        );
        if !pushed {
            self.requested_avatar_full.remove(&(0, user_id));
        }
    }

    /// 超级群 / 频道的会话头像有 `has_animation`：补拉 full info 取视频句柄。
    pub(super) fn request_supergroup_avatar_animation(&mut self, supergroup_id: i64) {
        if self.mock || supergroup_id == 0 {
            return;
        }
        if let Some(info) = self.membership.supergroup(supergroup_id) {
            if info.avatar_animation_known {
                // full info 已经在手（例如先打开过资料页 / 话题面板）：直接回填。
                self.chats
                    .apply_supergroup_animation(supergroup_id, info.photo_animation.clone());
                return;
            }
        }
        if !self.requested_avatar_full.insert((1, supergroup_id)) {
            return;
        }
        let pushed = self.queue.push(
            format!("avatar_supergroup_full:{supergroup_id}"),
            Priority::Normal,
            td::get_supergroup_full_info(supergroup_id),
        );
        if !pushed {
            self.requested_avatar_full.remove(&(1, supergroup_id));
        }
    }

    /// 普通群的会话头像有 `has_animation`：补拉 `getBasicGroupFullInfo`。
    pub(super) fn request_basic_group_avatar_animation(&mut self, basic_group_id: i64) {
        if self.mock || basic_group_id == 0 {
            return;
        }
        if let Some(info) = self.membership.basic_group(basic_group_id) {
            if info.avatar_animation_known {
                self.chats
                    .apply_basic_group_animation(basic_group_id, info.photo_animation.clone());
                return;
            }
        }
        if !self.requested_avatar_full.insert((2, basic_group_id)) {
            return;
        }
        let pushed = self.queue.push(
            format!("avatar_basic_group_full:{basic_group_id}"),
            Priority::Normal,
            td::get_basic_group_full_info(basic_group_id),
        );
        if !pushed {
            self.requested_avatar_full.remove(&(2, basic_group_id));
        }
    }

    /// `userFullInfo`（回复或增量）到达：把视频句柄补到同一张用户头像上。
    pub(super) fn apply_user_avatar_full(&mut self, user_id: i64, full: &Value) {
        let Some(full_photo) = full
            .get("photo")
            .filter(|photo| !photo.is_null())
            .and_then(|photo| AvatarPhoto::from_profile_photo(photo, 160))
        else {
            return;
        };
        if full_photo.animation.is_none() && !full_photo.has_animation {
            // full info 是权威结果：确认没有动态版本后允许对方之后重新开启时再请求。
            self.requested_avatar_full.remove(&(0, user_id));
        }
        if std::env::var_os("TD_TRACE").is_some()
            && (full_photo.has_animation || full_photo.animation.is_some())
        {
            eprintln!(
                "[avatar-anim] user full id={user_id} photo_id={} has={} anim={:?}",
                full_photo.id,
                full_photo.has_animation,
                full_photo.animation.as_ref().map(|item| item.file_id)
            );
        }
        let mut changed = false;
        if let Some(user) = self.users.get_mut(&user_id) {
            match user.photo.as_mut() {
                Some(current) if current.same_photo(&full_photo) => {
                    let before = current.animation.clone();
                    current.animation = full_photo.animation.clone();
                    current.has_animation = full_photo.has_animation || current.animation.is_some();
                    changed = before != current.animation;
                }
                None => {
                    user.photo = Some(full_photo.clone());
                    changed = true;
                }
                // 旧 full info 迟到了：新头像已经换上，不能把旧视频补到新照片上。
                Some(_) => {}
            }
        }
        if changed {
            if let Some(user) = self.users.get(&user_id) {
                self.chats.apply_user(user);
            }
            self.rebuild_message_senders();
        }
        if self.self_user_id == Some(user_id) {
            self.adopt_self_photo(Some(full_photo));
        }
    }

    /// 超级群 full info 已写入 membership 缓存：同步到所有会话行与消息发送者。
    pub(super) fn sync_supergroup_avatar_animation(&mut self, supergroup_id: i64) {
        let animation = self
            .membership
            .supergroup(supergroup_id)
            .and_then(|info| info.photo_animation.clone());
        self.chats
            .apply_supergroup_animation(supergroup_id, animation);
        if !self.messages.is_empty() {
            self.rebuild_message_senders();
        }
    }

    /// 普通群 full info 已写入 membership 缓存：同步到会话行。
    pub(super) fn sync_basic_group_avatar_animation(&mut self, basic_group_id: i64) {
        let animation = self
            .membership
            .basic_group(basic_group_id)
            .and_then(|info| info.photo_animation.clone());
        self.chats
            .apply_basic_group_animation(basic_group_id, animation);
        if !self.messages.is_empty() {
            self.rebuild_message_senders();
        }
    }

    /// `updateChatPhoto`：群 / 频道换了头像，作废旧动画缓存并允许重新补拉。
    pub(super) fn invalidate_chat_avatar_animation(&mut self, chat_id: i64) {
        let Some(item) = self.chats.get(chat_id) else {
            return;
        };
        let (user_id, supergroup_id, basic_group_id) =
            (item.user_id, item.supergroup_id, item.basic_group_id);
        if let Some(user_id) = user_id {
            self.requested_avatar_full.remove(&(0, user_id));
        }
        if let Some(supergroup_id) = supergroup_id {
            self.requested_avatar_full.remove(&(1, supergroup_id));
            self.membership
                .clear_supergroup_avatar_animation(supergroup_id);
        }
        if let Some(basic_group_id) = basic_group_id {
            self.requested_avatar_full.remove(&(2, basic_group_id));
            self.membership
                .clear_basic_group_avatar_animation(basic_group_id);
        }
    }
}
