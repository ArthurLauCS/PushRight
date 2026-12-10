//! 版本输入框：可以直接输入提交号、版本表达式，也可以从分组的分支和标签里选。

use crate::i18n::t;
use crate::icons::Icon;
use crate::repo_view::RepoView;
use crate::rules::revision_options;
use crate::theme::{palette, CONTROL_SM, FS_SM, R_LG, R_SM};
use crate::ui::btn;
use gpui::prelude::*;
use gpui::{anchored, canvas, deferred, div, px, Context, Entity, EventEmitter, KeyDownEvent, SharedString, Subscription, WeakEntity, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::Sizable;
use std::cell::Cell;
use std::rc::Rc;

/// 从列表里选中或按回车确认了一个版本（AI 审查页换目标分支）
pub struct Picked(pub String);

pub struct RevisionPicker {
    input: Entity<InputState>,
    repo: WeakEntity<RepoView>,
    label: &'static str,
    open: bool,
    query: String,
    active: Option<usize>,
    width: Rc<Cell<f32>>,
    /// 小号输入框和按钮（24px 高），放进工具栏时和旁边的小按钮一样高
    compact: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Picked> for RevisionPicker {}

impl RevisionPicker {
    pub fn new(repo: WeakEntity<RepoView>, label: &'static str, value: &str, window: &mut Window, cx: &mut Context<Self>) -> RevisionPicker {
        let placeholder = t(cx).tools.select_revision;
        let value = value.to_owned();
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(placeholder);
            s.set_value(value, window, cx);
            s
        });
        let subs = vec![cx.subscribe(&input, |this, input, e: &InputEvent, cx| {
            match e {
                InputEvent::Change => {
                    this.query = input.read(cx).value().to_string();
                    this.active = None;
                    this.open = true;
                }
                InputEvent::Focus => this.show(),
                InputEvent::Blur => this.open = false,
                InputEvent::PressEnter { .. } => {}
            }
            cx.notify();
        })];
        RevisionPicker { input, repo, label, open: false, query: String::new(), active: None, width: Rc::new(Cell::new(240.)), compact: false, _subs: subs }
    }

    pub fn compact(mut self) -> RevisionPicker {
        self.compact = true;
        self
    }

    pub fn value(&self, cx: &gpui::App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    pub fn set_value(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value(value, window, cx));
    }

    fn show(&mut self) {
        self.query.clear();
        self.active = None;
        self.open = true;
    }

    fn names(&self, cx: &gpui::App) -> Vec<String> {
        let Some(repo) = self.repo.upgrade() else { return Vec::new() };
        revision_options(&repo.read(cx).refs, &self.query).into_iter().flat_map(|(_, l)| l.into_iter().map(|o| o.name)).collect()
    }

    fn pick(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| {
            s.set_value(name, window, cx);
            s.focus(window, cx);
        });
        self.open = false;
        self.active = None;
        cx.notify();
        self.confirm(cx);
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let value = self.value(cx);
        cx.emit(Picked(value));
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.names(cx).len();
        match e.keystroke.key.as_str() {
            "escape" if self.open => {
                self.open = false;
                cx.stop_propagation();
            }
            "down" | "up" => {
                cx.stop_propagation();
                if !self.open {
                    self.show();
                }
                if n > 0 {
                    self.active = Some(match (e.keystroke.key.as_str(), self.active) {
                        ("down", Some(i)) => (i + 1) % n,
                        ("down", None) => 0,
                        (_, Some(0)) | (_, None) => n - 1,
                        (_, Some(i)) => i - 1,
                    });
                }
            }
            "enter" if self.open => {
                if let Some(name) = self.active.and_then(|i| self.names(cx).into_iter().nth(i)) {
                    cx.stop_propagation();
                    return self.pick(name, window, cx);
                }
                self.open = false;
                self.confirm(cx);
            }
            // 列表收着时按回车：确认输入的版本
            "enter" => self.confirm(cx),
            _ => return,
        }
        cx.notify();
    }
}

impl Render for RevisionPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let t = t(cx);
        let width = self.width.clone();
        let measure = canvas(move |b, _, _| width.set(f32::from(b.size.width)), |_, _, _, _| {}).absolute().size_full();
        let compact = self.compact;
        // 小号：输入框自带的 h() 只管多行，单行用最小高度撑到和小按钮一样高
        let input = if compact { Input::new(&self.input).small().min_h(CONTROL_SM).text_size(FS_SM) } else { Input::new(&self.input) };
        let open_btn = if compact { btn("picker-open").small() } else { btn("picker-open") };
        let mut el = div()
            .relative()
            .flex_1()
            .min_w(px(200.))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .when(!self.label.is_empty(), |s| s.child(div().mb(px(4.)).text_color(p.muted).child(self.label)))
            .child(
                div()
                    .relative()
                    .flex()
                    .gap(px(4.))
                    .child(measure)
                    .child(div().flex_1().min_w_0().child(input))
                    .child(open_btn.icon_size(Icon::Down, px(14.)).tip(t.tools.select_revision).on_click(cx.listener(|this, _, window, cx| {
                        if this.open {
                            this.open = false;
                        } else {
                            this.input.update(cx, |s, cx| s.focus(window, cx));
                            this.show();
                        }
                        cx.notify();
                    }))),
            );
        if self.open {
            let Some(repo) = self.repo.upgrade() else { return el };
            let groups = revision_options(&repo.read(cx).refs, &self.query);
            let names = [("current", t.tools.current_branches), ("common", t.tools.common_branches), ("branches", t.branches), ("remotes", t.remotes), ("tags", t.tags), ("other", t.tools.other_refs)];
            let heading = |text: &str| div().p(px(8.)).text_size(FS_SM).text_color(p.muted).child(text.to_owned());
            // 至少 260 宽：输入框窄时远程分支名也写得下
            let list = div()
                .id("picker-list")
                .w(px(self.width.get()))
                .min_w(px(260.))
                .max_h(px(320.))
                .flex()
                .flex_col()
                .overflow_hidden()
                .bg(p.bg)
                .border_1()
                .border_color(p.border)
                .rounded(R_LG)
                .shadow(crate::theme::overlay_shadow(&p))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.open = false;
                    cx.notify();
                }));
            // 选项按内容定高，到 320px 上限时在框里滚动；右边多留的空隙给滚动条
            let mut rows = div().h_auto().p(px(4.)).pr(px(14.)).overflow_y_scrollbar().id("picker-rows");
            if groups.is_empty() {
                rows = rows.child(heading(t.tools.no_matching_refs));
            }
            let mut index = 0;
            for (key, items) in groups {
                rows = rows.child(heading(names.iter().find(|(k, _)| *k == key).map_or(key, |(_, n)| n)));
                for o in items {
                    let active = self.active == Some(index);
                    index += 1;
                    let name = o.name.clone();
                    rows = rows.child(
                        div()
                            .id(SharedString::from(format!("pick-{}", o.name)))
                            .min_w_0()
                            .truncate()
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(R_SM)
                            .when(active, |s| s.bg(p.selection))
                            .when(!active, |s| s.hover(|s| s.bg(p.hover)))
                            .cursor_pointer()
                            .tooltip({
                                let tip: SharedString = o.name.clone().into();
                                move |window, cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                            })
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.pick(name.clone(), window, cx);
                            }))
                            .child(o.label.clone()),
                    );
                }
            }
            el = el.child(deferred(anchored().child(div().mt(px(4.)).child(list.child(rows)))).with_priority(1));
        }
        el
    }
}
