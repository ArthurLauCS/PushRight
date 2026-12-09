//! 各栏位的尺寸和拖动分隔条。尺寸存设置的 layout，所有页签共用一份。
//! 分隔条按下时登记一次拖动，最外层视图把鼠标移动交给它，松开时保存。

use crate::store;
use crate::theme::{palette, GAP};
use gpui::prelude::*;
use gpui::{div, px, App, ElementId, Global, KeyDownEvent, MouseButton, MouseMoveEvent, Pixels, Window};
use serde::{Deserialize, Serialize};
use std::rc::Rc;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// 侧栏宽度
    pub sidebar: f32,
    /// 提交详情面板高度
    pub detail: f32,
    /// 本地更改页左侧文件列表宽度
    pub changes: f32,
    /// 提交详情里文件列表宽度
    pub files: f32,
    /// 提交图的作者列、日期列宽度
    pub author: f32,
    pub date: f32,
    /// 拉取 / 合并请求页左侧列表宽度
    pub requests: f32,
    /// AI 审查页左侧文件树、右侧 AI 审查栏的宽度
    pub ai_files: f32,
    pub ai_panel: f32,
    /// 并排 diff 左栏占的比例，拖中间的分隔条调整
    pub split: f32,
}

impl Default for Layout {
    fn default() -> Layout {
        Layout { sidebar: 264., detail: 320., changes: 400., files: 340., author: 150., date: 136., requests: 440., ai_files: 260., ai_panel: 400., split: 0.5 }
    }
}

impl Global for Layout {}

pub fn layout(cx: &App) -> Layout {
    *cx.global::<Layout>()
}

/// 并排 diff 左栏比例的取值：两栏都至少留五分之一，算不出数时对半
pub fn split_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() { ratio.clamp(0.2, 0.8) } else { 0.5 }
}

pub fn init(cx: &mut App) {
    let mut saved = store::get::<Layout>(cx, "layout").unwrap_or_default();
    saved.split = split_ratio(saved.split);
    cx.set_global(saved);
    cx.set_global(Area { w: 1440., h: 760. });
}

/// 当前仓库页中间工作区（左边分支栏或图标轨之外）的宽高，仓库页每帧渲染时更新。
/// 各页按它算栏位的比例上限，同一个数既用来限制显示也交给分隔条，拖动不会出现死区
#[derive(Clone, Copy)]
pub struct Area {
    pub w: f32,
    pub h: f32,
}

impl Global for Area {}

pub fn area(cx: &App) -> Area {
    *cx.global::<Area>()
}

pub fn set_area(area: Area, cx: &mut App) {
    cx.set_global(area);
}

/// 正在拖的分隔条：起点和把位移换算成尺寸的方法
struct Drag {
    start: Pixels,
    horizontal: bool,
    apply: Rc<dyn Fn(f32, &mut App)>,
}

#[derive(Default)]
struct Dragging(Option<Drag>);

impl Global for Dragging {}

/// 拖到的位移交给 `apply`（像素，向右或向下为正）；松开时保存布局
pub fn start(position: gpui::Point<Pixels>, horizontal: bool, apply: impl Fn(f32, &mut App) + 'static, cx: &mut App) {
    let start = if horizontal { position.x } else { position.y };
    cx.set_global(Dragging(Some(Drag { start, horizontal, apply: Rc::new(apply) })));
}

/// 最外层视图的鼠标移动；拖动中返回 true
pub fn on_move(e: &MouseMoveEvent, window: &mut Window, cx: &mut App) {
    let Some(Dragging(Some(drag))) = cx.try_global::<Dragging>() else { return };
    if e.pressed_button != Some(MouseButton::Left) {
        return end(cx);
    }
    let delta = f32::from(if drag.horizontal { e.position.x } else { e.position.y } - drag.start);
    let apply = drag.apply.clone();
    apply(delta, cx);
    window.refresh();
}

pub fn end(cx: &mut App) {
    if cx.try_global::<Dragging>().is_some_and(|d| d.0.is_some()) {
        cx.set_global(Dragging(None));
        let l = layout(cx);
        store::set(cx, "layout", l);
    }
}

#[derive(Clone, Copy)]
pub enum Key {
    Sidebar,
    Detail,
    Changes,
    Files,
    Author,
    Date,
    Requests,
    AiFiles,
    AiPanel,
}

fn slot(l: &mut Layout, key: Key) -> &mut f32 {
    match key {
        Key::Sidebar => &mut l.sidebar,
        Key::Detail => &mut l.detail,
        Key::Changes => &mut l.changes,
        Key::Files => &mut l.files,
        Key::Author => &mut l.author,
        Key::Date => &mut l.date,
        Key::Requests => &mut l.requests,
        Key::AiFiles => &mut l.ai_files,
        Key::AiPanel => &mut l.ai_panel,
    }
}

/// 改布局里一项的分隔条。`invert`：被调整的栏位在分隔条的右侧或下方，拖动方向与尺寸变化相反。双击或 Home 恢复默认。
/// `max` 要和渲染时给这一栏的上限一致（固定上限和按窗口比例的上限取小的）：拖动从实际显示的宽度起算、也停在显示得出的地方，
/// 存下来的数不会越过界面，往回拖立刻跟手
pub fn splitter(id: impl Into<ElementId>, key: Key, horizontal: bool, min: f32, max: f32, invert: bool, cx: &App) -> impl IntoElement {
    let max = max.max(min);
    bar(
        id,
        horizontal,
        move |position, cx| {
            let from = slot(&mut layout(cx), key).clamp(min, max);
            start(position, horizontal, move |delta, cx| {
                let v = (from + if invert { -delta } else { delta }).clamp(min, max).round();
                *slot(cx.global_mut::<Layout>(), key) = v;
            }, cx);
        },
        move |cx| {
            let mut l = layout(cx);
            *slot(&mut l, key) = *slot(&mut Layout::default(), key);
            cx.set_global(l);
            store::set(cx, "layout", l);
        },
        move |delta, cx| {
            let mut l = layout(cx);
            let v = slot(&mut l, key);
            *v = (v.clamp(min, max) + if invert { -delta } else { delta }).clamp(min, max).round();
            cx.set_global(l);
            store::set(cx, "layout", l);
        },
        cx,
    )
}

/// 面板之间那道 6px 的缝本身就是分隔条：平时看不见，悬停时中间亮一条 3px 的强调色圆角线，能抓住的范围往两侧各多 3px。
/// 点过或用 Tab 聚焦后方向键每次挪 10px（按住 Shift 40px），交给 `on_key`；Home 同双击
pub fn bar(
    id: impl Into<ElementId>,
    horizontal: bool,
    on_down: impl Fn(gpui::Point<Pixels>, &mut App) + 'static,
    on_reset: impl Fn(&mut App) + 'static,
    on_key: impl Fn(f32, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let on_reset = Rc::new(on_reset);
    let reset = on_reset.clone();
    let accent = palette(cx).accent;
    let gap = f32::from(GAP);
    let line = div()
        .absolute()
        .rounded(px(2.))
        .when(horizontal, |s| s.top_0().bottom_0().left(px(3. + (gap - 3.) / 2.)).w(px(3.)))
        .when(!horizontal, |s| s.left_0().right_0().top(px(3. + (gap - 3.) / 2.)).h(px(3.)));
    let grab = div()
        .id(id)
        .group("splitter")
        .absolute()
        .when(horizontal, |s| s.top_0().bottom_0().left(px(-3.)).w(px(gap + 6.)).cursor_col_resize())
        .when(!horizontal, |s| s.left_0().right_0().top(px(-3.)).h(px(gap + 6.)).cursor_row_resize())
        .focusable()
        .focus_visible(move |s| s.bg(crate::theme::alpha(accent, 0.35)))
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            let step = if e.keystroke.modifiers.shift { 40. } else { 10. };
            match (e.keystroke.key.as_str(), horizontal) {
                ("left", true) | ("up", false) => on_key(-step, cx),
                ("right", true) | ("down", false) => on_key(step, cx),
                ("home", _) => reset(cx),
                _ => return,
            }
            cx.stop_propagation();
            window.refresh();
        })
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            cx.stop_propagation();
            if e.click_count == 2 {
                on_reset(cx);
            } else {
                on_down(e.position, cx);
            }
        })
        .child(line.group_hover("splitter", move |s| s.bg(accent)));
    div().relative().flex_none().when(horizontal, |s| s.w(GAP)).when(!horizontal, |s| s.h(GAP)).child(grab)
}
