//! 变更文件按目录层级显示：文件夹在前，只有一个子目录的目录并成一行，折起来的文件夹不展开。
//! 还有全应用共用的文件行和文件夹行、文件列表上方的一排工具（筛选、全部展开 / 折叠、按文件夹显示）和按类型区分的文件图标。

use crate::diff_view::{prefs, set_pref};
use crate::i18n::t;
use crate::icons::{icon, Icon};
use crate::theme::{palette, Palette, CONTROL_SM, FS_SM, R_MD};
use crate::ui::{btn, change_counts, rail, status_color};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, App, Div, Entity, FontWeight, Pixels, SharedString, Stateful};
use gpui_component::tooltip::Tooltip;
use gpui_component::input::{Input, InputState};
use gpui_component::Sizable;
use std::collections::{BTreeMap, HashSet};

pub struct TreeRow<T> {
    /// 文件是它的路径；文件夹是目录路径加 `/`，折叠状态按这个键记
    pub key: String,
    pub depth: usize,
    pub name: String,
    /// 文件行
    pub item: Option<T>,
    /// 文件夹行：其下所有文件，批量暂存 / 丢弃用
    pub items: Vec<T>,
    pub open: bool,
}

#[derive(Default)]
struct Dir<T> {
    dirs: BTreeMap<String, Dir<T>>,
    files: Vec<T>,
}

fn all<T: Clone>(dir: &Dir<T>) -> Vec<T> {
    dir.dirs.values().flat_map(all).chain(dir.files.iter().cloned()).collect()
}

/// 把路径列表摊成带深度的行
pub fn tree_rows<T: Clone>(items: &[T], path: impl Fn(&T) -> &str, closed: &HashSet<String>) -> Vec<TreeRow<T>> {
    let mut root = Dir { dirs: BTreeMap::new(), files: Vec::new() };
    // 未跟踪的嵌套仓库在状态里是以 / 结尾的一条
    let parts = |item: &T| path(item).trim_end_matches('/').split('/').map(str::to_owned).collect::<Vec<_>>();
    for item in items {
        let p = parts(item);
        let mut dir = &mut root;
        for part in &p[..p.len() - 1] {
            dir = dir.dirs.entry(part.clone()).or_insert_with(|| Dir { dirs: BTreeMap::new(), files: Vec::new() });
        }
        dir.files.push(item.clone());
    }
    let mut rows = Vec::new();
    fn walk<T: Clone>(dir: &Dir<T>, prefix: &str, depth: usize, rows: &mut Vec<TreeRow<T>>, closed: &HashSet<String>, parts: &dyn Fn(&T) -> Vec<String>) {
        for (name, child) in &dir.dirs {
            let mut name = name.clone();
            let mut child = child;
            while child.files.is_empty() && child.dirs.len() == 1 {
                let (next, only) = child.dirs.iter().next().unwrap();
                name = format!("{name}/{next}");
                child = only;
            }
            let key = format!("{prefix}{name}/");
            let open = !closed.contains(&key);
            rows.push(TreeRow { key: key.clone(), depth, name, item: None, items: all(child), open });
            if open {
                walk(child, &key, depth + 1, rows, closed, parts);
            }
        }
        for item in &dir.files {
            let p = parts(item);
            rows.push(TreeRow { key: p.join("/"), depth, name: p.last().unwrap().clone(), item: Some(item.clone()), items: Vec::new(), open: false });
        }
    }
    walk(&root, "", 0, &mut rows, closed, &parts);
    rows
}


/// 文件列表上方的一排：按路径筛选、全部展开 / 折叠、树 / 平铺切换
pub fn file_list_bar(filter: &Entity<InputState>, on_fold: impl Fn(bool, &mut App) + Clone + 'static, cx: &App) -> impl IntoElement {
    let t = t(cx);
    let tree = prefs(cx).tree;
    let (f1, f2) = (on_fold.clone(), on_fold);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .px(px(8.))
        .py(px(4.))
        // 输入框自带的 h() 只管多行，单行用最小高度撑到和按钮一样高
        .child(div().flex_1().min_w_0().mr(px(4.)).child(Input::new(filter).small().min_h(CONTROL_SM).text_size(FS_SM).cleanable(true)))
        .child(btn("expand-all").small().quiet().icon_size(Icon::Expand, px(14.)).disabled(!tree).tip(t.file_list.expand_all).on_click(move |_, _, cx| f1(true, cx)))
        .child(btn("collapse-all").small().quiet().icon_size(Icon::Collapse, px(14.)).disabled(!tree).tip(t.file_list.collapse_all).on_click(move |_, _, cx| f2(false, cx)))
        .child(btn("tree").small().quiet().icon_size(Icon::Tree, px(14.)).on(tree).tip(t.file_list.tree).on_click(|_, _, cx| set_pref(cx, |p| p.tree = !p.tree)))
}

/// 新建筛选框
pub fn filter_input(window: &mut gpui::Window, cx: &mut App) -> Entity<InputState> {
    let placeholder = t(cx).file_list.filter;
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

/// 文件行、文件夹行（以及和它们同列的栏标题、组标题）的高度：只渲染看得见的行的列表要求各行一样高
pub const FILE_ROW_H: f32 = 30.;

/// 树里一行的左内边距：每深一层多 16px。文件行的状态字母和文件夹的箭头同宽，文件名和文件夹名对齐
fn indent(depth: Option<usize>) -> Pixels {
    px(8. + depth.unwrap_or(0) as f32 * 16.)
}

/// 一行文件。全应用的文件列表（本地更改、提交详情和用它的拉取 / 合并请求、版本比较、贮藏，AI 审查）都用这一种行
pub struct FileRow {
    pub id: SharedString,
    pub path: String,
    pub old_path: Option<String>,
    /// git 的状态字母，未跟踪是 '?'
    pub status: char,
    /// 树形显示时的层级；平铺时为 None，文件名后面跟淡色的目录
    pub depth: Option<usize>,
    pub selected: bool,
    pub lines: Option<(u32, u32)>,
    /// 被忽略规则命中：名字和图标变淡
    pub dim: bool,
    /// 悬停提示里路径后面再补的一句（状态的名字、AI 审查的状态）
    pub note: Option<String>,
}

/// 悬停或选中时盖在行右端的操作按钮，平时不占位置：先铺一层不透明的底，再铺和行一样的悬停 / 选中色，盖住下面的行数
fn hover_actions(group: SharedString, selected: bool, actions: AnyElement, p: &Palette) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .flex()
        .items_center()
        .rounded_r(R_MD)
        .bg(p.bg)
        .when(!selected, |s| s.invisible().group_hover(group, |s| s.visible()))
        .child(div().h_full().flex().items_center().gap(px(2.)).pl(px(6.)).pr(px(10.)).rounded_r(R_MD).bg(if selected { p.selection } else { p.hover }).child(actions))
}

/// 从左到右：`lead`（勾选框）、状态字母、文件图标、文件名（最后才缩）和淡色目录（先缩）、`mark`（风险点）、`+N −M`。
/// 选中时铺选中底、左边一条强调色轨；`actions` 见 `hover_actions`。
/// 返回的是整行（左右各缩 6px 的圆角底在里面），点击、右键、拖动挂在它上面
pub fn file_row(r: FileRow, lead: Option<AnyElement>, mark: Option<AnyElement>, actions: Option<AnyElement>, cx: &App) -> Stateful<Div> {
    let p = palette(cx).clone();
    let trimmed = r.path.trim_end_matches('/');
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed).to_owned();
    let dir = r.depth.is_none().then(|| trimmed.rsplit_once('/').map(|(d, _)| format!("{d}/"))).flatten();
    let tip: SharedString = match (&r.old_path, &r.note) {
        (Some(old), Some(note)) => format!("{old} → {} · {note}", r.path).into(),
        (Some(old), None) => format!("{old} → {}", r.path).into(),
        (None, Some(note)) => format!("{} · {note}", r.path).into(),
        (None, None) => r.path.clone().into(),
    };
    let group = r.id.clone();
    let selected = r.selected;
    let counts = r.lines.filter(|&(a, d)| a + d > 0).map(|(a, d)| change_counts(a, d, &p));
    let inner = div()
        .relative()
        .flex()
        .items_center()
        .gap(px(7.))
        .h(px(FILE_ROW_H))
        .pl(if r.depth.is_some() { indent(r.depth) } else { px(10.) })
        .pr(px(16.))
        .rounded(R_MD)
        .when(selected, |s| s.bg(p.selection).child(rail(&p)))
        .when(!selected, |s| s.group_hover(group.clone(), |s| s.bg(p.hover)))
        .children(lead)
        .child(div().flex_none().w(px(14.)).flex().justify_center().text_size(FS_SM).font_weight(FontWeight::BOLD).text_color(if r.dim { p.muted } else { status_color(r.status, &p) }).child(r.status.to_string()))
        .child(div().flex_none().when(r.dim, |d| d.opacity(0.5)).child(file_icon(&r.path, px(14.), cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_baseline()
                .gap(px(6.))
                .overflow_hidden()
                .child(div().min_w_0().truncate().text_color(if r.dim { p.muted } else { p.text }).child(name))
                .when_some(dir, |s, dir| s.child(div().min_w_0().flex_shrink(100.).truncate().text_size(FS_SM).text_color(p.muted).child(dir))),
        )
        .children(mark)
        .children(counts)
        .children(actions.map(|a| hover_actions(group.clone(), selected, a, &p)));
    div().id(r.id).group(group).w_full().px(px(6.)).tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)).child(inner)
}

/// 一行文件夹：箭头、文件夹图标、名字、文件数；`actions` 同文件行。点击折起或展开由调用方挂上去
pub fn folder_row(id: SharedString, name: &str, count: usize, open: bool, depth: usize, actions: Option<AnyElement>, cx: &App) -> Stateful<Div> {
    let p = palette(cx).clone();
    let group = id.clone();
    div().id(id).group(group.clone()).w_full().px(px(6.)).child(
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(7.))
            .h(px(FILE_ROW_H))
            .pl(indent(Some(depth)))
            .pr(px(16.))
            .rounded(R_MD)
            .text_size(FS_SM)
            .text_color(p.muted)
            .group_hover(group.clone(), |s| s.bg(p.hover).text_color(p.text))
            .child(div().flex_none().w(px(14.)).flex().justify_center().child(icon(if open { Icon::Down } else { Icon::Right }, px(12.), p.muted)))
            .child(icon(Icon::Folder, px(14.), p.muted))
            .child(div().min_w_0().truncate().child(name.to_owned()))
            .child(div().flex_none().child(count.to_string()))
            .children(actions.map(|a| hover_actions(group, false, a, &p))),
    )
}

// ---------- 文件图标 ----------

/// 「形状 颜色: 扩展名…」；primer 里文件图标一律用 muted，颜色列只保留作识别用，不再画出来
const TABLE: &[(Icon, u32, &str)] = &[
    (Icon::Code, 0x00a2ff, "luau"),
    (Icon::Code, 0x7986cb, "lua"),
    (Icon::Roblox, 0x00a2ff, "rbxl rbxlx rbxm rbxmx"),
    (Icon::Code, 0x3b82c4, "ts mts cts tsx"),
    (Icon::Code, 0xd4a72c, "js mjs cjs jsx"),
    (Icon::Code, 0x4b8bbe, "py pyw"),
    (Icon::Code, 0xdea584, "rs"),
    (Icon::Code, 0x00add8, "go"),
    (Icon::Code, 0x659ad2, "c h"),
    (Icon::Code, 0xf34b7d, "cpp cc cxx hpp hh"),
    (Icon::Code, 0x9b4f96, "cs"),
    (Icon::Code, 0xe76f00, "java"),
    (Icon::Code, 0xa97bff, "kt kts"),
    (Icon::Code, 0xf05138, "swift"),
    (Icon::Code, 0xcc342d, "rb"),
    (Icon::Code, 0x8892bf, "php"),
    (Icon::Code, 0xff3e00, "svelte"),
    (Icon::Code, 0x41b883, "vue"),
    (Icon::Code, 0xe44d26, "html htm"),
    (Icon::Code, 0x8a63d2, "css"),
    (Icon::Code, 0xcf649a, "scss sass less"),
    (Icon::Code, 0x6e9f18, "glsl hlsl shader"),
    (Icon::Doc, 0x519aba, "md markdown mdx"),
    (Icon::Doc, 0, "txt log rst"),
    (Icon::Doc, 0xb7472a, "pdf doc docx ppt pptx"),
    (Icon::Braces, 0xcbcb41, "json jsonc json5"),
    (Icon::Braces, 0xe37933, "xml plist"),
    (Icon::Braces, 0x6d8086, "yml yaml"),
    (Icon::Settings, 0x9c8b6e, "toml"),
    (Icon::Settings, 0x6d8086, "ini cfg conf env editorconfig properties"),
    (Icon::Table, 0x4caf50, "csv tsv xls xlsx"),
    (Icon::Table, 0xe38c00, "sql sqlite db"),
    (Icon::Image, 0xa074c4, "png jpg jpeg gif webp bmp ico tga psd"),
    (Icon::Image, 0xffb13b, "svg"),
    (Icon::Media, 0xd16d9e, "mp3 wav ogg flac mp4 mov webm avi mkv"),
    (Icon::BoxIcon, 0xafb42b, "zip rar 7z gz tar tgz"),
    (Icon::BoxIcon, 0, "exe dll so dylib bin dat wasm"),
    (Icon::Font, 0xec5f67, "ttf otf woff woff2"),
    (Icon::Terminal, 0x89e051, "sh bash zsh fish"),
    (Icon::Terminal, 0x5391fe, "ps1 bat cmd"),
    (Icon::Lock, 0, "lock pem key crt"),
];

/// 没有扩展名或扩展名说明不了问题的文件，按整个文件名认
const BY_NAME: &[(&str, Icon, u32)] = &[
    (".gitignore", Icon::Git, 0xf05033),
    (".gitattributes", Icon::Git, 0xf05033),
    (".gitmodules", Icon::Git, 0xf05033),
    ("dockerfile", Icon::BoxIcon, 0x2496ed),
    ("makefile", Icon::Terminal, 0xe37933),
    ("license", Icon::Doc, 0xcbcb41),
];

pub fn file_icon_of(path: &str) -> (Icon, Option<u32>) {
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_lowercase();
    if let Some((_, i, c)) = BY_NAME.iter().find(|(n, _, _)| *n == name) {
        return (*i, Some(*c));
    }
    let ext = name.rsplit_once('.').map_or(name.as_str(), |(_, e)| e);
    TABLE.iter().find(|(_, _, exts)| exts.split(' ').any(|e| e == ext)).map_or((Icon::File, None), |(i, c, _)| (*i, (*c != 0).then_some(*c)))
}

pub fn file_icon(path: &str, size: Pixels, cx: &App) -> impl IntoElement {
    let (glyph, _) = file_icon_of(path);
    icon(glyph, size, palette(cx).muted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_first_and_chains_merged() {
        let items = ["src/lib/locales/en.ts", "src/lib/locales/zh.ts", "README.md", "src/main.ts"];
        let rows = tree_rows(&items, |s| s, &HashSet::new());
        let shape: Vec<_> = rows.iter().map(|r| (r.depth, r.name.as_str(), r.item.is_some())).collect();
        assert_eq!(shape, [(0, "src", false), (1, "lib/locales", false), (2, "en.ts", true), (2, "zh.ts", true), (1, "main.ts", true), (0, "README.md", true)]);
        assert_eq!(rows[0].items.len(), 3);
    }

    #[test]
    fn closed_folders_hide_children() {
        let items = ["a/x", "a/y", "b"];
        let closed = HashSet::from(["a/".to_owned()]);
        let rows = tree_rows(&items, |s| s, &closed);
        assert_eq!(rows.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), ["a/", "b"]);
        assert!(!rows[0].open);
    }

    #[test]
    fn icons_by_name_and_extension() {
        assert_eq!(file_icon_of("x/.gitignore").0, Icon::Git);
        assert_eq!(file_icon_of("game/init.LUAU"), (Icon::Code, Some(0x00a2ff)));
        assert_eq!(file_icon_of("notes"), (Icon::File, None));
        assert_eq!(file_icon_of("a.txt"), (Icon::Doc, None));
    }
}
