//! 菜单模型：菜单项、分隔条、菜单面板与锚点的 builder 风格定义。

use eframe::egui::{Pos2, Rect, Vec2};

use super::placement::SCREEN_MARGIN;
use super::{HEADER_H, HEADER_WRAPPED_H, PAD, ROW_H, ROW_H_TWO_LINE, SEP_H};

/// 单项行高：有副标题时按两行算。
pub(super) fn item_row_h(item: &MenuItem) -> f32 {
    if item.is_two_line() {
        ROW_H_TWO_LINE
    } else {
        ROW_H
    }
}
use crate::store::models::AvatarPhoto;
use crate::ui::components::icons::Icon;

const MIN_WIDTH: f32 = 180.0;
const DEFAULT_WIDTH: f32 = 220.0;
const DEFAULT_MAX_HEIGHT: f32 = 360.0;

/// 菜单动作。控制器先关闭菜单，再把动作交给调用方执行。
pub type MenuAction = Box<dyn FnOnce()>;

/// 菜单项左侧的头像槽位（发送身份选择器等需要头像列表的菜单用）。
///
/// 有头像时左侧画头像（照片缺失自动退回渐变 + 首字母），否则退回 `icon`。
/// 结构直接复用 `store::models::AvatarPhoto`，菜单只负责画，不碰下载逻辑
/// （下载请求由 `avatars::paint` 内部调度）。
#[derive(Debug, Clone)]
pub struct MenuAvatar {
    pub title: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
}

/// 一个可点击菜单项，或一个带子菜单的菜单项。
pub struct MenuItem {
    pub(super) label: String,
    /// 第二行说明（身份列表的「个人账号 / 14,816 位订阅者」）：有值时行高翻倍、标题上移。
    pub(super) subtitle: Option<String>,
    pub(super) icon: Option<Icon>,
    pub(super) avatar: Option<MenuAvatar>,
    pub(super) shortcut: Option<String>,
    pub(super) disabled: bool,
    pub(super) danger: bool,
    pub(super) checked: bool,
    /// 行右侧的 Premium 锁（附件菜单「清单」这类需要订阅的条目）。
    /// 只影响绘制：条目仍可点击，由调用方决定给出「需要 Premium」的提示动作。
    pub(super) trailing_lock: bool,
    pub(super) action: Option<MenuAction>,
    pub(super) submenu: Option<Menu>,
}

impl MenuItem {
    /// 新建动作项。label 应由调用方完成本地化。
    pub fn new(label: impl Into<String>, action: impl FnOnce() + 'static) -> Self {
        Self {
            label: label.into(),
            subtitle: None,
            icon: None,
            avatar: None,
            shortcut: None,
            disabled: false,
            danger: false,
            checked: false,
            trailing_lock: false,
            action: Some(Box::new(action)),
            submenu: None,
        }
    }

    /// 新建子菜单项。
    pub fn submenu(label: impl Into<String>, menu: Menu) -> Self {
        Self {
            label: label.into(),
            subtitle: None,
            icon: None,
            avatar: None,
            shortcut: None,
            disabled: false,
            danger: false,
            checked: false,
            trailing_lock: false,
            action: None,
            submenu: Some(menu),
        }
    }

    /// 左侧图标；勾选态优先显示对勾。
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 第二行说明文字（有值时该行变成两行：标题在上、说明在下）。
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// 行是否画两行（有副标题）。
    pub(super) fn is_two_line(&self) -> bool {
        self.subtitle.is_some()
    }

    /// 左侧头像（优先于 `icon`）；勾选态仍然优先显示对勾。
    pub fn avatar(
        mut self,
        title: impl Into<String>,
        accent: u8,
        photo: Option<AvatarPhoto>,
    ) -> Self {
        self.avatar = Some(MenuAvatar {
            title: title.into(),
            accent,
            photo,
        });
        self
    }

    /// 右侧快捷键提示（只展示，不在这里绑定快捷键）。
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// 灰显且不可点击/不可通过键盘激活。
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 危险操作：文字使用主题错误色。
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// 勾选态：左侧图标位显示对勾。
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// 行右侧追加 Premium 锁（附件菜单「清单」需要订阅）。
    pub fn trailing_lock(mut self) -> Self {
        self.trailing_lock = true;
        self
    }
}

pub(super) enum MenuEntry {
    Item(MenuItem),
    Separator,
}

/// 一个待弹出的菜单。条目使用 builder 风格构造。
pub struct Menu {
    pub(super) entries: Vec<MenuEntry>,
    /// 面板顶部标题；None = 没有标题行。
    pub(super) header: Option<String>,
    /// 标题是否按两行折行显示（链接目标等长地址）。
    pub(super) header_wrapped: bool,
    /// 菜单顶部的快捷回应栏（emoji 子串 + 点击回调）。
    pub(super) reaction_row: Option<crate::ui::components::context_menu::ReactionRow>,
    width: f32,
    max_height: f32,
}

/// 消息右键菜单顶部的快捷回应栏。
///
/// 每个格子是一个 emoji / 自定义标签 + 点击回调；「更多」按钮打开完整回应选择器。
pub struct ReactionRow {
    /// emoji 引用 + 一次性回调。回调在**点击时**才被取走（`Option::take`），
    /// 不能整表 drain：菜单每帧重绘，第一帧 drain 掉之后后续帧就只剩空白
    pub items: std::rc::Rc<
        std::cell::RefCell<Vec<(crate::data::emoji::EmojiRef, Option<Box<dyn FnOnce()>>)>>,
    >,
    pub more: std::rc::Rc<std::cell::RefCell<Option<Box<dyn FnOnce()>>>>,
    /// 异步回包后决定是否显示展开按钮；回包前整个回应条不显示。
    pub more_visible: std::rc::Rc<std::cell::Cell<bool>>,
    /// 动态 emoji（TGS）渲染器；返回 false 时胶囊回退到静态文字 emoji。
    ///
    /// 组件层不碰 TDLib / 纹理缓存，由 App 注入（`emoji::paint_reaction_anim`）。
    pub renderer: Option<
        std::rc::Rc<
            dyn Fn(&eframe::egui::Ui, &crate::data::emoji::EmojiRef, eframe::egui::Rect) -> bool,
        >,
    >,
}

impl ReactionRow {
    pub fn new(
        items: Vec<(crate::data::emoji::EmojiRef, Box<dyn FnOnce()>)>,
        more: Option<Box<dyn FnOnce()>>,
    ) -> Self {
        Self {
            items: std::rc::Rc::new(std::cell::RefCell::new(
                items
                    .into_iter()
                    .map(|(emoji, action)| (emoji, Some(action)))
                    .collect(),
            )),
            more: std::rc::Rc::new(std::cell::RefCell::new(more)),
            more_visible: std::rc::Rc::new(std::cell::Cell::new(true)),
            renderer: None,
        }
    }

    /// 注入动态 emoji 渲染器（App 用 `emoji::paint_reaction_anim`）。
    pub fn with_renderer(
        mut self,
        renderer: std::rc::Rc<
            dyn Fn(&eframe::egui::Ui, &crate::data::emoji::EmojiRef, eframe::egui::Rect) -> bool,
        >,
    ) -> Self {
        self.renderer = Some(renderer);
        self
    }

    /// 异步回包后原地替换格子；保留「更多」按钮与渲染器。
    pub fn set_items(
        &self,
        items: Vec<(crate::data::emoji::EmojiRef, Box<dyn FnOnce()>)>,
    ) {
        *self.items.borrow_mut() = items
            .into_iter()
            .map(|(emoji, action)| (emoji, Some(action)))
            .collect();
    }

    pub fn with_more_visible(self, visible: bool) -> Self {
        self.more_visible.set(visible);
        self
    }

    pub fn set_more_visible(&self, visible: bool) {
        self.more_visible.set(visible);
    }
}

impl Clone for ReactionRow {
    fn clone(&self) -> Self {
        Self {
            items: self.items.clone(),
            more: self.more.clone(),
            more_visible: self.more_visible.clone(),
            renderer: self.renderer.clone(),
        }
    }
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl Menu {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            header: None,
            header_wrapped: false,
            reaction_row: None,
            width: DEFAULT_WIDTH,
            max_height: DEFAULT_MAX_HEIGHT,
        }
    }

    /// 面板首选宽度；视口过窄时会夹取到视口内。
    pub fn width(mut self, width: f32) -> Self {
        if width.is_finite() {
            self.width = width.max(MIN_WIDTH);
        }
        self
    }

    /// 面板最大高度；内容更高时在面板内滚动。
    pub fn max_height(mut self, height: f32) -> Self {
        if height.is_finite() {
            self.max_height = height.max(ROW_H);
        }
        self
    }

    /// 面板顶部标题（只有发送身份这类「列表需要一个说明」的菜单才用）。
    pub fn header(mut self, header: impl Into<String>) -> Self {
        self.header = Some(header.into());
        self.header_wrapped = false;
        self
    }

    /// 两行折行标题：完整展示链接目标等长文本，溢出时在第二行省略。
    pub fn header_wrapped(mut self, header: impl Into<String>) -> Self {
        self.header = Some(header.into());
        self.header_wrapped = true;
        self
    }

    /// 设置顶部的快捷回应栏（正常情况下只有消息右键菜单会设置）。
    pub fn reaction_row(mut self, row: ReactionRow) -> Self {
        self.reaction_row = Some(row);
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    /// 添加分隔条。开头和连续分隔条会被忽略。
    pub fn separator(mut self) -> Self {
        if matches!(self.entries.last(), Some(MenuEntry::Item(_))) {
            self.entries.push(MenuEntry::Separator);
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn rows_height(&self) -> f32 {
        let mut height = 0.0;
        for entry in &self.entries {
            height += match entry {
                MenuEntry::Item(item) => item_row_h(item),
                MenuEntry::Separator => SEP_H,
            };
        }
        if self.header.is_some() {
            height += if self.header_wrapped {
                HEADER_WRAPPED_H
            } else {
                HEADER_H
            };
        }
        // 回应栏不占面板高度：它是菜单上方的独立胶囊（见 reaction_bar）。
        height
    }

    /// 当前视口下最终面板尺寸（不含投影）。
    pub(super) fn panel_size(&self, viewport: Rect) -> Vec2 {
        let available_w = (viewport.width() - SCREEN_MARGIN * 2.0).max(1.0);
        let available_h = (viewport.height() - SCREEN_MARGIN * 2.0).max(ROW_H);
        let content_h = self.rows_height() + PAD * 2.0;
        Vec2::new(
            self.width.min(available_w).max(1.0),
            content_h.min(self.max_height).min(available_h).max(1.0),
        )
    }
}

/// 菜单锚点，坐标使用 egui 的逻辑像素。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuAnchor {
    /// 鼠标/固定点：面板最近的角贴住该点，优先向右下展开。
    Point(Pos2),
    /// 控件矩形：优先贴在矩形下方、左边对齐，空间不足时向上/右翻转。
    Element(Rect),
}

impl MenuAnchor {
    pub fn point(position: Pos2) -> Self {
        Self::Point(position)
    }

    pub fn element(bounds: Rect) -> Self {
        Self::Element(bounds)
    }
}
