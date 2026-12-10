//! 一个文件的 diff：上方一条顶栏，左边状态字母、路径和增删行数，右边工具（上一处 / 下一处、忽略空白、隐藏字符、换行、上下文行数、整个文件、并排），
//! 下面按区块显示，成对的删除行和新增行标出改动的词；本地更改里可以按区块、按行暂存或丢弃，PR 里在行号上拖选几行发评论、已有的行评论显示在所在行下面。
//! 带文件列表的 diff 可以进禅模式：只剩文件列表和 diff 铺满窗口。只渲染看得见的行，几千行的 diff 滚动也不卡。

use crate::highlight::{highlight_hunk, Spans, Token};
use crate::i18n::{error_text, t};
use crate::icons::{icon, Icon};
use crate::layout;
use crate::store;
use crate::theme::{alpha, palette, Palette, FS_MD, FS_SM, HEAD_H, LH_BODY, R_MD, R_SM};
use crate::time::fmt_time;
use crate::ui::{btn, change_counts, label, sep, status_color, Btn};
use engine::ai::scope::LineRange;
use engine::diff::{Diff, Line, Options};
use engine::forge::{spot, Note, Spot};
use gpui::prelude::*;
use gpui::{actions, div, img, list, px, relative, AnyElement, AnyView, AnyWeakView, App, ClipboardItem, Context, Entity, FocusHandle, FontStyle, FontWeight, Global, HighlightStyle, Hsla, KeyDownEvent, ListAlignment, ListOffset, ListState, MouseButton, Pixels, ScrollWheelEvent, SharedString, StyledText, Task, Window};
use gpui_component::tooltip::Tooltip;
use gpui_component::scroll::ScrollableElement;
use gpui_component::ActiveTheme;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

/// 上下文行数的档位，减少 / 增加按钮在两头禁用
pub const CONTEXT_STEPS: [u32; 7] = [0, 1, 3, 6, 12, 25, 50];
/// 大文件只显示前这么多行，其余走只读分页预览
const MAX_LINES: usize = 5000;
const LINE_H: f32 = 20.;

/// diff 工具栏和文件列表的显示偏好，存设置的 diffPrefs，所有页签共用一份
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiffPrefs {
    pub ignore_ws: bool,
    pub hidden: bool,
    pub wrap: bool,
    pub side_by_side: bool,
    pub context: u32,
    /// 变更文件按文件夹显示
    pub tree: bool,
    /// 本地更改的未暂存栏不列已审阅、审阅后也没再改的文件
    pub hide_reviewed: bool,
    /// 显示整个文件：只在本次运行内有效，免得每打开一个文件都取全文
    #[serde(skip)]
    pub whole: bool,
}

impl Default for DiffPrefs {
    fn default() -> DiffPrefs {
        DiffPrefs { ignore_ws: false, hidden: false, wrap: false, side_by_side: false, context: 3, tree: true, hide_reviewed: false, whole: false }
    }
}

impl Global for DiffPrefs {}

pub fn init(cx: &mut App) {
    // 损坏的本地偏好不应阻止查看改动
    let mut p = store::get::<DiffPrefs>(cx, "diffPrefs").unwrap_or_default();
    if !CONTEXT_STEPS.contains(&p.context) {
        p.context = 3;
    }
    cx.set_global(p);
    let size = store::get::<f32>(cx, "codeSize").filter(|s| s.is_finite()).unwrap_or(12.);
    cx.set_global(CodeSize(size.clamp(10., 24.)));
    cx.on_action(|_: &CodeBigger, cx| zoom(cx, |s| s + 1.));
    cx.on_action(|_: &CodeSmaller, cx| zoom(cx, |s| s - 1.));
    cx.on_action(|_: &CodeReset, cx| zoom(cx, |_| 12.));
}

actions!(pushright, [CodeBigger, CodeSmaller, CodeReset]);

/// 代码字号（diff 和冲突视图里的代码、行号）：Ctrl+= / Ctrl+- 每次 1px，限 10–24px，Ctrl+0 恢复 12px；
/// 存设置的 codeSize，所有页签共用。不放进 DiffPrefs：DiffPrefs 一变就会重新取 diff
struct CodeSize(f32);

impl Global for CodeSize {}

pub fn code_size(cx: &App) -> Pixels {
    px(cx.global::<CodeSize>().0)
}

/// 代码行高：12px 时 20px，随字号等比
pub fn code_line_h(cx: &App) -> Pixels {
    px((cx.global::<CodeSize>().0 * LINE_H / 12.).round())
}

fn zoom(cx: &mut App, to: impl FnOnce(f32) -> f32) {
    let size = to(cx.global::<CodeSize>().0).clamp(10., 24.);
    cx.set_global(CodeSize(size));
    store::set(cx, "codeSize", size);
    cx.refresh_windows();
}

pub fn prefs(cx: &App) -> &DiffPrefs {
    cx.global::<DiffPrefs>()
}

/// 改偏好并保存；会重新取 diff 的视图观察着这个全局值
pub fn set_pref(cx: &mut App, f: impl FnOnce(&mut DiffPrefs)) {
    f(cx.global_mut::<DiffPrefs>());
    let p = prefs(cx).clone();
    store::set(cx, "diffPrefs", p);
    cx.refresh_windows();
}

/// 传给引擎的参数
pub fn options(cx: &App) -> Options {
    let p = prefs(cx);
    Options { context: Some(if p.whole { 1_000_000 } else { p.context }), ignore_ws: p.ignore_ws }
}

/// 过滤过的视图和真实补丁对不上，不能按行 / 按区块暂存或丢弃
pub fn partial_blocked(cx: &App) -> bool {
    let p = prefs(cx);
    p.ignore_ws || (!p.whole && p.context == 0)
}

/// 一行占多少个等宽字符位：制表符按 4、中日韩字符按 2
fn columns(text: &str) -> usize {
    text.chars().map(|c| if c == '\t' { 4 } else if c as u32 >= 0x2e80 { 2 } else { 1 }).sum()
}

/// 显示列换算成原文里的字节位置；落在一个字符中间时取近的那条边
fn byte_at(text: &str, col: usize) -> usize {
    let mut c = 0;
    for (i, ch) in text.char_indices() {
        let w = if ch == '\t' { 4 - c % 4 } else if ch as u32 >= 0x2e80 { 2 } else { 1 };
        if col <= c + w / 2 {
            return i;
        }
        c += w;
    }
    text.len()
}

/// 并排 diff 的一行：连续的删除和紧跟的新增逐行对齐，上下文两边各放一份；数字是行在区块里的下标
pub fn split_rows(lines: &[Line]) -> Vec<(Option<usize>, Option<usize>)> {
    let mut rows = Vec::new();
    let (mut dels, mut adds): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    // 「文件末尾无换行」的标记跟在它前一行所在的那一栏：true 是新增那栏
    let mut last: Option<bool> = None;
    let flush = |rows: &mut Vec<(Option<usize>, Option<usize>)>, dels: &mut Vec<usize>, adds: &mut Vec<usize>| {
        for i in 0..dels.len().max(adds.len()) {
            rows.push((dels.get(i).copied(), adds.get(i).copied()));
        }
        dels.clear();
        adds.clear();
    };
    for (i, line) in lines.iter().enumerate() {
        match line.kind {
            '-' => {
                if !adds.is_empty() {
                    flush(&mut rows, &mut dels, &mut adds);
                }
                dels.push(i);
                last = Some(false);
            }
            '+' => {
                adds.push(i);
                last = Some(true);
            }
            '\\' if last.is_some() => {
                if last == Some(true) { adds.push(i) } else { dels.push(i) }
            }
            _ => {
                flush(&mut rows, &mut dels, &mut adds);
                last = None;
                rows.push((Some(i), Some(i)));
            }
        }
    }
    flush(&mut rows, &mut dels, &mut adds);
    rows
}

/// 两行间按词求最长公共子序列的规模上限（两边中间段的词数相乘），超过了只去掉相同的头尾
const WORD_CELLS: usize = 4096;

/// 行内改动的词：删除行和新增行按并排 diff 的方式逐行配对，返回每行改动处在原文里的字节范围（下标同 `lines`）。
/// 没配上对的行、改动超过六成的行（同 delta 的默认门槛）不标
pub fn word_changes(lines: &[Line]) -> Vec<Vec<std::ops::Range<usize>>> {
    let mut out = vec![Vec::new(); lines.len()];
    for (l, r) in split_rows(lines) {
        let (Some(l), Some(r)) = (l, r) else { continue };
        if lines[l].kind != '-' || lines[r].kind != '+' {
            continue;
        }
        if let Some((old, new)) = pair_changes(&lines[l].text, &lines[r].text) {
            out[l] = old;
            out[r] = new;
        }
    }
    out
}

/// 按词切开：一串字母数字和下划线、一串空白，其余每个符号单独一段
fn words(text: &str) -> Vec<std::ops::Range<usize>> {
    let class = |c: char| if c.is_alphanumeric() || c == '_' { 1 } else if c.is_whitespace() { 2 } else { 0 };
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    let mut last = None;
    for (i, c) in text.char_indices() {
        let k = class(c);
        match out.last_mut() {
            Some(r) if k != 0 && last == Some(k) => r.end = i + c.len_utf8(),
            _ => out.push(i..i + c.len_utf8()),
        }
        last = Some(k);
    }
    out
}

/// 一对删除行和新增行各自改动的词：去掉相同的头尾词，中间按词求最长公共子序列，不在其中的相邻词并成一段
fn pair_changes(old: &str, new: &str) -> Option<(Vec<std::ops::Range<usize>>, Vec<std::ops::Range<usize>>)> {
    let (a, b) = (words(old), words(new));
    let same = |i: usize, j: usize| old[a[i].clone()] == new[b[j].clone()];
    let mut head = 0;
    while head < a.len().min(b.len()) && same(head, head) {
        head += 1;
    }
    let mut tail = 0;
    while tail < (a.len() - head).min(b.len() - head) && same(a.len() - 1 - tail, b.len() - 1 - tail) {
        tail += 1;
    }
    let (n, m) = (a.len() - head - tail, b.len() - head - tail);
    let (mut keep_a, mut keep_b) = (vec![false; n], vec![false; m]);
    if n * m <= WORD_CELLS {
        // lcs[i][j]：旧行从中间段第 i 个词、新行从第 j 个词往后的最长公共子序列长度
        let at = |i: usize, j: usize| i * (m + 1) + j;
        let mut lcs = vec![0u16; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[at(i, j)] = if same(head + i, head + j) { lcs[at(i + 1, j + 1)] + 1 } else { lcs[at(i + 1, j)].max(lcs[at(i, j + 1)]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if same(head + i, head + j) {
                keep_a[i] = true;
                keep_b[j] = true;
                i += 1;
                j += 1;
            } else if lcs[at(i + 1, j)] >= lcs[at(i, j + 1)] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let changed = |ranges: &[std::ops::Range<usize>], keep: &[bool]| {
        let mut out: Vec<std::ops::Range<usize>> = Vec::new();
        for (r, _) in ranges[head..head + keep.len()].iter().zip(keep).filter(|(_, k)| !**k) {
            match out.last_mut() {
                Some(last) if last.end == r.start => last.end = r.end,
                _ => out.push(r.clone()),
            }
        }
        out
    };
    let (old_changed, new_changed) = (changed(&a, &keep_a), changed(&b, &keep_b));
    // 空白不算：缩进相同的两行不该因此算作相似
    let solid = |s: &str| s.chars().filter(|c| !c.is_whitespace()).map(char::len_utf8).sum::<usize>();
    let solid_in = |text: &str, ranges: &[std::ops::Range<usize>]| ranges.iter().map(|r| solid(&text[r.clone()])).sum::<usize>();
    let total = solid(old) + solid(new);
    let kept = total - solid_in(old, &old_changed) - solid_in(new, &new_changed);
    (kept * 5 >= total * 2).then_some((old_changed, new_changed))
}

/// 显示用的文本：制表符展开成空格（按 4 对齐）；开了「隐藏字符」时空格画成点、制表符画成箭头。
/// 着色范围和 `words`（行内改动的词和垫在底下的颜色）跟着换算到新文本上
fn display(text: &str, spans: Option<&Spans>, words: Option<(&[std::ops::Range<usize>], Hsla)>, hidden: bool, p: &Palette) -> (String, Vec<(std::ops::Range<usize>, HighlightStyle)>) {
    let mut out = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() + 1);
    let mut marks = Vec::new();
    let mut column = 0;
    for (i, ch) in text.char_indices() {
        for _ in 0..ch.len_utf8() {
            map.push(out.len());
        }
        let _ = i;
        match ch {
            '\t' => {
                let width = 4 - column % 4;
                let start = out.len();
                if hidden {
                    out.push('→');
                    out.push_str(&" ".repeat(width - 1));
                    marks.push(start..start + '→'.len_utf8());
                } else {
                    out.push_str(&" ".repeat(width));
                }
                column += width;
            }
            ' ' if hidden => {
                let start = out.len();
                out.push('·');
                marks.push(start..out.len());
                column += 1;
            }
            _ => {
                out.push(ch);
                column += if ch as u32 >= 0x2e80 { 2 } else { 1 };
            }
        }
    }
    map.push(out.len());
    let mut styles = Vec::new();
    if let Some(spans) = spans {
        for (r, token) in spans {
            let color = match token {
                Token::Keyword => p.syn_keyword,
                Token::String => p.syn_string,
                Token::Comment => p.syn_comment,
                Token::Number => p.syn_number,
                Token::Function => p.syn_function,
                Token::Type => p.syn_type,
                Token::Variable => p.syn_variable,
                Token::Meta => p.syn_meta,
            };
            let range = map[r.start.min(text.len())]..map[r.end.min(text.len())];
            let style = HighlightStyle { color: Some(color), font_style: (*token == Token::Comment).then_some(FontStyle::Italic), ..Default::default() };
            if !range.is_empty() {
                styles.push((range, style));
            }
        }
    }
    // 隐藏字符的标记压在语法色之上
    let mark = HighlightStyle { color: Some(alpha(p.muted, 0.8)), ..Default::default() };
    let mut merged: Vec<_> = styles.into_iter().filter(|(r, _)| !marks.iter().any(|m| m.start < r.end && r.start < m.end)).collect();
    merged.extend(marks.into_iter().map(|m| (m, mark)));
    merged.sort_by_key(|(r, _)| r.start);
    let Some((words, bg)) = words else { return (out, merged) };
    let word = HighlightStyle { background_color: Some(bg), ..Default::default() };
    let changed = words.iter().map(|r| (map[r.start.min(text.len())]..map[r.end.min(text.len())], word));
    (out, gpui::combine_highlights(merged, changed).collect())
}

/// 禅模式：铺满窗口的视图（文件列表 + diff），其余界面都不画；Esc 退出
pub struct Zen(pub Option<AnyView>);

impl Global for Zen {}

pub fn zen(cx: &App) -> Option<AnyView> {
    cx.try_global::<Zen>().and_then(|z| z.0.clone())
}

/// 进入（给出视图）或退出禅模式
pub fn set_zen(view: Option<AnyView>, window: &mut Window, cx: &mut App) {
    cx.set_global(Zen(view));
    window.refresh();
}

/// 鼠标选中的文字：起点和终点都是（行在 items 里的下标，显示列）；并排时只在一栏里选，`side` 同 `code_line` 的 `half`
#[derive(Clone, Copy, PartialEq)]
struct TextSel {
    side: Option<bool>,
    anchor: (usize, usize),
    head: (usize, usize),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Readonly,
    Unstaged,
    Staged,
}

#[derive(Clone)]
enum Item {
    /// 区块标题和按钮
    Hunk(usize),
    Line(usize, usize),
    /// 并排的一行：左右各是区块里的行下标
    Split(usize, Option<usize>, Option<usize>),
    /// 挂在上一行下面的评论：notes 里的下标
    Note(usize),
}

/// 分页预览：给出从第几行开始取的后台任务
pub type Pager = Rc<dyn Fn(usize) -> Box<dyn FnOnce() -> engine::Result<Diff> + Send>>;
/// 按区块 / 按行暂存或丢弃：区块下标、区块标题、选中的行下标
pub type Apply = Rc<dyn Fn(usize, String, Vec<usize>, &mut Window, &mut App)>;
/// 对选中的行发评论：起止两行
pub type Comment = Rc<dyn Fn(Spot, Spot, &mut Window, &mut App)>;

/// AI 审查里点中的一块：在 diff 上框出它的起止行，右上角标块号，框里可以再点亮几行
#[derive(Clone, Default)]
pub struct Frame {
    /// 块在旧文件、新文件里的行号范围（`Block::span`）
    pub old: Option<LineRange>,
    pub new: Option<LineRange>,
    pub label: String,
    /// 逐点拆解里点中的细项指向的行号范围：按新文件行号找，框里一行都对不上时按旧文件行号找删除行
    pub focus: Vec<LineRange>,
}

fn in_range(r: Option<LineRange>, n: Option<u32>) -> bool {
    matches!((r, n), (Some((lo, hi)), Some(n)) if lo <= n && n <= hi)
}

/// 一个显示项里的代码行（区块，行）：单栏一行，并排左右各一行（上下文行两边是同一行）
fn item_lines(item: &Item) -> Vec<(usize, usize)> {
    match *item {
        Item::Line(h, i) => vec![(h, i)],
        Item::Split(h, l, r) => [l, r.filter(|&r| Some(r) != l)].into_iter().flatten().map(|i| (h, i)).collect(),
        Item::Hunk(_) | Item::Note(_) => Vec::new(),
    }
}

/// 框住的显示项起止下标，和框里点亮的行（区块，行）
type Placed = (Option<(usize, usize)>, HashSet<(usize, usize)>);

/// 按行号找出框住的显示项（中间夹着的区块标题、评论一起框住）和框里点亮的行
fn place_frame(items: &[Item], d: Option<&Diff>, frame: Option<&Frame>) -> Placed {
    let (Some(f), Some(d)) = (frame, d) else { return (None, HashSet::new()) };
    let line = |&(h, i): &(usize, usize)| &d.hunks[h].lines[i];
    let inside = |l: &Line| match l.kind {
        '+' => in_range(f.new, l.new_no),
        '-' => in_range(f.old, l.old_no),
        _ => in_range(f.old, l.old_no) || in_range(f.new, l.new_no),
    };
    let hits: Vec<usize> = (0..items.len()).filter(|&ix| item_lines(&items[ix]).iter().any(|l| inside(line(l)))).collect();
    let (Some(&first), Some(&last)) = (hits.first(), hits.last()) else { return (None, HashSet::new()) };
    let focused = |n: Option<u32>| f.focus.iter().any(|&r| in_range(Some(r), n));
    let framed: Vec<(usize, usize)> = items[first..=last].iter().flat_map(item_lines).collect();
    let mut lit: HashSet<(usize, usize)> = framed.iter().copied().filter(|l| line(l).kind != '-' && focused(line(l).new_no)).collect();
    if lit.is_empty() {
        lit = framed.iter().copied().filter(|l| line(l).kind == '-' && focused(line(l).old_no)).collect();
    }
    (Some((first, last)), lit)
}

pub struct DiffView {
    source: Option<Arc<Diff>>,
    page: Option<Arc<Diff>>,
    offset: usize,
    loading: bool,
    error: String,
    request: usize,
    path: String,
    mode: Mode,
    /// 选中的行：（区块，行）
    selected: HashSet<(usize, usize)>,
    /// 每个区块各行的着色和行内改动的词，后台算好再填
    colors: Rc<Vec<Option<Vec<Spans>>>>,
    words: Rc<Vec<Vec<Vec<std::ops::Range<usize>>>>>,
    color_gen: usize,
    /// 整个文件增删的行数，顶栏路径后面显示；分页预览、二进制、过大或截断的 diff 没有
    counts: Option<(u32, u32)>,
    /// 文件的状态字母（M / A / D / R …），顶栏路径前面显示，在 `set` 之前给
    pub status: Option<char>,
    items: Rc<Vec<Item>>,
    list: ListState,
    /// 不换行时的横向偏移；并排时两栏一起动
    scroll_x: f32,
    widest: usize,
    pager: Option<Pager>,
    on_apply: Option<Apply>,
    on_discard: Option<Apply>,
    /// 这个文件的行评论，在 `set` 之前给
    pub notes: Vec<Note>,
    /// 给了就能在行号上拖选几行发评论（PR 改动的文件），在 `set` 之前给
    pub on_comment: Option<Comment>,
    /// 在行号上按住拖选要评论的行：（区块，起点行）
    picking: Option<(usize, usize)>,
    /// 给了就在工具栏放禅模式按钮，铺满窗口的是这个视图
    pub zen: Option<Rc<AnyWeakView>>,
    /// 审阅后又改过的文件：工具栏左边切换「审阅后的改动 / 全部改动」。值是现在是否只看审阅后的改动和切换回调，在 `set` 之前给
    pub since: Option<(bool, Rc<dyn Fn(bool, &mut App)>)>,
    /// AI 审查框出的块，换文件时清掉
    frame: Option<Frame>,
    /// 框住的显示项起止下标，和框里点亮的行（区块，行）；内容、显示方式或框一变就按行号重算
    framed: Option<(usize, usize)>,
    lit: HashSet<(usize, usize)>,
    _colors: Option<Task<()>>,
    /// 上一次布局时的宽度，算并排分隔条的位置
    width: Rc<std::cell::Cell<f32>>,
    text_sel: Option<TextSel>,
    dragging: bool,
    /// 正文左边缘在窗口里的横坐标：单栏或并排左栏、并排右栏。按鼠标位置算列要用
    code_left: Rc<std::cell::Cell<[f32; 2]>>,
    /// 等宽字体一个字符的宽度
    char_w: f32,
    /// 上次画的代码字号，变了要重新量每行的高度
    size: Pixels,
    focus: FocusHandle,
}

impl DiffView {
    pub fn new(cx: &mut Context<Self>) -> DiffView {
        DiffView {
            source: None,
            page: None,
            offset: 0,
            loading: false,
            error: String::new(),
            request: 0,
            path: String::new(),
            mode: Mode::Readonly,
            selected: HashSet::new(),
            colors: Rc::new(Vec::new()),
            words: Rc::new(Vec::new()),
            color_gen: 0,
            counts: None,
            status: None,
            items: Rc::new(Vec::new()),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            scroll_x: 0.,
            widest: 0,
            pager: None,
            on_apply: None,
            on_discard: None,
            notes: Vec::new(),
            on_comment: None,
            picking: None,
            zen: None,
            since: None,
            frame: None,
            framed: None,
            lit: HashSet::new(),
            _colors: None,
            width: Rc::new(std::cell::Cell::new(800.)),
            text_sel: None,
            dragging: false,
            code_left: Rc::new(std::cell::Cell::new([0.; 2])),
            char_w: 7.2,
            size: FS_SM,
            focus: cx.focus_handle(),
        }
    }

    /// 换内容。`keep` 为 true 时（只换了显示参数）不重置滚动位置
    pub fn set(&mut self, diff: Option<Diff>, path: &str, mode: Mode, pager: Option<Pager>, on_apply: Option<Apply>, on_discard: Option<Apply>, cx: &mut Context<Self>) {
        let same_file = self.path == path;
        if !same_file {
            self.frame = None;
        }
        self.source = diff.map(Arc::new);
        self.path = path.to_owned();
        self.mode = mode;
        self.pager = pager;
        self.on_apply = on_apply;
        self.on_discard = on_discard;
        self.page = None;
        self.offset = 0;
        self.error.clear();
        self.loading = false;
        self.request += 1;
        self.rebuild(!same_file, cx);
        self.recolor(cx);
    }

    /// 只换评论：停在原处，不重新着色
    pub fn set_notes(&mut self, notes: Vec<Note>, cx: &mut Context<Self>) {
        self.notes = notes;
        self.rebuild(false, cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.since = None;
        self.status = None;
        self.set(None, "", Mode::Readonly, None, None, None, cx);
    }

    fn diff(&self) -> Option<&Arc<Diff>> {
        self.page.as_ref().or(self.source.as_ref())
    }

    /// 内容、评论或显示方式变了：重排行、清掉选择；内容变了的由调用方再重新着色
    fn rebuild(&mut self, reset_scroll: bool, cx: &mut Context<Self>) {
        self.selected.clear();
        self.picking = None;
        self.text_sel = None;
        self.scroll_x = 0.;
        let side = prefs(cx).side_by_side;
        let mut items = Vec::new();
        let mut budget = MAX_LINES;
        let mut widest = 0;
        // 评论挂在它那一侧行号相同的行下面
        let notes_at = |items: &mut Vec<Item>, line: &Line| items.extend(self.notes.iter().enumerate().filter(|(_, n)| (if n.old { line.old_no } else { line.new_no }) == Some(n.line)).map(|(k, _)| Item::Note(k)));
        if let Some(d) = self.diff().filter(|d| !d.binary && !d.too_large) {
            for (h, hunk) in d.hunks.iter().enumerate() {
                items.push(Item::Hunk(h));
                let n = hunk.lines.len().min(budget);
                budget -= n;
                if side {
                    for (l, r) in split_rows(&hunk.lines[..n]) {
                        items.push(Item::Split(h, l, r));
                        // 上下文行两栏是同一行，只挂一次
                        for i in [l, r.filter(|&r| Some(r) != l)].into_iter().flatten() {
                            notes_at(&mut items, &hunk.lines[i]);
                        }
                    }
                } else {
                    for i in 0..n {
                        items.push(Item::Line(h, i));
                        notes_at(&mut items, &hunk.lines[i]);
                    }
                }
                widest = hunk.lines[..n].iter().map(|l| columns(&l.text)).fold(widest, usize::max);
            }
        }
        self.widest = widest;
        // 分页显示的大 diff 只拿到一页，数不全
        self.counts = self.diff().filter(|_| self.page.is_none()).and_then(|d| d.counts());
        self.items = Rc::new(items);
        (self.framed, self.lit) = place_frame(&self.items, self.diff().map(|d| &**d), self.frame.as_ref());
        // 没画过的行按一行高估算，滚动条从一开始就按整份 diff 的长度算
        let top = self.list.logical_scroll_top();
        self.list.reset_with_uniform_height(self.items.len(), code_line_h(cx));
        if !reset_scroll {
            self.list.scroll_to(top);
        }
        cx.notify();
    }

    /// 后台重算语法着色和行内改动的词
    fn recolor(&mut self, cx: &mut Context<Self>) {
        self.colors = Rc::new(Vec::new());
        self.words = Rc::new(Vec::new());
        self.color_gen += 1;
        let gen = self.color_gen;
        let Some(d) = self.diff().cloned() else { return };
        let path = self.path.clone();
        self._colors = Some(cx.spawn(async move |this, cx| {
            let (colors, words): (Vec<_>, Vec<_>) = cx
                .background_spawn(async move {
                    let mut budget = MAX_LINES;
                    d.hunks
                        .iter()
                        .map(|h| {
                            let n = h.lines.len().min(budget);
                            budget -= n;
                            (highlight_hunk(&h.lines[..n], &path), word_changes(&h.lines[..n]))
                        })
                        .unzip()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.color_gen == gen {
                    this.colors = Rc::new(colors);
                    this.words = Rc::new(words);
                    cx.notify();
                }
            });
        }));
    }

    /// 并排、换行之类只换显示方式的开关
    pub fn prefs_changed(&mut self, cx: &mut Context<Self>) {
        self.rebuild(false, cx);
    }

    fn load_page(&mut self, skip: usize, cx: &mut Context<Self>) {
        let Some(pager) = self.pager.clone() else { return };
        self.request += 1;
        let id = self.request;
        self.loading = true;
        self.error.clear();
        cx.notify();
        let job = pager(skip);
        crate::git::bg(cx, job, move |this, r, cx| {
            if id != this.request {
                return;
            }
            this.loading = false;
            match r {
                Ok(d) => {
                    this.page = Some(Arc::new(d));
                    this.offset = skip;
                    this.rebuild(true, cx);
                    this.recolor(cx);
                }
                Err(e) => {
                    this.error = error_text(cx, &e);
                    cx.notify();
                }
            }
        })
        .detach();
    }

    fn editable(&self, cx: &App) -> bool {
        self.mode != Mode::Readonly && self.page.is_none() && !partial_blocked(cx)
    }

    fn picked(&self, h: usize) -> Vec<usize> {
        let mut v: Vec<usize> = self.selected.iter().filter(|(hh, _)| *hh == h).map(|(_, i)| *i).collect();
        v.sort();
        v
    }

    fn toggle(&mut self, h: usize, i: usize, cx: &mut Context<Self>) {
        let Some(d) = self.diff() else { return };
        if !self.editable(cx) || !matches!(d.hunks[h].lines[i].kind, '+' | '-') {
            return;
        }
        if !self.selected.remove(&(h, i)) {
            self.selected.insert((h, i));
        }
        cx.notify();
    }

    /// 在行号上按下：从这一行开始选要评论的行
    fn pick_start(&mut self, h: usize, i: usize, cx: &mut Context<Self>) {
        self.picking = Some((h, i));
        self.selected = HashSet::from([(h, i)]);
        self.text_sel = None;
        cx.notify();
    }

    /// 拖到区块里第 i 行：选中起点到这里的整段，不跨出起点所在的区块；按键已经松开（松在了 diff 外面）就作废
    fn pick_to(&mut self, h: usize, i: usize, pressed: bool, cx: &mut Context<Self>) {
        let Some((ph, from)) = self.picking else { return };
        if !pressed {
            self.picking = None;
            self.selected.clear();
            return cx.notify();
        }
        let Some(lines) = self.diff().filter(|_| h == ph).map(|d| &d.hunks[h].lines) else { return };
        let picked: HashSet<_> = (from.min(i)..=from.max(i)).filter(|&k| lines[k].kind != '\\').map(|k| (h, k)).collect();
        if picked != self.selected {
            self.selected = picked;
            cx.notify();
        }
    }

    /// 松开：对选中的整段发评论
    fn pick_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((h, _)) = self.picking.take() else { return };
        let lines = self.picked(h);
        self.selected.clear();
        cx.notify();
        let (Some(d), Some(on_comment), Some(&a), Some(&b)) = (self.diff(), self.on_comment.clone(), lines.first(), lines.last()) else { return };
        let (from, to) = (spot(&d.hunks[h].lines, a), spot(&d.hunks[h].lines, b));
        on_comment(from, to, window, cx);
    }

    /// 没选行就是整个区块
    fn apply(&mut self, h: usize, discard: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.diff() else { return };
        let hunk = &d.hunks[h];
        let mut lines = self.picked(h);
        if lines.is_empty() {
            lines = hunk.lines.iter().enumerate().filter(|(_, l)| matches!(l.kind, '+' | '-')).map(|(i, _)| i).collect();
        }
        let action = if discard { self.on_discard.clone() } else { self.on_apply.clone() };
        if let Some(action) = action {
            action(h, hunk.header.clone(), lines, window, cx);
        }
    }

    /// 跳到上一处 / 下一处改动：一段连续的增删行算一处，以它的第一行为准
    fn jump(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(d) = self.diff().cloned() else { return };
        let changed = |item: &Item| match item {
            Item::Line(h, i) => matches!(d.hunks[*h].lines[*i].kind, '+' | '-'),
            Item::Split(h, l, r) => [l, r].iter().any(|x| x.is_some_and(|i| matches!(d.hunks[*h].lines[i].kind, '+' | '-'))),
            Item::Hunk(_) | Item::Note(_) => false,
        };
        let starts: Vec<usize> = (0..self.items.len()).filter(|&i| changed(&self.items[i]) && (i == 0 || !changed(&self.items[i - 1]))).collect();
        let top = self.list.logical_scroll_top().item_ix;
        let target = if forward { starts.iter().find(|&&s| s > top + 1) } else { starts.iter().rev().find(|&&s| s + 1 < top) };
        if let Some(&ix) = target {
            // 留出一行，看得到改动前的上下文
            self.list.scroll_to(ListOffset { item_ix: ix.saturating_sub(1), offset_in_item: px(0.) });
            cx.notify();
        }
    }

    /// 框在显示的 diff 里找到了位置、真的画出来了
    pub fn has_frame(&self) -> bool {
        self.framed.is_some()
    }

    /// 换 AI 审查框出的块。`reveal`：框里有点亮的行时把第一行滚进视野，否则把框的第一行滚到顶上、上面留一行上下文
    pub fn set_frame(&mut self, frame: Option<Frame>, reveal: bool, cx: &mut Context<Self>) {
        self.frame = frame;
        (self.framed, self.lit) = place_frame(&self.items, self.diff().map(|d| &**d), self.frame.as_ref());
        if reveal {
            let lit = self.items.iter().position(|item| item_lines(item).iter().any(|l| self.lit.contains(l)));
            match (lit, self.framed) {
                (Some(ix), _) => self.list.scroll_to_reveal_item(ix),
                (None, Some((first, _))) => self.list.scroll_to(ListOffset { item_ix: first.saturating_sub(1), offset_in_item: px(0.) }),
                (None, None) => {}
            }
        }
        cx.notify();
    }

    /// 不换行时最多能往右滚多少
    fn max_scroll(&self, cx: &App) -> f32 {
        let split = layout::layout(cx).split;
        let view = self.width.get() * if prefs(cx).side_by_side { split.min(1. - split) } else { 1. };
        (self.widest as f32 * self.char_w + 80. * (self.size / FS_SM) - view).max(0.)
    }

    fn line_at(&self, ix: usize, side: Option<bool>) -> Option<&Line> {
        let d = self.diff()?;
        let line = match (self.items.get(ix)?, side) {
            (Item::Line(h, i), None) => &d.hunks[*h].lines[*i],
            (Item::Split(h, l, r), Some(old)) => &d.hunks[*h].lines[(if old { *l } else { *r })?],
            _ => return None,
        };
        (line.kind != '\\').then_some(line)
    }

    /// 这一行被选中的显示列范围，选到行尾是 usize::MAX；换行显示时按整行选
    fn sel_cols(&self, ix: usize, side: Option<bool>, cx: &App) -> Option<(usize, usize)> {
        let s = self.text_sel.filter(|s| s.side == side && s.anchor != s.head)?;
        let (a, b) = if s.anchor <= s.head { (s.anchor, s.head) } else { (s.head, s.anchor) };
        if ix < a.0 || ix > b.0 {
            return None;
        }
        if prefs(cx).wrap {
            return Some((0, usize::MAX));
        }
        Some((if ix == a.0 { a.1 } else { 0 }, if ix == b.0 { b.1 } else { usize::MAX }))
    }

    /// 鼠标横坐标对应的显示列；换行显示时没法按横坐标算，起点取行首、终点取行尾
    fn col_at(&self, side: Option<bool>, x: Pixels, end: bool, cx: &App) -> usize {
        if prefs(cx).wrap {
            return if end { usize::MAX } else { 0 };
        }
        let left = self.code_left.get()[(side == Some(false)) as usize];
        ((f32::from(x) - left + self.scroll_x) / self.char_w).round().max(0.) as usize
    }

    fn press(&mut self, ix: usize, side: Option<bool>, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let col = self.col_at(side, x, false, cx);
        self.text_sel = Some(TextSel { side, anchor: (ix, col), head: (ix, col) });
        self.dragging = true;
        cx.notify();
    }

    fn drag(&mut self, ix: usize, side: Option<bool>, x: Pixels, cx: &mut Context<Self>) {
        let col = self.col_at(side, x, true, cx);
        if let Some(s) = self.text_sel.as_mut().filter(|s| s.side == side) {
            if s.head != (ix, col) {
                s.head = (ix, col);
                cx.notify();
            }
        }
    }

    /// 复制选中的原文：制表符和空格是真实字符，不是显示用的箭头和点
    fn copy(&self, cx: &mut App) {
        let Some(s) = self.text_sel else { return };
        let (a, b) = (s.anchor.0.min(s.head.0), s.anchor.0.max(s.head.0));
        let lines: Vec<&str> = (a..=b)
            .filter_map(|ix| {
                let (c0, c1) = self.sel_cols(ix, s.side, cx)?;
                let text = self.line_at(ix, s.side)?.text.as_str();
                let start = byte_at(text, c0);
                Some(&text[start..byte_at(text, c1).max(start)])
            })
            .collect();
        if !lines.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
        }
    }

    fn label(&self, h: usize, cx: &App) -> String {
        let t = t(cx);
        let n = self.picked(h).len();
        match (self.mode, n) {
            (Mode::Unstaged, 0) => t.stage_hunk.into(),
            (Mode::Unstaged, n) => (t.stage_lines)(n),
            (_, 0) => t.unstage_hunk.into(),
            (_, n) => (t.unstage_lines)(n),
        }
    }
}

/// 一行代码：行号、增删记号、正文。`old`：并排时左栏只显示旧行号
fn code_line(this: &Entity<DiffView>, v: &DiffView, ix: usize, h: usize, i: usize, half: Option<bool>, p: &Palette, cx: &App) -> AnyElement {
    let d = v.diff().unwrap();
    let line = &d.hunks[h].lines[i];
    let prefs = prefs(cx);
    let editable = v.editable(cx) && matches!(line.kind, '+' | '-');
    let selected = v.selected.contains(&(h, i));
    // AI 审查框里点亮的行：行号加粗、增删记号换成强调色的 ▸，垫一层选中色并描一圈强调色细边
    let lit = v.lit.contains(&(h, i));
    let (bar, bg) = match line.kind {
        '+' => (p.diff_added, alpha(p.diff_added, p.tint)),
        '-' => (p.diff_deleted, alpha(p.diff_deleted, p.tint)),
        _ => (alpha(p.bg, 0.), alpha(p.bg, 0.)),
    };
    let spans = v.colors.get(h).and_then(|c| c.as_ref()).and_then(|c| c.get(i));
    let words = v.words.get(h).and_then(|w| w.get(i)).filter(|w| !w.is_empty()).map(|w| (w.as_slice(), alpha(bar, p.word_tint)));
    let (text, styles) = display(&line.text, spans, words, prefs.hidden, p);
    // 行号栏和增删记号栏随代码字号等比放宽
    let k = v.size / FS_SM;
    let no = |n: Option<u32>| {
        let cell = div().flex_none().w(px(48. * k)).pr(px(8.)).flex().justify_end().child(n.map(|n| n.to_string()).unwrap_or_default());
        if lit { cell.text_color(p.text).font_weight(gpui::FontWeight::BOLD) } else { cell.text_color(p.muted) }
    };
    let (sign, sign_color) = match line.kind {
        _ if lit => ("▸".to_owned(), p.accent),
        '+' => ("+".to_owned(), p.green_text),
        '-' => ("-".to_owned(), p.red_text),
        kind => (kind.to_string(), p.muted),
    };
    let wrap = prefs.wrap;
    let shift = if wrap { 0. } else { v.scroll_x };
    let group: gpui::SharedString = format!("line-{h}-{i}-{}", half.map_or(2, |b| b as u8)).into();
    // 选中的文字底下垫一块和输入框选区一样的颜色；等宽字体按列算位置
    let highlight = v.sel_cols(ix, half, cx).map(|(c0, c1)| {
        let cols = columns(&line.text);
        let (a, b) = (c0.min(cols), c1.min(cols));
        let w = (b.saturating_sub(a) as f32 + if c1 > cols { 0.5 } else { 0. }) * v.char_w;
        div().absolute().top_0().bottom_0().bg(cx.theme().selection).when(wrap, |s| s.left_0().right_0()).when(!wrap, |s| s.left(px(a as f32 * v.char_w - shift)).w(px(w)))
    });
    let left = v.code_left.clone();
    let side = (half == Some(false)) as usize;
    let code = div()
        .relative()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .cursor_text()
        .when(line.kind == '\\', |s| s.text_color(p.muted))
        .child(
            gpui::canvas(
                move |b, _, _| {
                    let mut l = left.get();
                    l[side] = f32::from(b.origin.x);
                    left.set(l);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .children(highlight)
        .child(div().ml(px(-shift)).when(!wrap, |s| s.whitespace_nowrap()).child(StyledText::new(text).with_highlights(styles)));
    let mut row = div()
        .id(gpui::ElementId::Name(group.clone()))
        .group(group.clone())
        .relative()
        .flex()
        .w_full()
        .min_h(code_line_h(cx))
        .text_size(v.size)
        .line_height(code_line_h(cx))
        .pl(px(3.))
        .bg(if selected { p.selection } else { bg });
    if lit {
        row = row.child(div().absolute().inset_0().bg(p.selection).border_1().border_color(p.accent_border));
    }
    let numbers = match half {
        None => vec![no(line.old_no), no(line.new_no)],
        Some(old) => vec![no(if old { line.old_no } else { line.new_no })],
    };
    // 能评论的行：悬停时行号上出现「+」，在行号上按住拖选几行，松开就评论；在正文上拖仍是选字
    let mut gutter = div().relative().flex().flex_none().border_r_1().border_color(p.border).children(numbers);
    if v.on_comment.is_some() && line.kind != '\\' {
        let t3 = this.clone();
        gutter = gutter
            .cursor_pointer()
            .child(div().absolute().left(px(4.)).top(px(2.)).size(px(16.)).rounded(R_SM).flex().items_center().justify_center().bg(p.accent).opacity(0.).group_hover(group.clone(), |s| s.opacity(1.)).child(icon(Icon::Plus, px(12.), p.on_accent)))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                t3.update(cx, |v, cx| v.pick_start(h, i, cx));
            });
    }
    row = row
        .child(gutter)
        .child(div().flex_none().w(px(24. * k)).flex().justify_center().text_color(sign_color).font_weight(gpui::FontWeight::BOLD).child(sign))
        .child(code)
        // 左边 3px 的竖条：增删色；可选的行悬停时加深，选中时是强调色
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(3.))
                .bg(if selected { p.accent } else { bar })
                .when(editable && !selected, |s| s.group_hover(group, |s| s.bg(p.border))),
        );
    let (t1, t2) = (this.clone(), this.clone());
    row = row
        .on_mouse_down(MouseButton::Left, move |e, window, cx| t1.update(cx, |v, cx| v.press(ix, half, e.position.x, window, cx)))
        .on_mouse_move(move |e, _, cx| {
            t2.update(cx, |v, cx| {
                let pressed = e.pressed_button == Some(MouseButton::Left);
                if v.dragging && pressed {
                    v.drag(ix, half, e.position.x, cx);
                }
                v.pick_to(h, i, pressed, cx);
            })
        });
    if editable {
        let this = this.clone();
        // 拖出了一段文字是在选字，不切换这一行的暂存选择
        row = row.cursor_pointer().on_click(move |_, _, cx| {
            this.update(cx, |v, cx| {
                if v.text_sel.is_none_or(|s| s.anchor == s.head) {
                    v.toggle(h, i, cx)
                }
            })
        });
    }
    row.into_any_element()
}

fn render_item(this: &Entity<DiffView>, ix: usize, cx: &App) -> AnyElement {
    let v = this.read(cx);
    let p = palette(cx).clone();
    let Some(item) = v.items.get(ix).cloned() else { return div().into_any_element() };
    let row = match item {
        Item::Hunk(h) => {
            let d = v.diff().unwrap();
            let editable = v.editable(cx);
            let t = t(cx);
            let picked = v.picked(h).len();
            // 栏窄时按钮只留名字，命令在悬停提示里
            let wide = v.width.get() > 640.;
            let named = |b: Btn| if wide { b } else { b.no_cmd() };
            let mut bar = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .w_full()
                .h(px(30.))
                .pl(px(12.))
                .pr(px(16.))
                .text_color(p.muted)
                .bg(p.surface)
                .border_t_1()
                .border_b_1()
                .border_color(p.border)
                .child(div().flex_1().min_w_0().truncate().child(d.hunks[h].header.clone()));
            if editable && v.mode == Mode::Unstaged && v.on_discard.is_some() {
                let text = if picked > 0 { (t.discard_lines)(picked) } else { t.discard_hunk.to_owned() };
                let this = this.clone();
                bar = bar.child(named(btn(("discard-hunk", h)).small().danger()).text(text.clone()).tip(text).on_click(move |_, window, cx| this.update(cx, |v, cx| v.apply(h, true, window, cx))));
            }
            if editable && v.on_apply.is_some() {
                let text = v.label(h, cx);
                let this = this.clone();
                bar = bar.child(named(btn(("apply-hunk", h)).small()).text(text.clone()).tip(text).on_click(move |_, window, cx| this.update(cx, |v, cx| v.apply(h, false, window, cx))));
            }
            bar.into_any_element()
        }
        Item::Note(k) => {
            let n = &v.notes[k];
            let time = n.created.parse::<jiff::Timestamp>().map(|t| fmt_time(cx, t.as_second())).unwrap_or_default();
            // 右边多留出常驻滚动条的宽度，评论框的边不被它盖住
            div()
                .py(px(4.))
                .pl(px(12.))
                .pr(px(18.))
                .child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(R_MD)
                        .border_1()
                        .border_color(p.border)
                        .bg(p.surface)
                        .child(div().text_color(p.muted).child(format!("{} · {time}", n.author)))
                        .child(div().text_size(FS_MD).line_height(gpui::relative(LH_BODY)).child(n.body.clone())),
                )
                .into_any_element()
        }
        Item::Line(h, i) => code_line(this, v, ix, h, i, None, &p, cx),
        Item::Split(h, l, r) => {
            let ratio = layout::layout(cx).split;
            let half = |side: Option<usize>, old: bool| match side {
                Some(i) => code_line(this, v, ix, h, i, Some(old), &p, cx),
                None => div().size_full().min_h(code_line_h(cx)).bg(p.hover).into_any_element(),
            };
            // 两栏按比例占满视窗，不随内容变宽；右栏左边一条分隔线
            div()
                .flex()
                .w_full()
                .child(div().flex_none().w(gpui::relative(ratio)).overflow_hidden().child(half(l, true)))
                .child(div().flex_1().min_w_0().overflow_hidden().border_l_1().border_color(p.border).child(half(r, false)))
                .into_any_element()
        }
    };
    match (v.framed, &v.frame) {
        (Some((first, last)), Some(f)) if (first..=last).contains(&ix) => frame_row(row, ix == first, &f.label, &p),
        _ => row,
    }
}

/// AI 审查框出的块里的一行：垫一层淡强调色，左边一条 3px 强调色竖条；首行上面加一条细标题条写块号、行范围和风险。
/// 标题条占自己的高度，不盖住代码和右边的滚动条；竖条画在行的上面，增删行左边的色条盖不住它
fn frame_row(row: AnyElement, first: bool, label: &str, p: &Palette) -> AnyElement {
    let banner = first.then(|| {
        div()
            .flex()
            .items_center()
            .h(px(22.))
            .pl(px(12.))
            .pr(px(16.))
            .bg(p.accent_soft)
            .border_t_1()
            .border_color(p.accent_border)
            .text_size(FS_SM)
            .font_weight(gpui::FontWeight::BOLD)
            .text_color(p.accent)
            .child(div().min_w_0().truncate().child(label.to_owned()))
    });
    let line = div().relative().w_full().child(div().absolute().inset_0().bg(p.accent_soft)).child(row);
    let rail = div().absolute().left_0().top_0().bottom_0().w(px(3.)).bg(p.accent);
    div().relative().w_full().children(banner).child(line).child(rail).into_any_element()
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let t = t(cx);
        let dp = prefs(cx).clone();
        let size = code_size(cx);
        if size != self.size {
            self.size = size;
            self.list.remeasure();
        }
        let font = window.text_system().resolve_font(&gpui::font(crate::theme::FONT));
        self.char_w = window.text_system().advance(font, size, '0').map_or(7.2, |s| f32::from(s.width));
        let step = CONTEXT_STEPS.iter().position(|&c| c == dp.context).unwrap_or(2);
        let has_hunks = self.diff().is_some_and(|d| !d.hunks.is_empty());
        let tool = |id: &'static str, icn: Icon, tip: String, on: bool| btn(id).small().quiet().icon_size(icn, px(14.)).on(on).tip(tip);
        // 左边：状态字母、淡色目录 + 加粗文件名（目录先缩）、增删行数，悬停看完整路径
        let (dir, name) = match self.path.rsplit_once('/') {
            Some((dir, name)) => (Some(format!("{dir}/")), name.to_owned()),
            None => (None, self.path.clone()),
        };
        let full: SharedString = self.path.clone().into();
        let crumb = div()
            .id("diff-path")
            .flex()
            .flex_1()
            .min_w(px(100.))
            .items_center()
            .gap(px(8.))
            .overflow_hidden()
            .when(!self.path.is_empty(), |s| s.tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx)))
            .children(self.status.map(|s| div().flex_none().font_weight(FontWeight::BOLD).text_color(status_color(s, &p)).child(s.to_string())))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .overflow_hidden()
                    // 目录先缩到没有；文件名不跟着按比例缩，比整行还长时才省略
                    .children(dir.map(|d| div().min_w_0().flex_shrink(100.).truncate().text_color(p.muted).child(d)))
                    .child(div().flex_shrink_0().max_w(relative(1.)).min_w_0().truncate().font_weight(FontWeight::BOLD).child(name)),
            )
            .children(self.counts.map(|(a, d)| change_counts(a, d, &p)));
        let since = self.since.clone().map(|(on, toggle)| {
            let all = toggle.clone();
            div()
                .flex()
                .flex_none()
                .gap(px(2.))
                .child(btn("since-review").small().text(t.review.since).on(on).tip(t.review.since_tip).on_click(move |_, _, cx| toggle(true, cx)))
                .child(btn("all-changes").small().text(t.review.all).on(!on).tip(t.review.all_tip).on_click(move |_, _, cx| all(false, cx)))
        });
        // 右边：紧凑的工具按钮；窄到放不下时整组换到第二行，不往左压到别的栏上；比整栏还宽时组内再折行，按钮不被裁掉
        let tools = div()
            .flex()
            .flex_wrap()
            .flex_shrink(1.)
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .child(tool("prev", Icon::Up, t.diff_tools.previous.into(), false).disabled(!has_hunks).on_click(cx.listener(|this, _, _, cx| this.jump(false, cx))))
            .child(tool("next", Icon::Down, t.diff_tools.next.into(), false).disabled(!has_hunks).on_click(cx.listener(|this, _, _, cx| this.jump(true, cx))))
            .child(sep(cx))
            .child(tool("ws", Icon::Space, t.diff_tools.ignore_ws.into(), dp.ignore_ws).on_click(|_, _, cx| set_pref(cx, |p| p.ignore_ws = !p.ignore_ws)))
            .child(tool("hidden", Icon::Pilcrow, t.diff_tools.hidden.into(), dp.hidden).on_click(|_, _, cx| set_pref(cx, |p| p.hidden = !p.hidden)))
            .child(tool("wrap", Icon::Wrap, t.diff_tools.wrap.into(), dp.wrap).on_click(cx.listener(|this, _, _, cx| {
                set_pref(cx, |p| p.wrap = !p.wrap);
                this.prefs_changed(cx);
            })))
            .child(sep(cx))
            .child(tool("less", Icon::ContextLess, (t.diff_tools.less)(dp.context as usize), false).disabled(dp.whole || step == 0).on_click(move |_, _, cx| set_pref(cx, |p| p.context = CONTEXT_STEPS[step - 1])))
            .child(tool("more", Icon::ContextMore, (t.diff_tools.more)(dp.context as usize), false).disabled(dp.whole || step == CONTEXT_STEPS.len() - 1).on_click(move |_, _, cx| set_pref(cx, |p| p.context = CONTEXT_STEPS[step + 1])))
            .child(tool("whole", Icon::WholeFile, t.diff_tools.whole.into(), dp.whole).on_click(|_, _, cx| set_pref(cx, |p| p.whole = !p.whole)))
            .child(sep(cx))
            .child(tool("split", Icon::Split, t.diff_tools.side_by_side.into(), dp.side_by_side).on_click(cx.listener(|this, _, _, cx| {
                set_pref(cx, |p| p.side_by_side = !p.side_by_side);
                this.prefs_changed(cx);
            })));
        let in_zen = zen(cx).is_some();
        let tools = match self.zen.clone() {
            Some(view) => tools.child(sep(cx)).child(tool("zen", Icon::Maximize, t.diff_tools.zen.into(), in_zen).on_click(move |_, window, cx| set_zen(if in_zen { None } else { view.upgrade() }, window, cx))),
            None => tools,
        };
        let bar = div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap_x_2()
            .gap_y_1()
            .min_h(HEAD_H)
            .px(px(12.))
            .py(px(4.))
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .child(crumb)
            .children(since)
            .child(tools);

        let note = |text: String| div().p(px(16.)).text_color(p.muted).text_size(FS_MD).child(text);
        let mut area = div().relative().flex().flex_col().flex_1().min_w_0().min_h_0().bg(p.bg).text_size(FS_SM).line_height(px(LINE_H));
        if !self.error.is_empty() {
            area = area.child(note(self.error.clone()));
        }
        if self.page.is_some() {
            let next = self.page.as_ref().and_then(|d| d.next);
            let (offset, loading) = (self.offset, self.loading);
            area = area.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(32.))
                    .px(px(12.))
                    .bg(p.surface)
                    .border_b_1()
                    .border_color(p.border)
                    .text_color(p.muted)
                    .child(btn("page-prev").small().text(t.tools.previous_page).disabled(loading || offset == 0).on_click(cx.listener(move |this, _, _, cx| this.load_page(offset.saturating_sub(1000), cx))))
                    .child(format!("{} · {}", offset + 1, t.tools.readonly_page))
                    .child(btn("page-next").small().text(t.tools.next_page).disabled(loading || next.is_none()).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(n) = next {
                            this.load_page(n, cx);
                        }
                    }))),
            );
        }
        let paged = self.pager.is_some();
        let paged_button = |cx: &mut Context<Self>| btn("paged").text(t.tools.paged_preview).disabled(self.loading).on_click(cx.listener(|this, _, _, cx| this.load_page(0, cx)));
        match self.diff().cloned() {
            // 还没选文件：提示放在整块区域的正中
            None => area = area.child(note(t.pick_file.into()).flex_1().flex().items_center().justify_center()),
            Some(d) if d.binary => {
                area = match &d.images {
                    // 前后两张图并排，图高时在区域里上下滚动
                    Some(images) if images.iter().any(Option::is_some) => area.child(
                        div().flex().items_start().gap(px(16.)).p(px(16.)).flex_1().overflow_y_scrollbar().id("diff-images").children(images.iter().enumerate().map(|(i, src)| {
                            let caption = if i > 0 { t.tools.after } else { t.tools.before };
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().mb(px(12.)).child(caption))
                                .child(match src.as_deref().and_then(data_image) {
                                    Some(image) => img(image).max_w_full().into_any_element(),
                                    None => div().text_color(p.muted).child(t.tools.absent).into_any_element(),
                                })
                        })),
                    ),
                    _ => area.child(note(t.binary.into())),
                }
            }
            Some(d) if d.too_large => {
                area = area.child(note(t.too_large.into()));
                if paged {
                    area = area.child(div().flex().justify_center().child(paged_button(cx)));
                }
            }
            Some(d) if d.hunks.is_empty() => area = area.child(note(t.no_diff.into())),
            Some(d) => {
                if self.mode != Mode::Readonly && self.page.is_none() && partial_blocked(cx) {
                    area = area.child(div().flex_none().px(px(12.)).py(px(8.)).text_color(p.orange_text).bg(alpha(p.orange, p.tint)).text_size(FS_MD).child(t.diff_tools.filtered));
                }
                let this = cx.entity();
                let width = self.width.clone();
                let lines = list(self.list.clone(), move |ix, _, cx| render_item(&this, ix, cx)).size_full();
                // 记下宽度，并排分隔条和横向滚动要用
                let measure = gpui::canvas(move |b, _, _| width.set(f32::from(b.size.width)), |_, _, _, _| {}).absolute().size_full();
                let mut body = div()
                    .id("diff-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                        if e.keystroke.modifiers.control && e.keystroke.key == "c" {
                            this.copy(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.dragging = false;
                            this.pick_end(window, cx);
                        }),
                    )
                    .child(measure)
                    .child(lines)
                    .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, window, cx| {
                        // 横着滚：触控板横扫或按住 Shift 滚轮
                        if prefs(cx).wrap {
                            return;
                        }
                        let delta = e.delta.pixel_delta(window.line_height());
                        let dx = if e.shift { delta.y } else { delta.x };
                        if f32::from(dx) != 0. {
                            let max = this.max_scroll(cx);
                            this.scroll_x = (this.scroll_x - f32::from(dx)).clamp(0., max);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .vertical_scrollbar(&self.list);
                // 不换行且有超出的长行时，底部一条横向滚动条，可拖动；并排时两栏一起滚。
                // 底部留出滚动条的高度，滚到底时最后一行不被它挡住
                let max = self.max_scroll(cx);
                if !dp.wrap && max > 0. {
                    let width = self.width.get();
                    let split = layout::layout(cx).split;
                    let view = width * if dp.side_by_side { split.min(1. - split) } else { 1. };
                    let thumb = (width * view / (view + max)).max(24.);
                    let (from, me) = (self.scroll_x, cx.entity());
                    body = body.pb(px(10.)).child(
                        div().absolute().left_0().right_0().bottom_0().h(px(10.)).bg(alpha(p.surface, 0.85)).border_t_1().border_color(p.border).child(
                            div()
                                .id("hscroll")
                                .absolute()
                                .top(px(2.))
                                .bottom(px(2.))
                                .left(px((width - thumb) * from / max))
                                .w(px(thumb))
                                .rounded(px(3.))
                                .bg(p.border)
                                .hover(|s| s.bg(p.muted))
                                .on_mouse_down(gpui::MouseButton::Left, move |e, _, cx| {
                                    cx.stop_propagation();
                                    let me = me.clone();
                                    layout::start(
                                        e.position,
                                        true,
                                        move |delta, cx| {
                                            me.update(cx, |v, cx| {
                                                v.scroll_x = (from + delta * max / (width - thumb).max(1.)).clamp(0., max);
                                                cx.notify();
                                            })
                                        },
                                        cx,
                                    );
                                }),
                        ),
                    );
                }
                if dp.side_by_side {
                    let ratio = layout::layout(cx).split;
                    let width = self.width.get();
                    body = body.child(
                        div()
                            .id("split-divider")
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(ratio * width - 3.))
                            .w(px(6.))
                            .cursor_col_resize()
                            .hover(|s| s.bg(alpha(p.accent, 0.5)))
                            .tooltip(move |window, cx| Tooltip::new(t.drag_hint).build(window, cx))
                            .on_mouse_down(gpui::MouseButton::Left, move |e, _, cx| {
                                cx.stop_propagation();
                                if e.click_count == 2 {
                                    cx.global_mut::<layout::Layout>().split = 0.5;
                                    let l = layout::layout(cx);
                                    store::set(cx, "layout", l);
                                    return cx.refresh_windows();
                                }
                                // 拖的过程只改内存里的比例，不重新取 diff；松手时随布局写盘一次
                                let from = layout::layout(cx).split;
                                layout::start(e.position, true, move |delta, cx| {
                                    cx.global_mut::<layout::Layout>().split = layout::split_ratio(from + delta / width);
                                }, cx);
                            }),
                    );
                }
                area = area.child(body);
                let total: usize = d.hunks.iter().map(|h| h.lines.len()).sum();
                if total > MAX_LINES {
                    area = area.child(div().flex().flex_none().items_center().justify_center().gap(px(12.)).py(px(8.)).text_color(p.muted).child((t.truncated)(MAX_LINES)).when(paged, |s| s.child(paged_button(cx))));
                }
                if d.clipped {
                    area = area.child(div().py(px(8.)).flex().flex_none().justify_center().text_color(p.muted).child(t.tools.clipped_line));
                }
            }
        }
        let _ = (window, label);
        div().flex().flex_col().flex_1().min_w_0().min_h_0().child(bar).child(area)
    }
}

/// data:image/png;base64,... → 图片
fn data_image(src: &str) -> Option<Arc<gpui::Image>> {
    use base64::Engine;
    let (head, data) = src.strip_prefix("data:")?.split_once(";base64,")?;
    let format = match head {
        "image/png" => gpui::ImageFormat::Png,
        "image/jpeg" => gpui::ImageFormat::Jpeg,
        "image/gif" => gpui::ImageFormat::Gif,
        "image/webp" => gpui::ImageFormat::Webp,
        "image/bmp" => gpui::ImageFormat::Bmp,
        "image/svg+xml" => gpui::ImageFormat::Svg,
        "image/tiff" => gpui::ImageFormat::Tiff,
        "image/x-icon" | "image/vnd.microsoft.icon" => gpui::ImageFormat::Ico,
        _ => return None,
    };
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    Some(Arc::new(gpui::Image::from_bytes(format, bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(kind: char) -> Line {
        Line { kind, text: String::new(), old_no: None, new_no: None }
    }

    fn numbered(kind: char, old: Option<u32>, new: Option<u32>) -> Line {
        Line { kind, text: String::new(), old_no: old, new_no: new }
    }

    #[test]
    fn frame_covers_the_block_in_both_views_and_lights_detail_lines() {
        // 上下文、新增 15、删除旧 13、新增 16、上下文：块从新增 15 框到新增 16
        let lines = vec![numbered(' ', Some(12), Some(14)), numbered('+', None, Some(15)), numbered('-', Some(13), None), numbered('+', None, Some(16)), numbered(' ', Some(14), Some(17))];
        let d = Diff { binary: false, too_large: false, hunks: vec![engine::diff::Hunk { header: String::new(), lines }], images: None, next: None, paged: false, clipped: false };
        let mut frame = Frame { old: Some((13, 13)), new: Some((15, 16)), label: String::new(), focus: vec![(16, 16)] };
        let unified: Vec<Item> = std::iter::once(Item::Hunk(0)).chain((0..5).map(|i| Item::Line(0, i))).collect();
        assert_eq!(place_frame(&unified, Some(&d), Some(&frame)), (Some((2, 4)), HashSet::from([(0, 3)])));
        // 并排时删除和紧跟的新增排成一行
        let split: Vec<Item> = std::iter::once(Item::Hunk(0)).chain(split_rows(&d.hunks[0].lines).into_iter().map(|(l, r)| Item::Split(0, l, r))).collect();
        assert_eq!(place_frame(&split, Some(&d), Some(&frame)), (Some((2, 3)), HashSet::from([(0, 3)])));
        // 细项写的行号对不上新文件的行：按旧文件行号点亮删除行
        frame.focus = vec![(13, 13)];
        assert_eq!(place_frame(&unified, Some(&d), Some(&frame)).1, HashSet::from([(0, 2)]));
        // 块不在这份 diff 里：不画框
        frame.new = Some((40, 41));
        frame.old = None;
        assert_eq!(place_frame(&unified, Some(&d), Some(&frame)), (None, HashSet::new()));
    }

    #[test]
    fn pairs_deletions_with_following_additions() {
        let lines = [l(' '), l('-'), l('-'), l('+'), l(' '), l('+'), l('\\')];
        assert_eq!(split_rows(&lines), [(Some(0), Some(0)), (Some(1), Some(3)), (Some(2), None), (Some(4), Some(4)), (None, Some(5)), (None, Some(6))]);
    }

    #[test]
    fn hidden_marks_and_tabs() {
        let p = Palette::dark();
        let (text, styles) = display("a\tb c", None, None, true, &p);
        assert_eq!(text, "a→  b·c");
        assert_eq!(styles.len(), 2);
        let (plain, _) = display("\tx", None, None, false, &p);
        assert_eq!(plain, "    x");
    }

    #[test]
    fn word_changes_mark_only_the_changed_words() {
        let text = |kind: char, text: &str| Line { kind, text: text.into(), old_no: None, new_no: None };
        let lines = [text('-', "\tlet x = old_value + 1;"), text('+', "\tlet x = new_value + 2;"), text('-', "fn a() {}"), text('+', "struct Totally { different: u8 }")];
        let w = word_changes(&lines);
        assert_eq!(w[0], [9..18, 21..22]);
        assert_eq!(w[1], [9..18, 21..22]);
        // 改动超过六成：整行都算改了，不标词
        assert!(w[2].is_empty() && w[3].is_empty());
    }

    #[test]
    fn word_ranges_follow_tab_expansion() {
        let p = Palette::dark();
        // 制表符展开成 4 个空格：原文第 1 个字节的 x 在显示文本里是第 4 个
        let (text, styles) = display("\tx = 1", None, Some((&[1..2], p.red)), false, &p);
        assert_eq!(text, "    x = 1");
        assert_eq!(styles.iter().find(|(_, s)| s.background_color.is_some()).map(|(r, _)| r.clone()), Some(4..5));
    }

    #[test]
    fn columns_count_wide_chars() {
        assert_eq!(columns("a\t中"), 1 + 4 + 2);
    }

    #[test]
    fn selection_columns_map_to_bytes() {
        // a 占第 0 列，制表符补到第 4 列，中占 4、5 两列
        let s = "a\t中b";
        assert_eq!(byte_at(s, 0), 0);
        assert_eq!(byte_at(s, 1), 1);
        assert_eq!(byte_at(s, 2), 1);
        assert_eq!(byte_at(s, 3), 2);
        assert_eq!(byte_at(s, 4), 2);
        assert_eq!(byte_at(s, 5), 2);
        assert_eq!(byte_at(s, 6), 5);
        assert_eq!(byte_at(s, usize::MAX), s.len());
    }
}
