//! 各页面共用的小部件：按钮的几种样式（对应原来的 .btn / .primary / .danger / .quiet / .small / .icon / .on）、
//! 文案末尾的 git 命令、分隔线、可点掉的筛选条件。

use crate::icons::{icon, Icon};
use crate::theme::{alpha, palette, Palette, CONTROL_SM, FS_BASE, FS_SM, HEAD_H, R_LG, R_MD};
use gpui::prelude::*;
use gpui::{div, px, relative, AnyElement, App, ClickEvent, ElementId, Hsla, Pixels, SharedString, Window};
use gpui_component::tooltip::Tooltip;

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// 文案末尾的「（git …）」拆出来单独排：名字是主角，命令退后；地方不够时由调用方关掉。
/// 放不下时命令先缩成省略号，名字最后才缩
pub fn label(text: &str, show_cmd: bool) -> AnyElement {
    match text.strip_suffix('）').and_then(|t| t.rfind("（git ").map(|at| (&t[..at], &t[at + "（".len()..]))) {
        Some((name, cmd)) => {
            // 名字不跟着按比例缩（缩零点几像素也会出省略号），比整行还长时才省略
            let row = div().flex().items_baseline().min_w_0().child(div().flex_shrink_0().max_w(relative(1.)).min_w_0().truncate().child(name.to_owned()));
            if show_cmd {
                row.child(div().ml(px(8.)).min_w_0().truncate().text_size(FS_SM).opacity(0.7).child(cmd.to_owned())).into_any_element()
            } else {
                row.into_any_element()
            }
        }
        None => div().child(text.to_owned()).into_any_element(),
    }
}

/// 去掉末尾 git 命令的名字：工具栏只放名字，命令在悬停提示和确认框里
pub fn name_only(text: &str) -> &str {
    text.strip_suffix('）').and_then(|t| t.rfind("（git ").map(|at| &t[..at])).unwrap_or(text)
}

#[derive(IntoElement)]
pub struct Btn {
    id: ElementId,
    text: Option<SharedString>,
    icon: Option<(Icon, Pixels)>,
    primary: bool,
    danger: bool,
    quiet: bool,
    small: bool,
    on: bool,
    disabled: bool,
    show_cmd: bool,
    shrink: bool,
    tip: Option<SharedString>,
    height: Option<Pixels>,
    pad: Option<Pixels>,
    on_click: Option<Handler>,
}

pub fn btn(id: impl Into<ElementId>) -> Btn {
    Btn {
        id: id.into(),
        text: None,
        icon: None,
        primary: false,
        danger: false,
        quiet: false,
        small: false,
        on: false,
        disabled: false,
        show_cmd: true,
        shrink: false,
        tip: None,
        height: None,
        pad: None,
        on_click: None,
    }
}

impl Btn {
    pub fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.text = Some(text.into());
        self
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some((icon, px(16.)));
        self
    }
    pub fn icon_size(mut self, icon: Icon, size: Pixels) -> Self {
        self.icon = Some((icon, size));
        self
    }
    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn danger_if(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// 不显示文案末尾的 git 命令
    pub fn no_cmd(mut self) -> Self {
        self.show_cmd = false;
        self
    }
    /// 地方不够时跟着变窄，文字末尾缩成省略号（文字是提交说明之类可长可短的内容时用）
    pub fn shrink(mut self) -> Self {
        self.shrink = true;
        self
    }
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }
    pub fn h(mut self, height: Pixels) -> Self {
        self.height = Some(height);
        self
    }
    /// 左右内边距，默认普通 12px、小号 8px
    pub fn px(mut self, pad: Pixels) -> Self {
        self.pad = Some(pad);
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Btn {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette(cx).clone();
        let icon_only = self.text.is_none();
        let h = self.height.unwrap_or(if self.small { CONTROL_SM } else { px(28.) });
        // 停用的主按钮按普通按钮画，强调色只留给能点的按钮；字重不变，启用时宽度不跳
        let primary = self.primary && !self.disabled;
        // 无边框的按钮平时用淡色，开着的铺选中底、描强调色细边
        let (bg, fg, border) = match (primary, self.danger, self.quiet, self.on) {
            (true, true, ..) => (p.red, p.on_danger, p.red),
            (true, false, ..) => (p.accent, p.on_accent, p.accent),
            (_, _, _, true) => (p.selection, p.text, p.accent_border),
            (_, true, ..) => (alpha(p.bg, 0.), p.red_text, p.border),
            (_, _, true, _) => (alpha(p.bg, 0.), p.muted, alpha(p.bg, 0.)),
            _ => (p.raised, p.text, p.border),
        };
        let mut el = div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .h(h)
            .border_1()
            .border_color(border)
            .rounded(R_MD)
            .bg(bg)
            .text_color(fg)
            .whitespace_nowrap();
        el = if icon_only { el.w(h) } else { el.px(self.pad.unwrap_or(if self.small { px(8.) } else { px(12.) })) };
        if self.small {
            el = el.text_size(FS_SM);
        }
        if self.primary {
            el = el.font_weight(gpui::FontWeight::BOLD);
        }
        if let Some((name, size)) = self.icon {
            el = el.child(icon(name, size, fg));
        }
        if let Some(text) = &self.text {
            el = if self.shrink { el.flex_shrink(1.).min_w_0().justify_start().child(div().min_w_0().truncate().child(text.clone())) } else { el.child(label(text, self.show_cmd)) };
        }
        if let Some(tip) = self.tip {
            el = el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        }
        if self.disabled {
            return el.opacity(0.45);
        }
        let (danger, quiet, on) = (self.danger, self.quiet, self.on);
        el = el.cursor_pointer().hover(move |s| match (primary, danger, quiet, on) {
            // 主操作提亮一档；危险操作描红、铺一层红淡底；无边框的只铺一层悬停色
            (true, ..) => s.opacity(0.9),
            (_, true, ..) => s.border_color(p.red).bg(alpha(p.red, p.tint)),
            (_, _, _, true) => s,
            (_, _, true, _) => s.bg(p.hover).text_color(p.text),
            _ => s.bg(p.hover).border_color(p.border_strong),
        });
        if let Some(f) = self.on_click {
            el = el.on_click(move |e, window, cx| {
                cx.stop_propagation();
                f(e, window, cx)
            });
        }
        el
    }
}

/// 竖分隔线（按钮组之间）
pub fn sep(cx: &App) -> impl IntoElement {
    div().w(px(1.)).h(px(16.)).mx(px(4.)).flex_none().bg(palette(cx).border)
}

/// 浮在窗口底色上的一块面板：圆角、细边、内容裁在圆角里。并排的面板之间留 `theme::GAP`
pub fn pane(p: &Palette) -> gpui::Div {
    div().flex().flex_col().min_w_0().min_h_0().overflow_hidden().bg(p.bg).border_1().border_color(p.border).rounded(R_LG)
}

/// 面板顶上的标题栏：同一页并排的几栏都用它，底边连成一条线
pub fn pane_head(p: &Palette) -> gpui::Div {
    div().flex().flex_none().items_center().gap(px(8.)).h(HEAD_H).px(px(12.)).bg(p.surface).border_b_1().border_color(p.border).text_size(FS_BASE)
}

/// 选中行左边 3px 的强调色轨，上下各缩 5px，跟着圆角行走。所在行要 `.relative()`
pub fn rail(p: &Palette) -> impl IntoElement {
    div().absolute().left_0().top(px(5.)).bottom(px(5.)).w(px(3.)).rounded(px(2.)).bg(p.accent)
}

/// 状态字母的颜色：新增和未跟踪绿，删除和冲突红，重命名 / 复制蓝，其余（修改、类型变化）橙；
/// 冲突列表里已解决的 ✓ 绿、未解决的 ! 红
pub fn status_color(status: char, p: &Palette) -> Hsla {
    match status {
        'A' | '?' | '✓' => p.green_text,
        'D' | 'U' | '!' => p.red_text,
        'R' | 'C' => p.blue_text,
        _ => p.orange_text,
    }
}

/// 增删的行数：绿色 +N、红色 −M，为 0 的一边不写
pub fn change_counts(added: u32, deleted: u32, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap(px(6.))
        .text_size(FS_SM)
        .when(added > 0, |s| s.child(div().text_color(p.green_text).child(format!("+{added}"))))
        .when(deleted > 0, |s| s.child(div().text_color(p.red_text).child(format!("−{deleted}"))))
}

/// 可点掉的筛选条件：提交图的作者聚焦、分支筛选。名字长时缩成省略号，不盖住旁边的列头
pub fn chip(id: impl Into<ElementId>, text: impl Into<SharedString>, color: Hsla, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div()
        .id(id)
        .min_w_0()
        .max_w(px(240.))
        .truncate()
        .px(px(8.))
        .border_1()
        .border_color(color)
        .rounded(R_MD)
        .text_size(FS_SM)
        .text_color(color)
        .cursor_pointer()
        .child(text.into())
        .on_click(f)
}

/// 下拉框的一项：显示的文字和存下来的值分开
#[derive(Clone)]
pub struct Opt {
    pub value: SharedString,
    pub label: SharedString,
}

impl Opt {
    pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Opt {
        Opt { value: value.into(), label: label.into() }
    }
}

impl gpui_component::searchable_list::SearchableListItem for Opt {
    type Value = SharedString;
    fn title(&self) -> SharedString {
        self.label.clone()
    }
    /// 收起的下拉框只写名字，末尾的 git 命令留给展开的列表
    fn display_title(&self) -> Option<AnyElement> {
        Some(div().min_w_0().truncate().child(name_only(&self.label).to_owned()).into_any_element())
    }
    fn value(&self) -> &SharedString {
        &self.value
    }
}
