//! 逐处解决冲突：每个冲突块选我方、对方、两边都要，或者手动写结果；全部选好后保存并标记已解决。

use crate::diff_view::{code_line_h, code_size};
use crate::i18n::{error_text, t};
use crate::icons::Icon;
use crate::theme::{alpha, palette, FS_MD, FS_SM, HEAD_H, LH_BODY};
use crate::ui::{btn, label};
use engine::conflict::{Block, Conflict, Side};
use gpui::prelude::*;
use gpui::{div, px, relative, Context, Entity, EventEmitter, FontWeight, ScrollHandle, Subscription, Window};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::scroll::ScrollableElement;

pub enum ConflictEvent {
    /// 每个冲突块选了哪一边，按出现顺序
    Resolve(Vec<Side>),
    /// 整个文件取一边：true 取对方
    Take(bool),
    /// 用外部合并工具打开
    External,
}

enum Choice {
    Ours,
    Theirs,
    Both,
    Custom(Entity<TextareaState>),
}

pub struct ConflictView {
    conflict: Option<Conflict>,
    /// 读不出冲突内容的原因：显示它，不留着上一个文件的内容
    error: String,
    pub rebasing: bool,
    /// 配了外部合并工具时才有那个按钮
    pub external: bool,
    choices: Vec<Option<Choice>>,
    scroll: ScrollHandle,
    /// 各冲突块在滚动区里是第几个子元素，上一处 / 下一处用
    sections: Vec<usize>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ConflictEvent> for ConflictView {}

impl ConflictView {
    pub fn new() -> ConflictView {
        ConflictView { conflict: None, error: String::new(), rebasing: false, external: false, choices: Vec::new(), scroll: ScrollHandle::new(), sections: Vec::new(), _subs: Vec::new() }
    }

    pub fn set(&mut self, conflict: engine::Result<Conflict>, cx: &mut Context<Self>) {
        let (conflict, error) = match conflict {
            Ok(c) => (Some(c), String::new()),
            Err(e) => (None, e),
        };
        self.error = error;
        let n =conflict.as_ref().map_or(0, |c| c.blocks.iter().filter(|b| matches!(b, Block::Conflict { .. })).count());
        self.choices = (0..n).map(|_| None).collect();
        self.sections = conflict.as_ref().map_or(Vec::new(), |c| c.blocks.iter().enumerate().filter(|(_, b)| matches!(b, Block::Conflict { .. })).map(|(i, _)| i).collect());
        self.conflict = conflict;
        self._subs.clear();
        cx.notify();
    }

    fn choose(&mut self, index: usize, choice: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Block::Conflict { ours, theirs, .. }) = self.conflict.as_ref().and_then(|c| c.blocks.get(self.sections[index])) else { return };
        self.choices[index] = Some(match choice {
            "ours" => Choice::Ours,
            "theirs" => Choice::Theirs,
            "both" => Choice::Both,
            _ => {
                if matches!(self.choices[index], Some(Choice::Custom(_))) {
                    return;
                }
                let text = format!("{ours}{theirs}");
                let rows = text.lines().count().min(19) + 1;
                let state = cx.new(|cx| {
                    let mut s = TextareaState::new(window, cx).rows(rows);
                    s.set_value(text, window, cx);
                    s
                });
                self._subs.push(cx.subscribe(&state, |_, _, _: &InputEvent, cx| cx.notify()));
                Choice::Custom(state)
            }
        });
        cx.notify();
    }

    fn jump(&mut self, forward: bool, cx: &mut Context<Self>) {
        let top = self.scroll.top_item();
        let target = if forward { self.sections.iter().find(|&&s| s > top) } else { self.sections.iter().rev().find(|&&s| s < top) };
        if let Some(&ix) = target {
            self.scroll.scroll_to_item(ix);
            cx.notify();
        }
    }

    fn resolve(&mut self, cx: &mut Context<Self>) {
        let sides: Option<Vec<Side>> = self
            .choices
            .iter()
            .map(|c| {
                c.as_ref().map(|c| match c {
                    Choice::Ours => Side::Ours,
                    Choice::Theirs => Side::Theirs,
                    Choice::Both => Side::Both,
                    Choice::Custom(s) => Side::Custom(s.read(cx).value().to_string()),
                })
            })
            .collect();
        if let Some(sides) = sides {
            cx.emit(ConflictEvent::Resolve(sides));
        }
    }
}

impl Render for ConflictView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let t = t(cx);
        let Some(conflict) = &self.conflict else {
            let (color, text) = if self.error.is_empty() { (p.muted, t.pick_file.to_owned()) } else { (p.red_text, error_text(cx, &self.error)) };
            return div().flex_1().p(px(16.)).text_color(color).bg(p.bg).child(text).into_any_element();
        };
        let total = self.choices.len();
        let chosen = self.choices.iter().filter(|c| c.is_some()).count();
        // 冲突标记已被别处改掉时没有冲突块，也能直接标记为已解决
        let done = chosen == total;
        let (ours_deleted, theirs_deleted) = (conflict.ours_deleted, conflict.theirs_deleted);
        // 二进制、子模块、一边删掉了文件：只能整个文件取一边
        let whole = conflict.binary || conflict.submodule || ours_deleted || theirs_deleted;
        let what = if conflict.binary {
            t.conflict_binary.to_owned()
        } else if conflict.submodule {
            t.conflict_submodule.to_owned()
        } else if whole {
            (t.conflict_deleted)(ours_deleted, theirs_deleted).to_owned()
        } else if total == 0 {
            t.conflict_no_markers.to_owned()
        } else {
            (t.conflict_hint)(total)
        };
        let hint = format!("{what}{}", if self.rebasing { format!(" {}", t.rebase_conflict_hint) } else { String::new() });
        // 按钮一栏和左边文件栏的标题一样高，底边连成一条线；放不下时才换行。说明在下面单独一行，长了照样折行
        let mut header = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .min_h(HEAD_H)
            .px(px(12.))
            .py(px(5.))
            .border_b_1()
            .border_color(p.border)
            .bg(p.surface);
        let hint = div().flex_none().px(px(12.)).py(px(8.)).border_b_1().border_color(p.border).bg(alpha(p.orange, p.tint)).text_color(p.orange_text).text_size(FS_MD).line_height(relative(LH_BODY)).child(hint);
        if !whole && total > 0 {
            header = header
                .child(div().text_size(FS_SM).text_color(p.muted).whitespace_nowrap().child((t.conflict_chosen)(chosen, total)))
                .child(btn("conflict-prev").small().quiet().icon_size(Icon::Up, px(14.)).tip(t.conflict_previous).on_click(cx.listener(|this, _, _, cx| this.jump(false, cx))))
                .child(btn("conflict-next").small().quiet().icon_size(Icon::Down, px(14.)).tip(t.conflict_next).on_click(cx.listener(|this, _, _, cx| this.jump(true, cx))));
        }
        if self.external {
            header = header.child(btn("external-merge").small().text(t.external_tools.merge).on_click(cx.listener(|_, _, _, cx| cx.emit(ConflictEvent::External))));
        }
        // 按钮只写名字，git 命令在悬停提示里
        let (take_ours, take_theirs) = (if ours_deleted { t.take_ours_deleted } else { t.take_ours }, if theirs_deleted { t.take_theirs_deleted } else { t.take_theirs });
        header = header
            .child(btn("take-ours").small().text(take_ours).no_cmd().tip(take_ours).on_click(cx.listener(|_, _, _, cx| cx.emit(ConflictEvent::Take(false)))))
            .child(btn("take-theirs").small().text(take_theirs).no_cmd().tip(take_theirs).on_click(cx.listener(|_, _, _, cx| cx.emit(ConflictEvent::Take(true)))));
        if !whole {
            header = header.child(btn("resolve").small().primary().text(t.resolve).no_cmd().tip(t.resolve).disabled(!done).on_click(cx.listener(|this, _, _, cx| this.resolve(cx))));
        }

        // 长行折行显示：这里没有横向滚动，不折行就看不到行尾的改动
        let (size, line_h) = (code_size(cx), code_line_h(cx));
        let pre = |text: &str| div().px(px(16.)).py(px(4.)).text_size(size).line_height(line_h).child(text.to_owned());
        // 滚动条画在右边的留白里，不压住「使用此」之类的按钮
        let mut body = div().id("conflict-body").track_scroll(&self.scroll).size_full().overflow_y_scroll().pr(px(14.));
        let mut index = 0;
        for block in &conflict.blocks {
            body = match block {
                Block::Text { text } => body.child(pre(text).text_color(p.muted)),
                Block::Conflict { ours, theirs, ours_label, theirs_label } => {
                    let i = index;
                    index += 1;
                    let choice = &self.choices[i];
                    let custom = matches!(choice, Some(Choice::Custom(_)));
                    let dropped_ours = matches!(choice, Some(Choice::Theirs)) || custom;
                    let dropped_theirs = matches!(choice, Some(Choice::Ours)) || custom;
                    let side = |color, dropped: bool| div().border_l(px(3.)).border_color(color).bg(alpha(color, 0.08)).when(dropped, |s| s.opacity(0.35));
                    let bar = |name: &str, small: &str| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(12.))
                            .py(px(4.))
                            .text_size(FS_SM)
                            // 分支名、提交说明再长也只占这一行剩下的地方，右边的按钮不被挤出去
                            .child(div().flex_1().min_w_0().flex().items_baseline().font_weight(FontWeight::BOLD).child(label(name, true)).child(div().ml(px(8.)).min_w_0().flex_shrink(4.).truncate().font_weight(FontWeight::NORMAL).text_color(p.muted).child(small.to_owned())))
                    };
                    let shown = |text: &str| if text.is_empty() { t.empty_side.to_owned() } else { text.to_owned() };
                    let pick = |id: &'static str, text: &'static str, on: bool, which: &'static str, cx: &mut Context<Self>| btn((id, i)).small().text(text).on(on).on_click(cx.listener(move |this, _, window, cx| this.choose(i, which, window, cx)));
                    let mut section = div()
                        .my(px(8.))
                        .border_t_1()
                        .border_b_1()
                        .border_color(p.border)
                        .child(side(p.blue, dropped_ours).child(bar(t.ours, ours_label).when(!whole, |b| b.child(pick("use-ours", t.use_this, matches!(choice, Some(Choice::Ours)), "ours", cx)))).child(pre(&shown(ours)).when(dropped_ours, |s| s.line_through())))
                        .child(
                            side(p.green, dropped_theirs)
                                .child(bar(t.theirs, theirs_label).when(!whole, |b| {
                                    b.child(pick("use-theirs", t.use_this, matches!(choice, Some(Choice::Theirs)), "theirs", cx))
                                        .child(pick("use-both", t.use_both, matches!(choice, Some(Choice::Both)), "both", cx))
                                        .child(btn(("edit", i)).small().text(t.edit_result).on(custom).tip(t.edit_result_hint).on_click(cx.listener(move |this, _, window, cx| this.choose(i, "custom", window, cx))))
                                }))
                                .child(pre(&shown(theirs)).when(dropped_theirs, |s| s.line_through())),
                        );
                    if let Some(Choice::Custom(state)) = choice {
                        section = section.child(side(p.orange, false).child(bar(t.edit_result_label, "")).child(div().mx(px(16.)).mb(px(8.)).child(Textarea::new(state).text_size(size))));
                    }
                    body.child(section)
                }
            };
        }
        div().flex().flex_col().flex_1().min_w_0().min_h_0().bg(p.bg).child(header).child(hint).child(div().relative().flex_1().min_h_0().child(body).vertical_scrollbar(&self.scroll)).into_any_element()
    }
}
