//! 提交详情（也用于贮藏详情、版本比较和 PR 改动的文件）：顶部常驻提交信息条（版本比较没有），下面左边改动的文件、右边选中文件的 diff。
//! PR 的 diff 里显示行评论，也能选行发评论。diff 工具栏能进禅模式，只留这个视图铺满窗口。

use crate::author::author_color;
use crate::diff_view::{self, DiffPrefs, DiffView, Mode, Pager};
use crate::file_tree::{file_list_bar, file_row, filter_input, folder_row, tree_rows, FileRow, TreeRow};
use crate::git::{self, Session};
use crate::i18n::{error_text, lookup, t};
use crate::layout::{self, layout, Key};
use crate::repo_view::RepoView;
use crate::store;
use crate::icons::{icon, Icon};
use crate::theme::{palette, CONTROL_SM, FS_MD, FS_SM, LH_BODY, R_SM};
use crate::ui::{btn, pane_head};
use crate::time::fmt_time;
use engine::detail::{Detail, FileChange};
use engine::forge::{Anchor, Note};
use gpui::prelude::*;
use gpui::{div, px, relative, uniform_list, AnyView, App, ClipboardItem, Context, Entity, FontWeight, MouseButton, MouseDownEvent, SharedString, Subscription, UniformListScrollHandle, WeakEntity, Window};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::tooltip::Tooltip;
use std::cell::Cell;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

/// diff 从哪里取
#[derive(Clone, PartialEq)]
pub enum Source {
    Commit,
    Stash,
    /// 版本比较：两端
    Compare(String, String),
}

impl Source {
    /// 「已查看」记录的键里用的名字，和网页版一致
    pub fn mode(&self) -> &'static str {
        match self {
            Source::Commit => "commit",
            Source::Stash => "stash",
            Source::Compare(..) => "compare",
        }
    }
}

pub struct DetailView {
    session: Arc<Session>,
    repo: WeakEntity<RepoView>,
    detail: Option<Detail>,
    source: Source,
    /// 正在看 diff 的文件
    file: Option<String>,
    /// 提交信息条展开了正文；换提交时收起
    body_open: bool,
    /// 上一帧的宽度，算文件栏的上限
    width: Rc<Cell<f32>>,
    diff: Entity<DiffView>,
    error: String,
    filter: Entity<InputState>,
    closed: HashSet<String>,
    scroll: UniformListScrollHandle,
    reviewed: Vec<String>,
    review_key: String,
    /// 版本比较里不显示作者、提交号这些
    pub comparison: bool,
    /// 嵌在仓库工具里（变基预览）：父提交只显示不跳转，跳到提交图会离开仓库工具
    pub embedded: bool,
    /// PR 所有文件的行评论
    pub notes: Vec<Note>,
    /// 给了就能在 diff 里选行发评论
    pub on_comment: Option<Rc<dyn Fn(Anchor, &mut Window, &mut App)>>,
    request: usize,
    _subs: Vec<Subscription>,
}

impl DetailView {
    pub fn new(session: Arc<Session>, repo: WeakEntity<RepoView>, window: &mut Window, cx: &mut Context<Self>) -> DetailView {
        let diff = cx.new(DiffView::new);
        let me: AnyView = cx.entity().into();
        diff.update(cx, |d, _| d.zen = Some(Rc::new(me.downgrade())));
        let filter = filter_input(window, cx);
        let subs = vec![
            // 只换 diff 选项时留着旧内容等新结果，不先清空
            cx.observe_global::<DiffPrefs>(|this, cx| this.load_diff(cx)),
            cx.subscribe(&filter, |_, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        DetailView {
            session,
            repo,
            detail: None,
            source: Source::Commit,
            file: None,
            body_open: false,
            width: Rc::new(Cell::new(1000.)),
            diff,
            error: String::new(),
            filter,
            closed: HashSet::new(),
            scroll: UniformListScrollHandle::new(),
            reviewed: Vec::new(),
            review_key: String::new(),
            comparison: false,
            embedded: false,
            notes: Vec::new(),
            on_comment: None,
            request: 0,
            _subs: subs,
        }
    }

    pub fn file_count(&self) -> usize {
        self.detail.as_ref().map_or(0, |d| d.files.len())
    }

    pub fn set(&mut self, detail: Option<Detail>, source: Source, review_key: String, cx: &mut Context<Self>) {
        self.reviewed = store::get(cx, &review_key).unwrap_or_default();
        self.review_key = review_key;
        self.detail = detail;
        self.source = source;
        self.file = None;
        self.body_open = false;
        self.error.clear();
        self.diff.update(cx, |d, cx| d.clear(cx));
        cx.notify();
    }

    /// 当前文件的行评论
    fn file_notes(&self) -> Vec<Note> {
        self.notes.iter().filter(|n| self.file.as_ref() == Some(&n.path)).cloned().collect()
    }

    /// 只换评论（刚发了一条）：diff 停在原处
    pub fn set_notes(&mut self, notes: Vec<Note>, cx: &mut Context<Self>) {
        self.notes = notes;
        let notes = self.file_notes();
        self.diff.update(cx, |d, cx| d.set_notes(notes, cx));
    }

    fn open(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.file = path;
        self.diff.update(cx, |d, cx| d.clear(cx));
        self.load_diff(cx);
    }

    fn load_diff(&mut self, cx: &mut Context<Self>) {
        let (Some(detail), Some(file)) = (self.detail.as_ref(), self.file.clone()) else { return };
        self.request += 1;
        let request = self.request;
        self.error.clear();
        let session = self.session.clone();
        let id = detail.id.clone();
        let change = detail.files.iter().find(|f| f.path == file);
        let (old_path, status) = (change.and_then(|f| f.old_path.clone()), change.map(|f| f.status));
        let opts = diff_view::options(cx);
        let source = self.source.clone();
        let anchor = Anchor { path: file.clone(), old_path: old_path.clone().unwrap_or_else(|| file.clone()), ..Default::default() };
        let (s, src, f, op, i) = (session.clone(), source.clone(), file.clone(), old_path.clone(), id.clone());
        let job = move || match &src {
            Source::Commit => engine::diff::commit_with(&s.repo, &i, &f, opts),
            Source::Stash => engine::diff::stash_with(&s.repo, &i, &f, opts),
            Source::Compare(left, right) => engine::diff::between_with(&s.repo, left, right, &f, op.as_deref(), opts),
        };
        let pager: Pager = std::rc::Rc::new(move |skip| {
            let (s, source, file, old_path, id) = (session.clone(), source.clone(), file.clone(), old_path.clone(), id.clone());
            Box::new(move || match &source {
                Source::Compare(left, right) => engine::diff::page_with(&s.repo, "compare", left, right, &file, old_path.as_deref(), skip, opts),
                other => engine::diff::page_with(&s.repo, other.mode(), "", &id, &file, None, skip, opts),
            })
        });
        git::bg(cx, job, move |this, r, cx| {
            if request != this.request {
                return;
            }
            match r {
                Ok(d) => {
                    let path = this.file.clone().unwrap_or_default();
                    let notes = this.file_notes();
                    let on_comment = this.on_comment.clone().map(|f| Rc::new(move |from, to, window: &mut Window, cx: &mut App| f(Anchor { from, to, ..anchor.clone() }, window, cx)) as diff_view::Comment);
                    this.diff.update(cx, |v, cx| {
                        v.notes = notes;
                        v.on_comment = on_comment;
                        v.status = status;
                        v.set(Some(d), &path, Mode::Readonly, Some(pager), None, None, cx)
                    });
                }
                Err(e) => this.error = error_text(cx, &e),
            }
            cx.notify();
        })
        .detach();
    }

    fn review(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.reviewed.iter().any(|p| p == path) {
            self.reviewed.retain(|p| p != path);
        } else {
            self.reviewed.push(path.to_owned());
        }
        if !self.review_key.is_empty() {
            store::set(cx, &self.review_key, &self.reviewed);
        }
        cx.notify();
    }

    fn file_row(&mut self, f: &FileChange, depth: Option<usize>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = t(cx);
        let path = f.path.clone();
        let (p1, p2, p3) = (path.clone(), path.clone(), path.clone());
        let gone = f.status == 'D';
        // 勾「已审阅」不打开这个文件
        let reviewed = div()
            .id("reviewed")
            .flex_none()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(Checkbox::new(SharedString::from(format!("reviewed-{path}"))).checked(self.reviewed.contains(&path)).tooltip(t.tools.reviewed).on_click(cx.listener(move |this, _, _, cx| this.review(&p1, cx))));
        let row = FileRow {
            id: format!("file-{path}").into(),
            path: path.clone(),
            old_path: f.old_path.clone(),
            status: f.status,
            depth,
            selected: self.file.as_deref() == Some(&f.path),
            lines: f.lines,
            dim: false,
            note: lookup(t.status, &f.status.to_string()).map(str::to_owned),
        };
        file_row(row, Some(reviewed.into_any_element()), None, None, cx)
            .on_click(cx.listener(move |this, _, _, cx| {
                let next = if this.file.as_deref() == Some(&p2) { None } else { Some(p2.clone()) };
                this.open(next, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                // 文件菜单按单个提交取补丁，和比较的两端对不上
                let Some(id) = this.detail.as_ref().filter(|_| !this.comparison).map(|d| d.id.clone()) else { return };
                let (at, file) = (e.position, p3.clone());
                let _ = this.repo.update(cx, |r, cx| r.commit_file_menu(at, id, file, gone, window, cx));
            }))
    }

    /// 顶部常驻的提交信息条：标题，作者、时间、复制提交号，有正文时能展开（正文高了出滚动条）
    fn render_strip(&self, detail: &Detail, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let t = t(cx);
        let (subject, body) = detail.message.split_once('\n').map_or((detail.message.as_str(), ""), |(s, b)| (s, b.trim()));
        // 作者的悬停提示：邮箱；提交者或提交时间和作者不同时也写上
        let mut who = format!("{} <{}>", detail.author, detail.author_email);
        if detail.committer != detail.author || detail.committer_time != detail.author_time {
            who = format!("{who}\n{} {} · {}", t.committer, detail.committer, fmt_time(cx, detail.committer_time));
        }
        let id = detail.id.clone();
        let hash = div()
            .id("copy-hash")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(22.))
            .px(px(6.))
            .rounded(R_SM)
            .border_1()
            .border_color(p.border)
            .bg(p.bg)
            .text_color(p.text)
            .cursor_pointer()
            .hover(|s| s.border_color(p.accent).text_color(p.accent))
            .tooltip(move |window, cx| Tooltip::new(t.copy_id).build(window, cx))
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(id.clone())))
            .child(icon(Icon::Copy, px(12.), p.muted))
            .child(detail.id[..8.min(detail.id.len())].to_owned());
        let toggle = (!body.is_empty()).then(|| {
            btn("toggle-body").small().quiet().text(if self.body_open { t.hide_body } else { t.show_body }).on_click(cx.listener(|this, _, _, cx| {
                this.body_open = !this.body_open;
                cx.notify();
            }))
        });
        // 按小按钮的高度定高：有没有「展开正文」按钮，信息条都一样高，换提交时下面的文件栏不跳
        let meta = div()
            .flex()
            .flex_none()
            .items_center()
            .h(CONTROL_SM)
            .gap(px(10.))
            .text_size(FS_SM)
            .text_color(p.muted)
            .child(div().id("strip-author").max_w(px(200.)).truncate().font_weight(FontWeight::BOLD).text_color(author_color(&detail.author, cx)).tooltip(move |window, cx| Tooltip::new(who.clone()).build(window, cx)).child(detail.author.clone()))
            .child(fmt_time(cx, detail.author_time))
            .child(hash)
            .children(toggle);
        let text = div()
            .id("commit-body")
            .min_w_0()
            .h_auto()
            .max_h(px(160.))
            .overflow_y_scrollbar()
            .pt(px(6.))
            .pr(px(16.))
            .border_t_1()
            .border_color(p.border)
            .text_color(p.muted)
            .line_height(relative(LH_BODY))
            .child(div().max_w(px(740.)).child(body.to_owned()));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .gap(px(6.))
            .px(px(14.))
            .py(px(9.))
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .child(div().flex().items_center().gap(px(12.)).min_w_0().child(div().flex_1().min_w_0().truncate().text_size(FS_MD).font_weight(FontWeight::BOLD).child(subject.to_owned())).child(meta))
            .when(self.body_open && !body.is_empty(), |s| s.child(text))
    }

    /// 文件栏标题右边的父提交：点了在提交图里跳过去；嵌在仓库工具里只显示
    fn render_parents(&self, detail: &Detail, cx: &App) -> impl IntoElement {
        let p = palette(cx).clone();
        let embedded = self.embedded;
        div().flex().min_w_0().flex_shrink(4.).overflow_hidden().gap(px(8.)).text_size(FS_SM).text_color(p.muted).child(div().flex_none().child(t(cx).parents)).children(detail.parents.iter().map(|parent| {
            let id = parent.clone();
            let repo = self.repo.clone();
            div()
                .id(SharedString::from(format!("parent-{parent}")))
                .flex_none()
                .text_color(if embedded { p.muted } else { p.accent })
                .when(!embedded, |s| s.cursor_pointer().hover(|s| s.underline()))
                .child(parent[..8.min(parent.len())].to_owned())
                .on_click(move |_, _, cx| {
                    if !embedded {
                        let _ = repo.update(cx, |r, cx| r.jump(&id, cx));
                    }
                })
        }))
    }
}

impl Render for DetailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = window;
        let p = palette(cx).clone();
        let t = t(cx);
        let Some(detail) = self.detail.clone() else {
            return div().flex_1().p(px(16.)).text_color(p.muted).text_size(FS_MD).child(t.no_selection).into_any_element();
        };
        let l = layout(cx);
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let files: Vec<FileChange> = detail.files.iter().filter(|f| query.is_empty() || f.path.to_lowercase().contains(&query)).cloned().collect();
        let me = cx.entity().downgrade();
        let fold = {
            let me = me.clone();
            move |open: bool, cx: &mut gpui::App| {
                let _ = me.update(cx, |this, cx| {
                    this.closed = if open { HashSet::new() } else { tree_rows(&this.detail.as_ref().map(|d| d.files.clone()).unwrap_or_default(), |f| &f.path, &HashSet::new()).into_iter().filter(|r| r.item.is_none()).map(|r| r.key).collect() };
                    cx.notify();
                });
            }
        };
        // 只渲染看得见的行，上千个文件的提交和分支对比也不拖慢每一帧
        let tree = diff_view::prefs(cx).tree;
        let rows = Rc::new(if tree {
            tree_rows(&files, |f| &f.path, &self.closed)
        } else {
            files.into_iter().map(|f| TreeRow { key: f.path.clone(), depth: 0, name: String::new(), item: Some(f), items: Vec::new(), open: false }).collect()
        });
        let rows = uniform_list(
            "detail-files",
            rows.len(),
            cx.processor(move |this: &mut DetailView, range: Range<usize>, _window: &mut Window, cx: &mut Context<DetailView>| {
                range
                    .map(|ix| {
                        let row = &rows[ix];
                        match &row.item {
                            Some(f) => this.file_row(f, tree.then_some(row.depth), cx).into_any_element(),
                            None => {
                                let key = row.key.clone();
                                folder_row(format!("folder-{}", row.key).into(), &row.name, row.items.len(), row.open, row.depth, None, cx)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.closed.remove(&key) {
                                            this.closed.insert(key.clone());
                                        }
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        // 文件栏的上限按这个视图上一帧的宽度算，同一个数交给分隔条，拖动不会出现死区
        let max = 640f32.min(self.width.get() * 0.45).max(200.);
        let parents = (!self.comparison && !detail.parents.is_empty()).then(|| self.render_parents(&detail, cx));
        let list = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(l.files.min(max).max(200.)))
            .bg(p.bg)
            .border_r_1()
            .border_color(p.border)
            // 合并提交的父提交多，栏窄时它先缩，「改动文件 (N)」留着
            .child(pane_head(&p).child(div().min_w_0().truncate().font_weight(FontWeight::BOLD).child((t.files)(detail.files.len()))).child(div().flex_1()).children(parents))
            .child(div().pt(px(4.)).child(file_list_bar(&self.filter, fold, cx)))
            .child(div().relative().flex_1().min_h_0().child(rows).vertical_scrollbar(&self.scroll));
        let right = if self.error.is_empty() {
            self.diff.clone().into_any_element()
        } else {
            div().p(px(16.)).text_color(p.muted).text_size(FS_MD).child(self.error.clone()).into_any_element()
        };
        let width = self.width.clone();
        let measure = gpui::canvas(move |b, _, _| width.set(f32::from(b.size.width)), |_, _, _, _| {}).absolute().size_full();
        // 文件栏和 diff 之间的缝露出浅一级的底色，两边各一条细线
        let body = div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(p.surface)
            .child(measure)
            .child(list)
            .child(layout::splitter("split-files", Key::Files, true, 200., max, false, cx))
            .child(div().flex().flex_1().min_w_0().min_h_0().bg(p.bg).border_l_1().border_color(p.border).child(right));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!self.comparison, |s| s.child(self.render_strip(&detail, cx)))
            .child(body)
            .into_any_element()
    }
}
