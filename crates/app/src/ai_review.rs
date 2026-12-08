//! 「AI 审查」页：左边是审查范围里改动的文件（带分析状态），中间原生 diff，右边逐块的 AI 评注。
//! 三种范围：工作区 / 分支已提交 / 已提交 + 工作区。点文件中右两栏一起换；没分析过的文件右栏给「单文件分析」「全量分析」两个按钮。
//! 分析一次只跑一个文件（agy 会话在一轮里复用），全量分析跳过全命中缓存的文件、先分析正在看的文件、逐文件回显。
//! 缓存、记忆、历史在引擎的 ai::store，存在应用数据目录；「需 AI 复核」和导出写工作区的 .ai-review/current.md。

use crate::diff_view::{self, DiffPrefs, DiffView, Mode, Pager};
use crate::file_tree::{file_icon, file_list_bar, filter_input, folder_row, indent, tree_rows, TreeRow};
use crate::git::{self, Session};
use crate::i18n::{ai::Ai, error_text, t, I18n, Locale};
use crate::icons::Icon;
use crate::layout::{self, layout, Key};
use crate::repo_view::RepoView;
use crate::revision_picker::{Picked, RevisionPicker};
use crate::store as prefs_store;
use crate::theme::{alpha, palette, select_bar, Palette, DISPLAY, FS_MD, FS_SM, LH_BODY, MONO, PROSE};
use crate::time::fmt_time;
use crate::ui::{btn, sep};
use engine::ai::backend::{failure, Client, Config, Failure, Failures, Provider, MAX_FILE_FAILURES};
use engine::ai::ignore::{self, Ignore};
use engine::ai::prompt::{self, FileInput, Lang, Memory, ReviewFile};
use engine::ai::scope::{self, Block, Kind, Resolved, Scope, ScopeFile};
use engine::ai::store::{self, CachedBlock, Conventions, Entry, EntryFile, MarkStatus, Store};
use engine::ai::{export, now, Analysis, Dimension, Finding, GlobalReview, Risk, TopItem};
use gpui::prelude::*;
use gpui::{div, px, relative, uniform_list, AnyElement, AnyView, App, Context, Entity, FontWeight, Hsla, ScrollHandle, SharedString, Subscription, Task, UniformListScrollHandle, WeakEntity, Window};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{Disableable, Sizable};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// 禅模式下 AI 审查栏最宽这么多，多出来的宽度给 diff
const ZEN_PANEL_MAX: f32 = 560.;

/// 所有仓库共用的设置，存 settings.json 的 aiReview
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Prefs {
    backend: Config,
    /// 工作区范围把未跟踪的新文件一起分析
    untracked: bool,
    /// 忽略规则：每行一条正则，保存时校验过（`ignore::parse`）
    ignore: Vec<String>,
    /// 页面上「忽略匹配文件」的开关：开着时全量分析跳过命中规则的文件
    skip_ignored: bool,
}

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs { backend: Config::default(), untracked: true, ignore: Vec::new(), skip_ignored: false }
    }
}

fn prefs(cx: &App) -> Prefs {
    prefs_store::get(cx, "aiReview").unwrap_or_default()
}

fn lang(cx: &App) -> Lang {
    if cx.global::<I18n>().locale == Locale::Zh { Lang::Zh } else { Lang::En }
}

fn ai(cx: &App) -> &'static Ai {
    &t(cx).ai
}

fn risk_color(p: &Palette, r: Option<Risk>) -> Hsla {
    match r {
        Some(Risk::High) => p.red,
        Some(Risk::Medium) => p.orange,
        Some(Risk::Contract) => p.blue,
        Some(Risk::Low) => p.green,
        None => p.muted,
    }
}

/// AI 文字里的 `**重点**` 记号去掉再显示
// TODO: 把 **重点** 按所在区域的语义着色，代替直接去掉记号
fn plain(s: &str) -> String {
    s.replace("**", "")
}

/// 状态点：8px 实心方块或空心方块，形状配文字，不单靠颜色
fn dot(color: Hsla, hollow: bool) -> gpui::Div {
    let d = div().flex_none().size(px(8.)).rounded(px(2.));
    if hollow { d.border_1().border_color(color) } else { d.bg(color) }
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    File,
    Review,
    History,
    /// 看历史里的一条（按记录时间找：历史满了删掉最旧的一条时下标会变）
    Entry(i64),
}

#[derive(Clone, PartialEq, Debug)]
enum FileState {
    Skip,
    New,
    Partial(usize, usize),
    Running,
    Queued,
    Done(Option<Risk>),
    Recheck,
}

/// 文件树的一行：不带改动块，每次渲染建一遍也不费事
#[derive(Clone)]
struct FileItem {
    path: String,
    status: char,
    untracked: bool,
    state: FileState,
    /// 开着「忽略匹配文件」、路径命中忽略规则
    ignored: bool,
    /// 这一页上次分析它出错了（点「停止」打断的不算）：文件树里标「出错」，悬停看原因
    error: Option<String>,
}

/// 一个文件这次在本页分析的结果
#[derive(Clone, Default)]
struct Outcome {
    path: String,
    /// 实际分析的块：等回复的时候文件可能又改了，历史记的是这些
    blocks: Vec<String>,
    reused: usize,
    updated: usize,
    fresh: usize,
    missing: usize,
    error: Option<String>,
    at: i64,
}

impl Outcome {
    /// 出错原因；点「停止」打断的不算出错
    fn failure(&self) -> Option<&str> {
        self.error.as_deref().filter(|e| *e != "PR_AI_CANCELLED")
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Conventions,
    Files,
    Review,
}

/// 正在跑的一轮分析
struct Run {
    queue: VecDeque<String>,
    current: Option<String>,
    /// 全量分析或仅重跑全局审查：跑完做全局深度审查，记一条全量历史；否则每个文件各记一条单文件历史
    whole: bool,
    /// 这些文件忽略缓存
    forced: HashSet<String>,
    done: usize,
    total: usize,
    /// 出错的文件数（点「停止」打断的不算）
    failed: usize,
    phase: Phase,
    cancel: Arc<AtomicBool>,
    /// 开始时的范围两端：跑的过程中范围变了（提交、切分支），全量历史和全局深度审查就不记
    resolved: Resolved,
    /// 开始时生效的忽略规则：命中的文件不进全量历史和全局深度审查（中途单独分析的也一样）
    ignore: Ignore,
    /// 全量分析攒着的快照，和这一轮的全局深度审查（审查失败或被停下时没有）
    entry: Entry,
    review: Option<GlobalReview>,
    _task: Task<()>,
}

/// 关页签时还在跑：叫后台的请求马上停下，agy 进程不再白跑到超时
impl Drop for Run {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// 后台分析一个文件要的东西
struct Job {
    file: ScopeFile,
    /// 文件记忆记在哪一格（`store::slot`）
    slot: String,
    force: bool,
    lang: Lang,
    background: String,
    conventions: String,
    store: Arc<Mutex<Store>>,
    client: Arc<Mutex<Client>>,
    cancel: Arc<AtomicBool>,
}

/// 分析一个文件：命中缓存的块直接用；其余的块一次请求发出去，文件分析过就带上上次的精简记忆。
/// 回复带全文修改概览，命中缓存的块只给标题，概览照样覆盖整个文件
fn work(j: Job) -> Outcome {
    let mut o = Outcome { path: j.file.path.clone(), blocks: j.file.blocks.iter().map(|b| b.fingerprint.clone()).collect(), at: now(), ..Default::default() };
    let (misses, reviewed, memory) = {
        let mut s = j.store.lock().unwrap();
        let (mut misses, mut reviewed) = (Vec::new(), Vec::new());
        for b in &j.file.blocks {
            match s.hit(&b.fingerprint).filter(|_| !j.force) {
                Some(a) => reviewed.push(a.title),
                None => misses.push(b.clone()),
            }
        }
        let memory = if misses.is_empty() { None } else { s.memory(&j.slot, &j.file.path, &j.file.blocks) };
        (misses, reviewed, memory)
    };
    o.reused = j.file.blocks.len() - misses.len();
    if misses.is_empty() {
        let mut s = j.store.lock().unwrap();
        s.remember(&j.slot, &j.file.path, &j.file.blocks, None);
        let _ = s.save();
        return o;
    }
    let ids: Vec<(String, &Block)> = misses.iter().enumerate().map(|(i, b)| (format!("b{}", i + 1), b)).collect();
    let input = FileInput { path: &j.file.path, status: j.file.status, old_path: j.file.old_path.as_deref(), blocks: ids.clone(), reviewed };
    let user = prompt::analysis_user(&input, &j.background, &j.conventions, memory.as_ref().unwrap_or(&Memory::default()));
    let reply = j.client.lock().unwrap().complete(&prompt::analysis_system(j.lang), &user, &j.cancel);
    match reply.and_then(|r| prompt::parse_analysis(&r)) {
        Err(e) => o.error = Some(e),
        Ok(r) => {
            let mut s = j.store.lock().unwrap();
            let mut answered = 0;
            for (id, b) in &ids {
                if let Some(a) = r.blocks.get(id) {
                    s.put(&j.file.path, b, a.clone());
                    answered += 1;
                }
            }
            o.missing = ids.len() - answered;
            if memory.is_some() {
                o.updated = answered;
            } else {
                o.fresh = answered;
            }
            // 有块没回：记忆留着上一版，补分析那几块时模型还看得到上次的结论；概览也不记，它说的块不全
            if o.missing == 0 {
                s.remember(&j.slot, &j.file.path, &j.file.blocks, Some(r.previous));
                if !r.summary.is_empty() {
                    s.put_summary(&j.file.blocks, r.summary);
                }
            }
            let _ = s.save();
        }
    }
    o
}

/// 仓库规范摘要：规范文件的哈希没变就用缓存，变了（或第一次）让模型提炼一次
fn conventions(root: PathBuf, store: Arc<Mutex<Store>>, client: Arc<Mutex<Client>>, cancel: Arc<AtomicBool>, lang: Lang) -> engine::Result<String> {
    let rules = prompt::repo_rules(&root);
    if rules.hash.is_empty() {
        return Ok(String::new());
    }
    if let Some(c) = store.lock().unwrap().data.conventions.as_ref().filter(|c| c.hash == rules.hash) {
        return Ok(c.text.clone());
    }
    let mut c = client.lock().unwrap();
    let can_read = c.is_agy();
    let reply = c.complete(&prompt::conventions_system(lang, can_read), &prompt::conventions_user(&rules, !can_read), &cancel)?;
    let text = prompt::parse_conventions(&reply);
    let mut s = store.lock().unwrap();
    s.data.conventions = Some(Conventions { hash: rules.hash, text: text.clone() });
    let _ = s.save();
    Ok(text)
}

/// 全局深度审查要的东西：范围里已分析的文件（被忽略的除外）、改了还没分析的文件
struct ReviewInput {
    files: Vec<ReviewFile>,
    pending: Vec<String>,
    background: String,
    conventions: String,
}

/// 全局深度审查：一次请求，范围里没有已分析的块时没有结果
fn deep_review(input: ReviewInput, client: Arc<Mutex<Client>>, cancel: Arc<AtomicBool>, lang: Lang) -> engine::Result<Option<GlobalReview>> {
    if input.files.is_empty() {
        return Ok(None);
    }
    let user = prompt::review_user(&input.files, &input.pending, &input.background, &input.conventions);
    let reply = client.lock().unwrap().complete(&prompt::review_system(lang), &user, &cancel)?;
    prompt::parse_review(&reply, &input.files).map(Some)
}

/// 范围里有没有全量分析要跑的文件：有改动块（二进制、太大的没有）、也没被忽略
fn any_to_analyze(files: &[ScopeFile], ignore: &Ignore) -> bool {
    files.iter().any(|f| !f.blocks.is_empty() && !ignore.matches(&f.path))
}

/// 一轮全量（或仅重跑全局审查）记不记历史：分析出了新的块，或做成了全局深度审查。
/// 都没有（全命中缓存、审查失败或被停下）时不记，这个范围上一次的审查结果照常显示
fn worth_recording(e: &Entry) -> bool {
    e.review.is_some() || e.updated + e.fresh > 0
}

/// 能不能仅重跑全局审查：没被忽略的文件里至少有一块分析过
fn any_analyzed(files: &[ScopeFile], ignore: &Ignore, store: &Store) -> bool {
    files.iter().any(|f| !ignore.matches(&f.path) && f.blocks.iter().any(|b| store.analysis(&b.fingerprint).is_some()))
}

/// 命中忽略规则的文件标不标「已忽略」（文件树的标记、右栏的提示）：还没分析过的标；分析过的（风险、复核标记）、
/// 正在跑或排队的、这一页分析出错的照常显示。只分析了一部分块的文件平时也标「未分析」，算没分析过
fn shows_ignored(state: &FileState, failed: bool) -> bool {
    !failed && matches!(state, FileState::Skip | FileState::New | FileState::Partial(..))
}

/// 保存设置后「忽略匹配文件」开着没有：第一次填规则就是想用，顺手打开；之后只由页面上的勾选框管；规则清空就关掉
fn skip_after_save(old: &Prefs, ignore: &[String]) -> bool {
    !ignore.is_empty() && (old.skip_ignored || old.ignore.is_empty())
}

/// 设置对话框里忽略规则写错时，在输入框下面写出第几行、哪条、错在哪
fn ignore_error(v: &crate::dialog::Values, cx: &App) -> AnyElement {
    match ignore::parse(&v.text("ignore")) {
        Err(e) => div().text_size(FS_SM).text_color(palette(cx).red).child((ai(cx).ignore_bad)(e.line, &e.pattern, &e.reason)).into_any_element(),
        Ok(_) => div().into_any_element(),
    }
}

pub struct AiReview {
    session: Arc<Session>,
    repo: WeakEntity<RepoView>,
    store: Arc<Mutex<Store>>,
    /// 这个页签是哪个工作树（`store::worktree_id`）：同一仓库的工作树共用一份存储，带工作区的范围的文件记忆按它分开
    worktree: String,
    scope: Scope,
    target: Entity<RevisionPicker>,
    resolved: Option<Resolved>,
    files: Vec<ScopeFile>,
    loading: bool,
    error: String,
    request: usize,
    selected: Option<String>,
    diff: Entity<DiffView>,
    diff_request: usize,
    diff_error: String,
    /// diff 读完后要定位的行（点了别的文件的发现位置）
    pending_reveal: Option<(Option<u32>, Option<u32>)>,
    /// 右栏里点中的块
    active: Option<String>,
    filter: Entity<InputState>,
    closed: HashSet<String>,
    scroll: UniformListScrollHandle,
    panel_scroll: ScrollHandle,
    tab: Tab,
    run: Option<Run>,
    outcomes: HashMap<String, Outcome>,
    /// 这个范围最近一次全量记录的全局深度审查；那条记录是全局深度审查之前记的旧格式时，改放它的要点
    review: Option<GlobalReview>,
    legacy_top: Vec<TopItem>,
    review_error: String,
    /// 本页的提示（导出成功、整轮停下的原因）
    message: String,
    show_files: bool,
    show_panel: bool,
    show_last: bool,
    notes: HashMap<String, Entity<InputState>>,
    /// 上一轮留下的连接（agy 进程还热着，第二轮约 10 秒、冷启动约 60 秒）：后端设置和 Key 没变、空闲不到 10 分钟就接着用
    client: Option<(Arc<Mutex<Client>>, Config, String)>,
    idle: Option<Task<()>>,
    /// 设置里的忽略规则和编好的正则：规则没变就不重新编
    compiled: (Vec<String>, Ignore),
    _note_subs: Vec<Subscription>,
    _subs: Vec<Subscription>,
}

impl AiReview {
    pub fn new(session: Arc<Session>, repo: WeakEntity<RepoView>, scope: Option<Scope>, window: &mut Window, cx: &mut Context<Self>) -> AiReview {
        let store = Store::for_repo(&prefs_store::dir().join("ai-review"), &session.repo);
        let worktree = store::worktree_id(&session.repo);
        let mut scope = Scope::default().jump(scope.unwrap_or_default());
        if scope.target.is_empty() {
            scope.target = store.lock().unwrap().data.target.clone();
        }
        if scope.target.is_empty() {
            // 第一次用：按顺序找 origin/develop、develop、origin/main……，在后台找，打开页面不卡
            let session = session.clone();
            cx.spawn_in(window, async move |this, cx| {
                let Some(value) = cx.background_spawn(async move { scope::default_target(&session.repo) }).await else { return };
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.scope.target.is_empty() {
                        this.target.update(cx, |p, cx| p.set_value(value.clone(), window, cx));
                        this.change_scope(Scope { target: value, ..this.scope.clone() }, cx);
                    }
                });
            })
            .detach();
        }
        let target = {
            let (r, value) = (repo.clone(), scope.target.clone());
            cx.new(|cx| RevisionPicker::new(r, "", &value, window, cx))
        };
        let diff = cx.new(DiffView::new);
        let view: AnyView = cx.entity().into();
        diff.update(cx, |d, _| d.zen = Some(Rc::new(view.downgrade())));
        let filter = filter_input(window, cx);
        let subs = vec![
            cx.subscribe(&target, |this, _, e: &Picked, cx| this.set_target(e.0.clone(), cx)),
            cx.observe_global::<DiffPrefs>(|this, cx| this.load_diff(cx)),
            cx.subscribe(&filter, |_, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let mut this = AiReview {
            session,
            repo,
            store,
            worktree,
            scope,
            target,
            resolved: None,
            files: Vec::new(),
            loading: false,
            error: String::new(),
            request: 0,
            selected: None,
            diff,
            diff_request: 0,
            diff_error: String::new(),
            pending_reveal: None,
            active: None,
            filter,
            closed: HashSet::new(),
            scroll: UniformListScrollHandle::new(),
            panel_scroll: ScrollHandle::new(),
            tab: Tab::File,
            run: None,
            outcomes: HashMap::new(),
            review: None,
            legacy_top: Vec::new(),
            review_error: String::new(),
            message: String::new(),
            show_files: true,
            show_panel: true,
            show_last: false,
            notes: HashMap::new(),
            client: None,
            idle: None,
            compiled: (Vec::new(), Ignore::default()),
            _note_subs: Vec::new(),
            _subs: subs,
        };
        this.reload(cx);
        this
    }

    /// 从本地更改或版本比较跳过来：换范围再读
    pub fn set_scope(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.scope.jump(scope);
        if scope.target != self.scope.target {
            let value = scope.target.clone();
            self.target.update(cx, |p, cx| p.set_value(value, window, cx));
        }
        // 范围没变也重读一次：跳过来就是想看现在的改动
        if !self.change_scope(scope, cx) {
            self.reload(cx);
        }
    }

    fn set_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.change_scope(Scope { kind, ..self.scope.clone() }, cx);
    }

    /// 当前范围、当前工作树的文件记忆在哪一格
    fn slot(&self) -> String {
        store::slot(self.scope.kind, &self.worktree)
    }

    fn set_target(&mut self, value: String, cx: &mut Context<Self>) {
        let value = value.trim().to_owned();
        if value.is_empty() || value == self.scope.target {
            return;
        }
        {
            let mut s = self.store.lock().unwrap();
            s.data.target = value.clone();
            let _ = s.save();
        }
        self.change_scope(Scope { target: value, ..self.scope.clone() }, cx);
    }

    /// 换范围：改动的两端变了就停掉正在跑的一轮（它的文件和全局深度审查属于旧范围）再重读，返回 true；工作区范围换目标分支不影响
    fn change_scope(&mut self, scope: Scope, cx: &mut Context<Self>) -> bool {
        let same_range = scope == self.scope || (scope.kind == Kind::Worktree && self.scope.kind == Kind::Worktree);
        self.scope = scope;
        if !same_range {
            self.stop(cx);
            self.reload(cx);
        }
        !same_range
    }

    /// 重新读范围里的改动；读到之前旧内容留着
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.request += 1;
        let request = self.request;
        self.loading = true;
        let (session, scope, untracked) = (self.session.clone(), self.scope.clone(), prefs(cx).untracked);
        git::bg(
            cx,
            move || -> engine::Result<(Resolved, Vec<ScopeFile>)> {
                let r = scope::resolve(&session.repo, &scope)?;
                let files = scope::files(&session.repo, &r, untracked)?;
                Ok((r, files))
            },
            move |this, result, cx| {
                if request != this.request {
                    return;
                }
                this.loading = false;
                match result {
                    // 后台刷新多数时候什么都没变：不重排 diff。选中的文件没有块（二进制、太大）时内容变了也看不出来，照样重读
                    Ok((r, files)) if this.error.is_empty() && this.diff_error.is_empty() && this.resolved.as_ref() == Some(&r) && this.files == files && this.selected.as_ref().and_then(|p| this.file(p)).is_some_and(|f| !f.blocks.is_empty()) => {}
                    Ok((r, files)) => {
                        let changed = this.resolved.as_ref() != Some(&r);
                        this.resolved = Some(r);
                        this.files = files;
                        this.error.clear();
                        if this.selected.as_ref().is_some_and(|s| !this.files.iter().any(|f| &f.path == s)) {
                            this.selected = None;
                        }
                        if this.selected.is_none() {
                            // 和文件树看到的顺序一致：树形时文件夹在前
                            this.selected = if diff_view::prefs(cx).tree {
                                tree_rows(&this.files, |f| &f.path, &HashSet::new()).into_iter().find_map(|r| r.item.map(|f| f.path))
                            } else {
                                this.files.first().map(|f| f.path.clone())
                            };
                        }
                        if changed {
                            this.outcomes.clear();
                            this.load_review();
                        }
                        this.load_diff(cx);
                    }
                    Err(e) => {
                        this.error = e;
                        this.resolved = None;
                        this.files.clear();
                        this.selected = None;
                        this.diff.update(cx, |d, cx| d.clear(cx));
                    }
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    /// 这个范围最近一次全量记录留下的全局深度审查（旧格式的记录是要点）
    fn load_review(&mut self) {
        self.review_error.clear();
        let s = self.store.lock().unwrap();
        let whole = self.resolved.as_ref().and_then(|r| s.whole(&self.slot(), &r.left, r.right.as_deref()));
        self.review = whole.and_then(|e| e.review.clone());
        self.legacy_top = whole.filter(|e| e.review.is_none()).map(|e| e.top.clone()).unwrap_or_default();
    }

    fn file(&self, path: &str) -> Option<&ScopeFile> {
        self.files.iter().find(|f| f.path == path)
    }

    /// 设置里的忽略规则（编好的）和「忽略匹配文件」开着没有
    fn rules(&mut self, cx: &App) -> (Ignore, bool) {
        let p = prefs(cx);
        if self.compiled.0 != p.ignore {
            self.compiled = (p.ignore.clone(), Ignore::new(&p.ignore));
        }
        (self.compiled.1.clone(), p.skip_ignored)
    }

    /// 生效的忽略规则：开关关着时谁都不命中
    fn ignore(&mut self, cx: &App) -> Ignore {
        match self.rules(cx) {
            (rules, true) => rules,
            _ => Ignore::default(),
        }
    }

    fn select(&mut self, path: String, cx: &mut Context<Self>) {
        if self.selected.as_deref() != Some(&path) {
            self.selected = Some(path);
            self.active = None;
            self.show_last = false;
            self.load_diff(cx);
        }
        if matches!(self.tab, Tab::History | Tab::Entry(_)) {
            self.tab = Tab::File;
        }
        cx.notify();
    }

    fn load_diff(&mut self, cx: &mut Context<Self>) {
        self.diff_request += 1;
        let request = self.diff_request;
        self.diff_error.clear();
        let (Some(r), Some(f)) = (self.resolved.clone(), self.selected.as_ref().and_then(|p| self.file(p)).cloned()) else {
            self.diff.update(cx, |d, cx| d.clear(cx));
            return;
        };
        let opts = diff_view::options(cx);
        let session = self.session.clone();
        let pager: Pager = {
            let (session, r, f) = (session.clone(), r.clone(), f.clone());
            Rc::new(move |skip| {
                let (session, r, f) = (session.clone(), r.clone(), f.clone());
                Box::new(move || scope::page(&session.repo, &r, &f.path, f.old_path.as_deref(), f.untracked, skip, opts))
            })
        };
        let path = f.path.clone();
        git::bg(
            cx,
            move || scope::display(&session.repo, &r, &f.path, f.old_path.as_deref(), f.untracked, opts),
            move |this, result, cx| {
                if request != this.diff_request {
                    return;
                }
                match result {
                    Ok(d) => {
                        this.diff.update(cx, |v, cx| v.set(Some(d), &path, Mode::Readonly, Some(pager), None, None, cx));
                        if let Some((old, new)) = this.pending_reveal.take() {
                            this.diff.update(cx, |v, cx| v.reveal(old, new, cx));
                        }
                    }
                    Err(e) => this.diff_error = error_text(cx, &e),
                }
                cx.notify();
            },
        )
        .detach();
    }

    /// 点评注卡片或发现的位置：切到那个文件，diff 滚到那一块
    fn reveal(&mut self, path: String, block: &Block, cx: &mut Context<Self>) {
        self.active = Some(block.fingerprint.clone());
        let at = block.first_change();
        if self.selected.as_deref() == Some(&path) {
            self.diff.update(cx, |v, cx| v.reveal(at.0, at.1, cx));
        } else {
            self.pending_reveal = Some(at);
            self.select(path, cx);
        }
        cx.notify();
    }

    fn state(&self, f: &ScopeFile, s: &Store) -> FileState {
        if let Some(run) = &self.run {
            if run.current.as_deref() == Some(&f.path) {
                return FileState::Running;
            }
            if run.queue.contains(&f.path) {
                return FileState::Queued;
            }
        }
        if f.binary || f.too_large || f.blocks.is_empty() {
            return FileState::Skip;
        }
        let done: Vec<&Analysis> = f.blocks.iter().filter_map(|b| s.analysis(&b.fingerprint)).collect();
        if done.is_empty() {
            return FileState::New;
        }
        if f.blocks.iter().any(|b| s.mark(&b.fingerprint).status == MarkStatus::Recheck) {
            return FileState::Recheck;
        }
        if done.len() < f.blocks.len() {
            return FileState::Partial(done.len(), f.blocks.len());
        }
        FileState::Done(done.iter().filter_map(|a| a.risk()).min())
    }

    // ---------- 分析 ----------

    /// 单文件分析：没在跑就开一轮；在跑就把它插到队首
    fn analyze_file(&mut self, path: String, force: bool, cx: &mut Context<Self>) {
        if let Some(run) = &mut self.run {
            let queued = run.queue.iter().position(|p| *p == path).and_then(|i| run.queue.remove(i));
            if run.current.as_deref() != Some(&path) {
                run.queue.push_front(path.clone());
                if queued.is_none() {
                    run.total += 1;
                }
            }
            if force {
                run.forced.insert(path);
            }
            return cx.notify();
        }
        let forced = if force { HashSet::from([path.clone()]) } else { HashSet::new() };
        self.start(VecDeque::from([path]), false, forced, cx);
    }

    /// 全量分析：全部块都命中缓存的文件、命中忽略规则的文件不进队列，正在看的文件排第一
    fn analyze_all(&mut self, force: bool, cx: &mut Context<Self>) {
        let ignore = self.ignore(cx);
        // 没有要跑的文件时按钮是停用的；这里再挡一次，不为空范围白发规范摘要的请求
        if self.run.is_some() || !any_to_analyze(&self.files, &ignore) {
            return;
        }
        let s = self.store.lock().unwrap();
        let mut queue: VecDeque<String> = self.files.iter().filter(|f| !f.blocks.is_empty() && !ignore.matches(&f.path) && (force || f.blocks.iter().any(|b| s.analysis(&b.fingerprint).is_none()))).map(|f| f.path.clone()).collect();
        drop(s);
        if let Some(sel) = &self.selected {
            if let Some(i) = queue.iter().position(|p| p == sel) {
                let p = queue.remove(i).unwrap();
                queue.push_front(p);
            }
        }
        let forced = if force { queue.iter().cloned().collect() } else { HashSet::new() };
        self.tab = Tab::Review;
        self.start(queue, true, forced, cx);
    }

    /// 仅重跑全局审查：不分析文件，拿范围里已分析的块（被忽略的文件除外）重新做全局深度审查，记一条全量历史
    fn review_again(&mut self, cx: &mut Context<Self>) {
        let ignore = self.ignore(cx);
        if self.run.is_some() || !any_analyzed(&self.files, &ignore, &self.store.lock().unwrap()) {
            return;
        }
        self.tab = Tab::Review;
        self.start(VecDeque::new(), true, HashSet::new(), cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = &self.run {
            run.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn start(&mut self, queue: VecDeque<String>, whole: bool, forced: HashSet<String>, cx: &mut Context<Self>) {
        let Some(r) = self.resolved.clone() else { return };
        self.message.clear();
        if whole {
            self.review_error.clear();
        }
        let p = prefs(cx);
        let key = p.backend.credential().and_then(crate::credential::load).unwrap_or_default();
        self.idle = None;
        let client = match &self.client {
            Some((c, cfg, k)) if *cfg == p.backend && *k == key => c.clone(),
            _ => {
                let c = Arc::new(Mutex::new(Client::new(p.backend.clone(), key.clone(), self.session.repo.path.clone())));
                self.client = Some((c.clone(), p.backend.clone(), key));
                c
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let (store, lang, root) = (self.store.clone(), lang(cx), self.session.repo.path.clone());
        let background = store.lock().unwrap().data.background.clone();
        let slot = self.slot();
        let entry = Entry { at: now(), whole, scope: self.scope.clone(), slot: slot.clone(), left: r.left.clone(), right: r.right.clone(), background: background.clone(), ..Default::default() };
        let total = queue.len();
        let ignore = self.ignore(cx);
        let task = cx.spawn({
            let (client, cancel) = (client.clone(), cancel.clone());
            async move |this, cx| {
                // 先拿仓库规范摘要：之后每个文件的请求都带上它
                let conv = cx.background_spawn({
                    let (store, client, cancel) = (store.clone(), client.clone(), cancel.clone());
                    async move { conventions(root, store, client, cancel, lang) }
                });
                let conv = conv.await;
                // 单个文件超时、400/413、agy 这一次出错只记在它身上；连着两个文件这样，或后端本身用不了，整轮才停。
                // 规范摘要没取到也算一次：后端卡住时不用再白等两个文件
                let mut failures = Failures::default();
                let conventions_text = match conv {
                    Ok(text) => text,
                    Err(e) if failure(&e) == Failure::Stop => {
                        let _ = this.update(cx, |this, cx| this.finish(Some(e), cx));
                        return;
                    }
                    Err(e) => {
                        failures.stop(Some(&e));
                        let _ = this.update(cx, |this, cx| this.message = (ai(cx).conventions_failed)(&error_text(cx, &e)));
                        String::new()
                    }
                };
                loop {
                    let Ok(next) = this.update(cx, |this, cx| this.next_job(cx)) else { return };
                    let Some((file, force)) = next else { break };
                    let job = Job { file, slot: slot.clone(), force, lang, background: background.clone(), conventions: conventions_text.clone(), store: store.clone(), client: client.clone(), cancel: cancel.clone() };
                    let outcome = cx.background_spawn(async move { work(job) }).await;
                    let err = outcome.error.clone();
                    let stop = failures.stop(err.as_deref());
                    let Ok(()) = this.update(cx, |this, cx| this.finished_file(outcome, cx)) else { return };
                    if stop {
                        let _ = this.update(cx, |this, cx| this.finish(err, cx));
                        return;
                    }
                }
                let Ok(input) = this.update(cx, |this, cx| this.review_input(background, conventions_text, cx)) else { return };
                if let Some(input) = input {
                    let review = cx.background_spawn({
                        let (client, cancel) = (client.clone(), cancel.clone());
                        async move { deep_review(input, client, cancel, lang) }
                    });
                    let review = review.await;
                    let _ = this.update(cx, |this, _| {
                        let Some(run) = this.run.as_mut() else { return };
                        // 审查期间范围变了（提交、切分支）：结果只进这一轮的历史，不盖掉新范围的
                        let shown = this.resolved.as_ref() == Some(&run.resolved);
                        match review {
                            Ok(review) => {
                                if shown {
                                    this.review = review.clone();
                                    this.legacy_top.clear();
                                }
                                run.review = review;
                            }
                            Err(e) if shown && e != "PR_AI_CANCELLED" => this.review_error = e,
                            Err(_) => {}
                        }
                    });
                }
                let _ = this.update(cx, |this, cx| this.finish(None, cx));
            }
        });
        self.run = Some(Run { queue, current: None, whole, forced, done: 0, total, failed: 0, phase: Phase::Conventions, cancel, resolved: r, ignore, entry, review: None, _task: task });
        cx.notify();
    }

    /// 下一个要分析的文件：正在看的文件在队列里就先分析它
    fn next_job(&mut self, cx: &mut Context<Self>) -> Option<(ScopeFile, bool)> {
        let run = self.run.as_mut()?;
        run.phase = Phase::Files;
        run.current = None;
        if run.cancel.load(Ordering::Relaxed) {
            return None;
        }
        loop {
            let pick = self.selected.as_ref().and_then(|s| run.queue.iter().position(|p| p == s)).unwrap_or(0);
            let path = run.queue.remove(pick)?;
            // 刷新后文件可能已经不在范围里了
            let Some(file) = self.files.iter().find(|f| f.path == path).cloned() else {
                run.done += 1;
                continue;
            };
            run.current = Some(path.clone());
            let force = run.forced.contains(&path);
            cx.notify();
            return Some((file, force));
        }
    }

    fn finished_file(&mut self, o: Outcome, cx: &mut Context<Self>) {
        let Some(run) = self.run.as_mut() else { return };
        run.current = None;
        run.done += 1;
        let (path, blocks) = (o.path.clone(), o.blocks.clone());
        if o.failure().is_some() {
            run.failed += 1;
        }
        if o.error.is_none() {
            // 全量分析中途单独点了一个被忽略的文件：记成单文件历史，不进这一轮的全量快照
            if run.whole && !run.ignore.matches(&path) {
                run.entry.files.push(EntryFile { path: path.clone(), blocks });
                run.entry.reused += o.reused;
                run.entry.updated += o.updated;
                run.entry.fresh += o.fresh;
            } else {
                let entry = Entry { at: o.at, whole: false, files: vec![EntryFile { path: path.clone(), blocks }], reused: o.reused, updated: o.updated, fresh: o.fresh, ..run.entry.clone() };
                let mut s = self.store.lock().unwrap();
                s.record(entry);
                let _ = s.save();
            }
        }
        self.outcomes.insert(path, o);
        cx.notify();
    }

    /// 全量分析（或仅重跑全局审查）跑完、没被停下、范围也没变：范围里所有已分析的块（被忽略的文件除外）连同全文概览拿去做全局深度审查，
    /// 有改动块却一块都没分析的文件只列路径；否则返回 None
    fn review_input(&mut self, background: String, conventions: String, cx: &mut Context<Self>) -> Option<ReviewInput> {
        let run = self.run.as_mut()?;
        if !run.whole || run.cancel.load(Ordering::Relaxed) || self.resolved.as_ref() != Some(&run.resolved) {
            return None;
        }
        run.phase = Phase::Review;
        let ignore = run.ignore.clone();
        cx.notify();
        let s = self.store.lock().unwrap();
        let (mut files, mut pending) = (Vec::new(), Vec::new());
        for f in self.files.iter().filter(|f| !f.blocks.is_empty() && !ignore.matches(&f.path)) {
            let blocks: Vec<(Block, Analysis)> = f.blocks.iter().filter_map(|b| s.analysis(&b.fingerprint).map(|a| (b.clone(), a.clone()))).collect();
            if blocks.is_empty() {
                pending.push(f.path.clone());
                continue;
            }
            let summary = s.summary(f.blocks.iter().map(|b| &b.fingerprint)).unwrap_or_default().to_owned();
            files.push(ReviewFile { path: f.path.clone(), status: f.status, old_path: f.old_path.clone(), summary, blocks });
        }
        Some(ReviewInput { files, pending, background, conventions })
    }

    /// 一轮结束（跑完、被停下或后端出错）：全量分析记一条历史，范围里没跑到的全命中文件也算进去（被忽略的除外）
    fn finish(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        let Some(mut run) = self.run.take() else { return };
        // 空闲 10 分钟后放掉连接，agy 进程跟着退出
        self.idle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(600)).await;
            let _ = this.update(cx, |this, _| this.client = None);
        }));
        let cancelled = run.cancel.load(Ordering::Relaxed);
        if let Some(e) = &error {
            // 连着两个文件没成才停的，说清楚为什么停；后端用不了的直接报原因
            let text = error_text(cx, e);
            self.message = if failure(e) == Failure::File { (ai(cx).stopped_after)(MAX_FILE_FAILURES, &text) } else { text };
        } else if cancelled {
            self.message = error_text(cx, "PR_AI_CANCELLED");
        } else if run.failed > 0 {
            self.message = (ai(cx).failed_files)(run.failed);
        }
        if run.whole {
            let mut entry = std::mem::take(&mut run.entry);
            let s = &mut *self.store.lock().unwrap();
            if self.resolved.as_ref() == Some(&run.resolved) {
                let listed: HashSet<String> = entry.files.iter().map(|f| f.path.clone()).collect();
                for f in &self.files {
                    if !listed.contains(&f.path) && !run.ignore.matches(&f.path) && !f.blocks.is_empty() && f.blocks.iter().all(|b| s.analysis(&b.fingerprint).is_some()) {
                        entry.reused += f.blocks.len();
                        entry.files.push(EntryFile { path: f.path.clone(), blocks: f.blocks.iter().map(|b| b.fingerprint.clone()).collect() });
                    }
                }
            }
            entry.review = run.review.take();
            if worth_recording(&entry) {
                entry.at = now();
                s.record(entry);
                let _ = s.save();
            }
        }
        // 全局深度审查时又点了「单文件分析」：这一轮收完接着分析它们
        let pending = std::mem::take(&mut run.queue);
        if error.is_none() && !cancelled && !pending.is_empty() {
            let forced = pending.iter().filter(|p| run.forced.contains(*p)).cloned().collect();
            // 开新一轮会清掉提示：这一轮「几个文件没成」的提示留着
            let message = std::mem::take(&mut self.message);
            self.start(pending, false, forced, cx);
            self.message = message;
        }
        cx.notify();
    }

    // ---------- 标记、背景、导出、设置 ----------

    fn scope_label(&self, cx: &App) -> String {
        let a = ai(cx);
        match self.scope.kind {
            Kind::Worktree => a.scopes[0].to_owned(),
            k => format!("{} · {}{}", a.scopes[if k == Kind::Branch { 1 } else { 2 }], self.scope.target, if self.scope.merge_base { format!(" ({})", a.merge_base) } else { String::new() }),
        }
    }

    fn set_mark(&mut self, fingerprint: String, status: MarkStatus, cx: &mut Context<Self>) {
        let was = {
            let mut s = self.store.lock().unwrap();
            let old = s.mark(&fingerprint);
            s.set_mark(&fingerprint, status, old.note);
            let _ = s.save();
            old.status
        };
        // 加上或去掉「需 AI 复核」都重写复核文件，外部工具不会接着修已经撤下的块
        if status == MarkStatus::Recheck || was == MarkStatus::Recheck {
            self.export(false, cx);
        }
        cx.notify();
    }

    /// 写 .ai-review/current.md；`announce` 时在页面上提示写到了哪里
    fn export(&mut self, announce: bool, cx: &mut Context<Self>) {
        let text = export::render(&self.store.lock().unwrap(), &self.files, &self.scope_label(cx), self.review.as_ref(), lang(cx));
        let session = self.session.clone();
        git::bg(cx, move || export::write(&session.repo, &text), move |this, r, cx| {
            match r {
                Ok(_) if announce => this.message = ai(cx).exported.to_owned(),
                Ok(_) => {}
                Err(e) => this.message = error_text(cx, &e),
            }
            cx.notify();
        })
        .detach();
    }

    fn note_input(&mut self, fingerprint: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(i) = self.notes.get(fingerprint) {
            return i.clone();
        }
        let value = self.store.lock().unwrap().mark(fingerprint).note;
        let placeholder = ai(cx).note;
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(placeholder);
            s.set_value(value, window, cx);
            s
        });
        let fp = fingerprint.to_owned();
        self._note_subs.push(cx.subscribe(&input, move |this, input, e: &InputEvent, cx| match e {
            InputEvent::Change => {
                let note = input.read(cx).value().to_string();
                let mut s = this.store.lock().unwrap();
                let status = s.mark(&fp).status;
                s.set_mark(&fp, status, note);
            }
            InputEvent::Blur | InputEvent::PressEnter { .. } => {
                let _ = this.store.lock().unwrap().save();
                this.export(false, cx);
            }
            _ => {}
        }));
        self.notes.insert(fingerprint.to_owned(), input.clone());
        input
    }

    fn edit_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let a = ai(cx);
        let value = self.store.lock().unwrap().data.background.clone();
        let spec = crate::dialog::Spec::new(a.background).message(a.background_tip).field(crate::dialog::Field::textarea("background", a.background_hint).value(value).optional());
        let Some(repo) = self.repo.upgrade() else { return };
        let rx = repo.update(cx, |r, cx| r.ask(spec, window, cx));
        let store = self.store.clone();
        cx.spawn(async move |_, _| {
            if let Ok(Some(v)) = rx.await {
                let mut s = store.lock().unwrap();
                s.data.background = v.text("background").trim().to_owned();
                let _ = s.save();
            }
        })
        .detach();
    }

    fn edit_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::dialog::{Field, Spec};
        let a = ai(cx);
        let p = prefs(cx);
        let b = &p.backend;
        let options = Provider::ALL.iter().zip(a.providers).map(|(p, label)| (p.key().to_owned(), label.to_owned())).collect();
        let spec = Spec::new(a.settings_title)
            .field(Field::select("provider", a.provider, options).value(b.provider.key()))
            .field(Field::text("model", a.model).value(b.model.clone()).optional())
            .field(Field::text("base", a.base_url).value(b.base_url.clone()).optional())
            .field(Field::text("key", a.key).masked().optional())
            .field(Field::text("agy", a.agy_command).value(b.agy.clone()).optional())
            .field(Field::text("timeout", a.timeout).value(b.timeout.to_string()).pattern(|s| s.trim().parse::<u64>().is_ok_and(|n| (30..=1800).contains(&n))))
            .field(Field::checkbox("untracked", a.untracked, p.untracked))
            .field(Field::textarea("ignore", a.ignore_rules).value(p.ignore.join("\n")).optional().pattern(|s| ignore::parse(s).is_ok()))
            .preview(ignore_error);
        let Some(repo) = self.repo.upgrade() else { return };
        let rx = repo.update(cx, |r, cx| r.ask(spec, window, cx));
        cx.spawn(async move |this, cx| {
            let Ok(Some(v)) = rx.await else { return };
            let _ = this.update(cx, |this, cx| {
                let picked = v.text("provider");
                let provider = Provider::ALL.into_iter().find(|p| p.key() == picked).unwrap_or_default();
                let timeout = v.text("timeout").trim().parse().unwrap_or(Config::default().timeout);
                let backend = Config { provider, model: v.text("model").trim().to_owned(), base_url: v.text("base").trim().to_owned(), agy: v.text("agy").trim().to_owned(), timeout };
                let key = v.text("key");
                let mut note = None;
                if let (Some(name), false) = (backend.credential(), key.trim().is_empty()) {
                    note = Some(crate::credential::save(name, key.trim()).err().unwrap_or_else(|| ai(cx).key_saved.to_owned()));
                }
                let untracked = v.bool("untracked");
                let old = prefs(cx);
                let reload = untracked != old.untracked;
                // 对话框不让带着写错的规则确认，这里一定解析得了
                let ignore = ignore::parse(&v.text("ignore")).unwrap_or_default();
                let skip_ignored = skip_after_save(&old, &ignore);
                prefs_store::set(cx, "aiReview", Prefs { backend, untracked, ignore, skip_ignored });
                this.message = note.unwrap_or_default();
                if reload {
                    this.reload(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- 界面 ----------

    fn render_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let a = ai(cx);
        let kind = self.scope.kind;
        let running = self.run.is_some();
        let kinds = [Kind::Worktree, Kind::Branch, Kind::BranchWorktree];
        let mut seg = div().flex().flex_none().items_center().gap(px(2.));
        for (i, k) in kinds.into_iter().enumerate() {
            seg = seg.child(btn(("ai-scope", i)).small().text(a.scopes[i]).on(kind == k).tip(a.scope_tips[i]).on_click(cx.listener(move |this, _, _, cx| this.set_kind(k, cx))));
        }
        let mut bar = div().flex().flex_none().flex_wrap().items_center().gap(px(8.)).px(px(12.)).py(px(6.)).bg(p.surface).border_b_1().border_color(p.border).child(seg);
        if kind != Kind::Worktree {
            bar = bar
                .child(div().flex_none().text_size(FS_SM).text_color(p.muted).child(a.target))
                .child(div().w(px(240.)).flex_none().text_size(FS_SM).child(self.target.clone()))
                .child(
                    div().id("ai-merge-base").flex_none().text_size(FS_SM).tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(a.merge_base_tip).build(window, cx)).child(Checkbox::new("ai-merge-base-box").checked(self.scope.merge_base).label(a.merge_base).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.change_scope(Scope { merge_base: *v, ..this.scope.clone() }, cx);
                    }))),
                );
        }
        let tool = |id: &'static str, icn: Icon, tip: &'static str, on: bool| btn(id).small().quiet().icon_size(icn, px(14.)).on(on).tip(tip);
        bar.child(div().flex_1())
            .child(btn("ai-background").small().text(a.background).tip(a.background_tip).on_click(cx.listener(|this, _, window, cx| this.edit_background(window, cx))))
            .child(btn("ai-history").small().text(a.history).on(matches!(self.tab, Tab::History | Tab::Entry(_))).on_click(cx.listener(|this, _, _, cx| {
                this.tab = if matches!(this.tab, Tab::History | Tab::Entry(_)) { Tab::File } else { Tab::History };
                this.show_panel = true;
                cx.notify();
            })))
            .child(btn("ai-export").small().text(a.export).tip(a.export_tip).disabled(self.files.is_empty()).on_click(cx.listener(|this, _, _, cx| this.export(true, cx))))
            .child(btn("ai-settings").small().text(a.settings).disabled(running).on_click(cx.listener(|this, _, window, cx| this.edit_settings(window, cx))))
            .child(sep(cx))
            .child(tool("ai-toggle-files", Icon::Tree, a.toggle_files, self.show_files).on_click(cx.listener(|this, _, _, cx| {
                this.show_files = !this.show_files;
                cx.notify();
            })))
            .child(tool("ai-toggle-panel", Icon::Sparkle, a.toggle_panel, self.show_panel).on_click(cx.listener(|this, _, _, cx| {
                this.show_panel = !this.show_panel;
                cx.notify();
            })))
            .child(tool("ai-refresh", Icon::Fetch, a.refresh, false).disabled(self.loading).on_click(cx.listener(|this, _, _, cx| this.reload(cx))))
    }

    fn file_row(&mut self, f: &FileItem, depth: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx).clone();
        let a = ai(cx);
        let selected = self.selected.as_deref() == Some(&f.path);
        let name = if depth.is_some() { f.path.rsplit('/').next().unwrap_or(&f.path).to_owned() } else { f.path.clone() };
        let status_color = match f.status {
            'A' | '?' => p.diff_added,
            'D' => p.diff_deleted,
            'R' | 'C' => p.accent,
            _ => p.orange,
        };
        // 没分析过的被忽略文件标「已忽略」，标记是一道短横；分析过的照常显示风险 / 复核标记，只是文件名变灰
        let ignored_mark = f.ignored && shows_ignored(&f.state, f.error.is_some());
        let (mark, label, tip): (gpui::Div, String, String) = match f.state.clone() {
            _ if ignored_mark => (div().flex_none().w(px(8.)).h(px(2.)).bg(p.muted), a.state_ignored.into(), a.state_ignored_tip.into()),
            FileState::Skip => (dot(p.muted, true), a.state_skip.into(), String::new()),
            // 强制重审没成的文件也标出来：旧评注还在，但这次没更新上
            FileState::New | FileState::Partial(..) | FileState::Done(_) | FileState::Recheck if f.error.is_some() => (dot(p.red, true), a.state_failed.into(), f.error.as_deref().map(|e| error_text(cx, e)).unwrap_or_default()),
            FileState::New => (dot(p.muted, true), a.state_new.into(), String::new()),
            FileState::Partial(d, n) => (dot(p.muted, true), a.state_new.into(), (a.state_partial)(d, n)),
            FileState::Running => (dot(p.text, false), a.state_running.into(), String::new()),
            FileState::Queued => (dot(p.text, true), a.state_queued.into(), String::new()),
            FileState::Recheck => (dot(p.accent, false).rounded(px(0.)), a.state_recheck.into(), a.recheck.into()),
            FileState::Done(r) => (dot(risk_color(&p, r), false).rounded(px(4.)), r.map_or(a.no_risk.into(), |r| a.levels_short[r.index()].into()), r.map_or(a.no_risk.into(), |r| a.levels[r.index()].into())),
        };
        let path = f.path.clone();
        let tip: SharedString = if tip.is_empty() { f.path.clone().into() } else { format!("{} · {tip}", f.path).into() };
        div()
            .id(SharedString::from(format!("ai-file-{}", f.path)))
            .flex()
            .items_center()
            .gap(px(8.))
            .w_full()
            .h(px(24.))
            .pl(depth.map_or(px(12.), |d| indent(d) - px(8.)))
            .pr(px(14.))
            .text_size(FS_SM)
            .when(selected, |s| s.bg(p.selection))
            .when(!selected, |s| s.hover(|s| s.bg(p.hover)))
            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.select(path.clone(), cx)))
            .child(div().flex_none().w(px(12.)).font_family(MONO).font_weight(FontWeight::SEMIBOLD).text_color(if f.ignored { p.muted } else { status_color }).child(if f.untracked { "U".to_owned() } else { f.status.to_string() }))
            .child(div().flex_none().when(f.ignored, |d| d.opacity(0.5)).child(file_icon(&f.path, px(14.), cx)))
            .child(div().flex_1().min_w_0().truncate().font_family(MONO).when(f.ignored, |d| d.text_color(p.muted)).child(name))
            .child(div().flex().flex_none().items_center().gap(px(4.)).text_color(p.muted).child(mark).child(label))
            .into_any_element()
    }

    fn render_files(&mut self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx).clone();
        let t = t(cx);
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let (rules, skip) = self.rules(cx);
        let files: Vec<FileItem> = {
            let s = self.store.lock().unwrap();
            self.files.iter().filter(|f| query.is_empty() || f.path.to_lowercase().contains(&query)).map(|f| FileItem { path: f.path.clone(), status: f.status, untracked: f.untracked, state: self.state(f, &s), ignored: skip && rules.matches(&f.path), error: self.outcomes.get(&f.path).and_then(|o| o.failure()).map(str::to_owned) }).collect()
        };
        let me = cx.entity().downgrade();
        let fold = move |open: bool, cx: &mut App| {
            let _ = me.update(cx, |this, cx| {
                this.closed = if open { HashSet::new() } else { tree_rows(&this.files, |f| &f.path, &HashSet::new()).into_iter().filter(|r| r.item.is_none()).map(|r| r.key).collect() };
                cx.notify();
            });
        };
        let tree = diff_view::prefs(cx).tree;
        let rows: Rc<Vec<TreeRow<FileItem>>> = Rc::new(if tree {
            tree_rows(&files, |f| &f.path, &self.closed)
        } else {
            files.into_iter().map(|f| TreeRow { key: f.path.clone(), depth: 0, name: String::new(), item: Some(f), items: Vec::new(), open: false }).collect()
        });
        let list = uniform_list(
            "ai-files",
            rows.len(),
            cx.processor(move |this: &mut AiReview, range: Range<usize>, _window: &mut Window, cx: &mut Context<AiReview>| {
                range
                    .map(|ix| {
                        let row = &rows[ix];
                        match &row.item {
                            Some(f) => this.file_row(f, tree.then_some(row.depth), cx),
                            None => {
                                let key = row.key.clone();
                                folder_row(format!("ai-folder-{}", row.key).into(), &row.key, &row.name, row.items.len(), row.open, row.depth, true, cx)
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
        let a = ai(cx);
        let head = if self.loading && self.files.is_empty() {
            a.loading.to_owned()
        } else if !self.error.is_empty() {
            String::new()
        } else if self.files.is_empty() {
            a.no_changes.to_owned()
        } else {
            (t.files)(self.files.len())
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .min_w_0()
            .py(px(8.))
            .bg(p.surface)
            .child(div().mx(px(12.)).mb(px(4.)).text_size(FS_SM).text_color(p.muted).child(head))
            .when(!self.error.is_empty(), |s| s.child(div().mx(px(12.)).mb(px(4.)).text_size(FS_SM).text_color(p.red).child(error_text(cx, &self.error))))
            .child(self.ignore_toggle(&rules, skip, cx))
            .child(file_list_bar(&self.filter, fold, cx))
            .child(div().relative().flex_1().min_h_0().child(list).vertical_scrollbar(&self.scroll))
            .into_any_element()
    }

    /// 文件树上方「忽略匹配文件」的勾选框和命中几个：没填规则时停用，分析进行中不让切换（和「AI 设置」一样）
    fn ignore_toggle(&mut self, rules: &Ignore, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx).clone();
        let a = ai(cx);
        let empty = rules.is_empty();
        let bad = rules.bad();
        let hits = self.files.iter().filter(|f| rules.matches(&f.path)).count();
        // 规则全写错（手改 settings.json）时开关也停用：下面的红字说要去改规则，不提示「先填写」
        let tip = if empty && bad == 0 { a.ignore_no_rules } else { a.ignore_toggle_tip };
        let toggle = div()
            .id("ai-ignore")
            .flex()
            .items_center()
            .gap(px(8.))
            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
            .child(Checkbox::new("ai-ignore-box").checked(on && !empty).disabled(empty || self.run.is_some()).label(a.ignore_toggle).on_click(cx.listener(|_, v: &bool, _, cx| {
                let p = Prefs { skip_ignored: *v, ..prefs(cx) };
                prefs_store::set(cx, "aiReview", p);
                cx.notify();
            })))
            .when(!empty, |d| d.child(div().text_color(p.muted).child(if on { (a.ignore_count)(hits) } else { (a.ignore_matched)(hits) })));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.))
            .mx(px(12.))
            .mb(px(4.))
            .text_size(FS_SM)
            .child(toggle)
            .when(bad > 0, |d| d.child(div().text_color(p.red).child((a.ignore_invalid)(bad))))
            .into_any_element()
    }

    /// 一块的评注。`live`：当前范围里的块，可以标记、定位；历史里的只读
    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, n: usize, path: &str, block: &Block, analysis: Option<&Analysis>, live: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx).clone();
        let a = ai(cx);
        let fp = block.fingerprint.clone();
        let mark = self.store.lock().unwrap().mark(&fp);
        let active = live && self.active.as_deref() == Some(&fp);
        let risk = analysis.and_then(|x| x.risk());
        let mut head = div().flex().flex_wrap().items_center().gap(px(8.)).text_size(FS_SM).text_color(p.muted);
        if analysis.is_some() {
            head = head.child(div().flex().items_center().gap(px(4.)).child(dot(risk_color(&p, risk), false).rounded(px(4.))).child(div().text_color(p.text).child(risk.map_or(a.no_risk, |r| a.levels[r.index()]))));
        }
        head = head.child(div().font_family(MONO).child((a.block)(n, &block.range())));
        if !live {
            head = head.child(div().min_w_0().truncate().font_family(MONO).child(path.to_owned()));
        }
        head = head.child(div().flex_1());
        if live && analysis.is_some() {
            let (f1, f2) = (fp.clone(), fp.clone());
            let reviewed = mark.status == MarkStatus::Reviewed;
            let recheck = mark.status == MarkStatus::Recheck;
            head = head
                .child(Checkbox::new(SharedString::from(format!("ai-reviewed-{fp}"))).checked(reviewed).label(a.reviewed).on_click(cx.listener(move |this, v: &bool, _, cx| this.set_mark(f1.clone(), if *v { MarkStatus::Reviewed } else { MarkStatus::None }, cx))))
                .child(Checkbox::new(SharedString::from(format!("ai-recheck-{fp}"))).checked(recheck).label(a.recheck).on_click(cx.listener(move |this, v: &bool, _, cx| this.set_mark(f2.clone(), if *v { MarkStatus::Recheck } else { MarkStatus::None }, cx))));
        }
        let mut body = div().flex().flex_col().gap(px(8.)).min_w_0();
        let section = |title: &str| div().mt(px(4.)).text_size(FS_SM).font_weight(FontWeight::BOLD).text_color(p.muted).child(title.to_owned());
        let prose = |text: String| div().min_w_0().font_family(PROSE).text_size(FS_MD).line_height(relative(LH_BODY)).child(text);
        match analysis {
            None => body = body.child(div().text_size(FS_SM).text_color(p.muted).child(a.block_missing)),
            Some(x) => {
                body = body.child(div().min_w_0().font_family(DISPLAY).text_size(FS_MD).font_weight(FontWeight::SEMIBOLD).child(x.title.clone()));
                if !x.before.is_empty() {
                    let title = if x.basis == "background" { a.before_background } else { a.before };
                    body = body.child(section(title)).child(prose(x.before.clone()));
                }
                if !x.why.is_empty() {
                    body = body.child(section(a.why)).children(x.why.iter().map(|w| div().flex().gap(px(8.)).child(div().flex_none().text_color(p.muted).child("·")).child(prose(w.clone()).flex_1())));
                }
                if !x.details.is_empty() {
                    body = body.child(section(a.details)).children(x.details.iter().map(|d| {
                        let mut line = div().flex().flex_col().gap(px(2.)).min_w_0().pl(px(8.)).border_l_1().border_color(p.border);
                        let mut top = div().flex().flex_wrap().gap(px(8.)).text_size(FS_SM);
                        if !d.at.is_empty() {
                            top = top.child(div().min_w_0().font_family(MONO).text_color(p.text).child(d.at.clone()));
                        }
                        if !d.source.is_empty() {
                            top = top.child(div().min_w_0().text_color(p.muted).child(d.source.clone()));
                        }
                        line = line.child(top).child(prose(d.what.clone()));
                        if !d.reason.is_empty() {
                            line = line.child(prose(d.reason.clone()).text_color(p.muted));
                        }
                        line
                    }));
                }
                body = body.child(section(a.risks));
                if x.risks.is_empty() {
                    body = body.child(div().text_size(FS_SM).text_color(p.muted).child(a.no_risk));
                }
                body = body.children(x.risks.iter().map(|r| {
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex().flex_none().items_center().gap(px(4.)).h(px(22.)).text_size(FS_SM).child(dot(risk_color(&p, Some(r.level)), false).rounded(px(4.))).child(a.levels_short[r.level.index()]))
                        .child(prose(r.text.clone()).flex_1())
                }));
            }
        }
        if live && (mark.status == MarkStatus::Recheck || !mark.note.is_empty()) {
            let input = self.note_input(&fp, window, cx);
            body = body.child(div().mt(px(4.)).child(Input::new(&input).small().text_size(FS_SM)));
        }
        if !live {
            // 历史里看不到 diff：放几行改动当上下文
            let lines: Vec<String> = block.lines.iter().filter(|l| l.starts_with(['+', '-'])).take(8).cloned().collect();
            body = body.child(div().p(px(8.)).bg(p.bg).font_family(MONO).text_size(FS_SM).children(lines.into_iter().map(|l| {
                let color = if l.starts_with('+') { p.diff_added } else { p.diff_deleted };
                div().min_w_0().truncate().text_color(color).child(l)
            })));
        }
        let block = block.clone();
        let path = path.to_owned();
        div()
            .id(SharedString::from(format!("ai-card-{n}-{}", block.fingerprint)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .py(px(12.))
            .border_t_1()
            .border_color(p.border)
            .when(active, |s| s.shadow(select_bar(&p)))
            .when(live, |s| {
                s.cursor_pointer().hover(|s| s.bg(alpha(p.hover, 0.5))).tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(a.reveal_tip).build(window, cx)).on_click(cx.listener(move |this, _, _, cx| this.reveal(path.clone(), &block, cx)))
            })
            .child(head)
            .child(body)
            .into_any_element()
    }

    fn render_file_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx).clone();
        let a = ai(cx);
        let mut out: Vec<AnyElement> = Vec::new();
        let line = |text: String, color: Hsla| div().px(px(12.)).py(px(8.)).text_size(FS_SM).text_color(color).child(text).into_any_element();
        let Some(f) = self.selected.as_ref().and_then(|s| self.file(s)).cloned() else {
            out.push(line(a.pick_file.into(), p.muted));
            return out;
        };
        let state = self.state(&f, &self.store.lock().unwrap());
        let ignore = self.ignore(cx);
        let ignored = ignore.matches(&f.path);
        let can_all = any_to_analyze(&self.files, &ignore);
        let path = f.path.clone();
        // 文件名一行和本文件的操作
        let mut head = div().flex().flex_wrap().items_center().gap(px(8.)).px(px(12.)).py(px(8.)).child(div().flex_1().min_w_0().truncate().font_family(MONO).text_size(FS_SM).child(f.path.clone()));
        if matches!(state, FileState::Done(_) | FileState::Recheck | FileState::Partial(..)) {
            let p1 = path.clone();
            head = head.child(btn("ai-force-file").small().text(a.force_file).tip(a.force_file_tip).on_click(cx.listener(move |this, _, _, cx| this.analyze_file(p1.clone(), true, cx))));
        }
        out.push(head.into_any_element());
        // 全文修改概览：文件的块正好是分析时那一组才有；旧缓存没有概览，只看下面各块的评注
        if let Some(text) = self.store.lock().unwrap().summary(f.blocks.iter().map(|b| &b.fingerprint)) {
            out.push(div().px(px(12.)).pb(px(8.)).font_family(PROSE).text_size(FS_MD).line_height(relative(LH_BODY)).child(plain(text)).into_any_element());
        }
        // 和文件树一致：分析过的照常显示旧评注和「强制重审」，不再提示
        let failed = self.outcomes.get(&path).is_some_and(|o| o.failure().is_some());
        if ignored && shows_ignored(&state, failed) {
            out.push(line(a.ignore_file.into(), p.muted));
        }
        match state {
            FileState::Skip => {
                let text = if f.symlink { a.symlink } else if f.binary { a.binary } else if f.too_large { a.too_large } else { a.no_blocks };
                out.push(line(text.into(), p.muted));
                return out;
            }
            FileState::Running => {
                out.push(div().flex().items_center().gap(px(8.)).px(px(12.)).py(px(8.)).text_size(FS_SM).child(div().text_color(p.text).child(a.analyzing)).child(btn("ai-stop-file").small().text(a.stop).on_click(cx.listener(|this, _, _, cx| this.stop(cx)))).into_any_element());
            }
            FileState::Queued => {
                let ahead = self.run.as_ref().and_then(|r| r.queue.iter().position(|q| *q == path)).unwrap_or(0);
                // 正在看的文件下一个就分析，不管在队列里排第几
                out.push(line((a.queued)(if self.selected.as_deref() == Some(&path) { 0 } else { ahead }), p.muted));
            }
            FileState::New => {
                let (p1, busy) = (path.clone(), self.run.is_some());
                // 分析过、后来又改了：说清楚旧评注为什么不见了，再分析会带着上次的结论
                let seen = self.store.lock().unwrap().file_memory(&self.slot(), &path).is_some();
                out.push(line(if seen { a.changed } else { a.not_analyzed }.into(), p.muted));
                out.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .px(px(12.))
                        .child(btn("ai-analyze-file").primary().text(a.analyze_file).tip(a.analyze_file_tip).on_click(cx.listener(move |this, _, _, cx| this.analyze_file(p1.clone(), false, cx))))
                        .child(btn("ai-analyze-all").text(a.analyze_all).tip(a.analyze_all_tip).disabled(busy || !can_all).on_click(cx.listener(|this, _, _, cx| this.analyze_all(false, cx))))
                        .into_any_element(),
                );
            }
            FileState::Partial(..) => {
                let p1 = path.clone();
                out.push(div().px(px(12.)).child(btn("ai-analyze-rest").small().text(a.analyze_file).tip(a.analyze_file_tip).on_click(cx.listener(move |this, _, _, cx| this.analyze_file(p1.clone(), false, cx)))).into_any_element());
            }
            FileState::Done(_) | FileState::Recheck => {}
        }
        // 「看上次评注」只在历史里真有更早一次时给
        let has_last = self.store.lock().unwrap().last_for(&path, &f.blocks).is_some();
        let toggle = btn("ai-show-last").small().quiet().text(if self.show_last { a.hide_last } else { a.show_last }).on_click(cx.listener(|this, _, _, cx| {
            this.show_last = !this.show_last;
            cx.notify();
        }));
        let mut toggle = has_last.then_some(toggle);
        let status_row = |text: String| div().flex().flex_wrap().items_center().gap(px(8.)).px(px(12.)).pb(px(8.)).text_size(FS_SM).text_color(p.muted).child(text);
        if let Some(o) = self.outcomes.get(&path).cloned() {
            if let Some(e) = &o.error {
                out.push(line(error_text(cx, e), p.red));
            } else {
                out.push(status_row((a.reuse)(o.reused, o.updated, o.fresh)).children(toggle.take()).into_any_element());
                if o.missing > 0 {
                    out.push(line((a.missing)(o.missing), p.orange));
                }
            }
        } else if let Some(at) = self.store.lock().unwrap().file_memory(&self.slot(), &path).map(|m| m.at).filter(|_| matches!(state, FileState::Done(_) | FileState::Recheck)) {
            out.push(status_row((a.analyzed_at)(&fmt_time(cx, at))).children(toggle.take()).into_any_element());
        }
        if let Some(toggle) = toggle.filter(|_| state == FileState::New) {
            out.push(div().px(px(12.)).pt(px(8.)).child(toggle).into_any_element());
        }
        // 上次的风险这次修了没有
        let previous = self.store.lock().unwrap().file_memory(&self.slot(), &path).map(|m| m.previous.clone()).unwrap_or_default();
        if !previous.is_empty() && matches!(state, FileState::Done(_) | FileState::Recheck | FileState::Partial(..)) {
            let mut box_ = div().flex().flex_col().gap(px(4.)).px(px(12.)).pb(px(8.)).child(div().text_size(FS_SM).font_weight(FontWeight::BOLD).text_color(p.muted).child(a.previous));
            for f in previous {
                let (color, word) = if f.fixed { (p.green, a.fixed) } else { (p.orange, a.still_open) };
                box_ = box_.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .text_size(FS_SM)
                        .child(div().flex().flex_none().items_center().gap(px(4.)).h(px(18.)).child(dot(color, !f.fixed)).child(div().text_color(color).child(word)))
                        .child(div().flex_1().min_w_0().font_family(PROSE).child(if f.note.is_empty() { f.risk.clone() } else { format!("{} — {}", f.risk, f.note) })),
                );
            }
            out.push(box_.into_any_element());
        }
        if self.show_last {
            out.extend(self.render_last(&path, window, cx));
        }
        if matches!(state, FileState::Done(_) | FileState::Recheck | FileState::Partial(..) | FileState::Running | FileState::Queued) {
            let analyses: Vec<Option<Analysis>> = {
                let s = self.store.lock().unwrap();
                f.blocks.iter().map(|b| s.analysis(&b.fingerprint).cloned()).collect()
            };
            if analyses.iter().any(Option::is_some) {
                for (i, (b, x)) in f.blocks.iter().zip(analyses).enumerate() {
                    let card = self.card(i + 1, &path, b, x.as_ref(), true, window, cx);
                    out.push(card);
                }
            }
        }
        out
    }

    /// 「看上次评注」：历史里这个文件更早一次的块，不含这次分析记下的那条
    fn render_last(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx).clone();
        let a = ai(cx);
        let current = self.file(path).map(|f| f.blocks.clone()).unwrap_or_default();
        let last = {
            let s = self.store.lock().unwrap();
            s.last_for(path, &current).map(|(e, f)| (e.at, f.blocks.iter().map(|fp| (fp.clone(), s.data.blocks.get(fp).cloned())).collect::<Vec<_>>()))
        };
        let Some((at, blocks)) = last else {
            return vec![div().px(px(12.)).pb(px(8.)).text_size(FS_SM).text_color(p.muted).child(a.no_last).into_any_element()];
        };
        let mut out = vec![div().px(px(12.)).py(px(4.)).text_size(FS_SM).font_weight(FontWeight::BOLD).text_color(p.muted).child((a.last_at)(&fmt_time(cx, at))).into_any_element()];
        for (i, (fp, b)) in blocks.into_iter().enumerate() {
            match b {
                Some(b) => {
                    let block = Block::known(b.header, b.lines, fp);
                    let card = self.card(i + 1, path, &block, Some(&b.analysis), false, window, cx);
                    out.push(card);
                }
                None => out.push(div().px(px(12.)).py(px(4.)).text_size(FS_SM).text_color(p.muted).child(a.history_pruned).into_any_element()),
            }
        }
        out
    }

    fn render_review_tab(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx).clone();
        let a = ai(cx);
        let mut out: Vec<AnyElement> = Vec::new();
        let busy = self.run.is_some();
        let ignore = self.ignore(cx);
        let can_all = any_to_analyze(&self.files, &ignore);
        let can_review = any_analyzed(&self.files, &ignore, &self.store.lock().unwrap());
        out.push(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .child(btn("ai-all").primary().text(a.analyze_all).tip(a.analyze_all_tip).disabled(busy || !can_all).on_click(cx.listener(|this, _, _, cx| this.analyze_all(false, cx))))
                .child(btn("ai-all-force").text(a.force_all).tip(a.force_all_tip).disabled(busy || !can_all).on_click(cx.listener(|this, _, _, cx| this.analyze_all(true, cx))))
                .child(btn("ai-review-again").text(a.review_again).tip(a.review_again_tip).disabled(busy || !can_review).on_click(cx.listener(|this, _, _, cx| this.review_again(cx))))
                .into_any_element(),
        );
        if !can_all && self.files.iter().any(|f| ignore.matches(&f.path)) {
            out.push(div().px(px(12.)).pb(px(8.)).text_size(FS_SM).text_color(p.muted).child(a.ignore_all).into_any_element());
        }
        if !self.review_error.is_empty() {
            out.push(div().px(px(12.)).pb(px(8.)).text_size(FS_SM).text_color(p.red).child(format!("{}: {}", a.review_failed, error_text(cx, &self.review_error))).into_any_element());
        }
        if let Some(review) = self.review.clone() {
            out.extend(self.review_rows(&review, cx));
            return out;
        }
        if self.legacy_top.is_empty() {
            if self.run.as_ref().is_none_or(|r| !r.whole) {
                out.push(div().px(px(12.)).text_size(FS_SM).text_color(p.muted).child(a.review_empty).into_any_element());
            }
            return out;
        }
        for (i, item) in self.legacy_top.clone().into_iter().enumerate() {
            let block = self.file(&item.path).and_then(|f| f.blocks.iter().find(|b| b.fingerprint == item.fingerprint)).cloned();
            let path = item.path.clone();
            out.push(
                div()
                    .id(("ai-top", i))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(12.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(p.border)
                    .when(block.is_some(), |s| s.cursor_pointer().hover(|s| s.bg(alpha(p.hover, 0.5))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(b) = &block {
                            this.tab = Tab::File;
                            this.reveal(path.clone(), b, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(FS_SM)
                            .child(div().flex().flex_none().items_center().gap(px(4.)).child(dot(risk_color(&p, Some(item.level)), false).rounded(px(4.))).child(a.levels_short[item.level.index()]))
                            .child(div().flex_1().min_w_0().truncate().font_family(MONO).text_color(p.muted).child(item.path.clone())),
                    )
                    .child(div().min_w_0().font_family(PROSE).text_size(FS_MD).line_height(relative(LH_BODY)).child(item.text.clone()))
                    .into_any_element(),
            );
        }
        out
    }

    /// 一次全局深度审查：整体结论、跨文件概括、风险计数，再按五个维度列发现；位置芯片点了切到那个文件、diff 滚到那一块
    fn review_rows(&mut self, review: &GlobalReview, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx).clone();
        let a = ai(cx);
        let level = review.level();
        let (risks, dims) = review.counts();
        let mut out: Vec<AnyElement> = Vec::new();
        out.push(
            div()
                .flex()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .border_t_1()
                .border_color(p.border)
                .child(div().flex().flex_none().items_center().h(px(20.)).child(dot(risk_color(&p, level), level.is_none()).rounded(px(4.))))
                .child(div().flex_1().min_w_0().font_family(PROSE).text_size(FS_MD).font_weight(FontWeight::SEMIBOLD).line_height(relative(LH_BODY)).child(plain(&review.verdict)))
                .into_any_element(),
        );
        if !review.overview.is_empty() {
            out.push(div().px(px(12.)).pb(px(8.)).font_family(PROSE).text_size(FS_MD).line_height(relative(LH_BODY)).child(plain(&review.overview)).into_any_element());
        }
        let mut counts = div().flex().flex_wrap().items_center().gap(px(8.)).px(px(12.)).pb(px(8.)).text_size(FS_SM);
        for (k, n) in risks.iter().enumerate().filter(|(_, n)| **n > 0) {
            counts = counts.child(div().flex().items_center().gap(px(4.)).child(dot(risk_color(&p, Some(Risk::ALL[k])), false).rounded(px(4.))).child(format!("{} {n}", a.levels_short[k])));
        }
        out.push(counts.into_any_element());
        for d in Dimension::ALL {
            let head = if dims[d.index()] == 0 { format!("{} · {}", a.dimensions[d.index()], a.dimension_clear) } else { format!("{} · {}", a.dimensions[d.index()], dims[d.index()]) };
            out.push(div().px(px(12.)).py(px(6.)).border_t_1().border_color(p.border).text_size(FS_SM).font_weight(FontWeight::BOLD).text_color(p.muted).child(head).into_any_element());
            let mut findings: Vec<(usize, &Finding)> = review.findings.iter().enumerate().filter(|(_, f)| f.dimension == d).collect();
            findings.sort_by_key(|(_, f)| f.level);
            for (i, f) in findings {
                let mut card = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(12.))
                    .pb(px(8.))
                    .text_size(FS_SM)
                    .child(div().flex().gap(px(8.)).child(div().flex().flex_none().items_center().gap(px(4.)).h(px(18.)).child(dot(risk_color(&p, Some(f.level)), false).rounded(px(4.))).child(a.levels_short[f.level.index()])).child(div().flex_1().min_w_0().font_family(PROSE).font_weight(FontWeight::SEMIBOLD).child(plain(&f.title))));
                if !f.impact.is_empty() {
                    card = card.child(div().min_w_0().font_family(PROSE).line_height(relative(LH_BODY)).child(plain(&f.impact)));
                }
                if !f.advice.is_empty() {
                    card = card.child(div().min_w_0().font_family(PROSE).line_height(relative(LH_BODY)).text_color(p.green).child((a.advice)(&plain(&f.advice))));
                }
                let mut chips = div().flex().flex_wrap().gap(px(4.));
                for (j, place) in f.places.iter().enumerate() {
                    let block = self.file(&place.path).and_then(|file| file.blocks.iter().find(|b| b.fingerprint == place.fingerprint)).cloned();
                    let label = block.as_ref().map_or_else(|| place.path.clone(), |b| format!("{}:{}", place.path, b.range()));
                    let path = place.path.clone();
                    chips = chips.child(
                        div()
                            .id(("ai-place", i * 1000 + j))
                            .px(px(6.))
                            .rounded(px(4.))
                            .bg(alpha(p.hover, 0.6))
                            .font_family(MONO)
                            .text_color(if block.is_some() { p.text } else { p.muted })
                            .child(label)
                            .when(block.is_some(), |s| s.cursor_pointer().hover(|s| s.bg(p.hover)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(b) = &block {
                                    this.tab = Tab::File;
                                    this.reveal(path.clone(), b, cx);
                                }
                            })),
                    );
                }
                out.push(card.child(chips).into_any_element());
            }
        }
        out
    }

    fn render_history(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx).clone();
        let a = ai(cx);
        // 只取列表要显示的几项，不把每条记录的块指纹整份克隆出来
        struct Row {
            i: usize,
            at: i64,
            whole: bool,
            kind: String,
            what: String,
            files: String,
            reuse: String,
            stats: [usize; 4],
        }
        let rows: Vec<Row> = {
            let s = self.store.lock().unwrap();
            s.data
                .history
                .iter()
                .enumerate()
                .rev()
                .map(|(i, e)| Row {
                    i,
                    at: e.at,
                    whole: e.whole,
                    kind: match e.scope.kind {
                        Kind::Worktree => a.scopes[0].to_owned(),
                        k => format!("{} · {}", a.scopes[if k == Kind::Branch { 1 } else { 2 }], e.scope.target),
                    },
                    what: if e.whole { String::new() } else { e.files.first().map(|f| f.path.clone()).unwrap_or_default() },
                    files: (a.history_files)(e.files.len()),
                    reuse: (a.reuse)(e.reused, e.updated, e.fresh),
                    stats: s.stats(e),
                })
                .collect()
        };
        let mut out: Vec<AnyElement> = vec![div().px(px(12.)).py(px(8.)).font_family(DISPLAY).text_size(FS_MD).font_weight(FontWeight::SEMIBOLD).child(a.history_title).into_any_element()];
        if rows.is_empty() {
            out.push(div().px(px(12.)).text_size(FS_SM).text_color(p.muted).child(a.history_empty).into_any_element());
        }
        for Row { i, at, whole, kind, what, files, reuse, stats } in rows {
            let mut risks = div().flex().flex_wrap().items_center().gap(px(8.));
            for (k, n) in stats.iter().enumerate().filter(|(_, n)| **n > 0) {
                risks = risks.child(div().flex().items_center().gap(px(4.)).child(dot(risk_color(&p, Some(Risk::ALL[k])), false).rounded(px(4.))).child(format!("{} {n}", a.levels_short[k])));
            }
            out.push(
                div()
                    .id(("ai-entry", i))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(12.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(|s| s.bg(alpha(p.hover, 0.5)))
                    .text_size(FS_SM)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = Tab::Entry(at);
                        this.panel_scroll.set_offset(gpui::point(px(0.), px(0.)));
                        cx.notify();
                    }))
                    .child(div().flex().gap(px(8.)).child(div().flex_none().font_family(MONO).child(fmt_time(cx, at))).child(div().flex_none().text_color(p.muted).child(if whole { a.history_whole } else { a.history_file })).child(div().flex_1().min_w_0().truncate().font_family(MONO).child(what)))
                    .child(div().flex().flex_wrap().gap(px(8.)).text_color(p.muted).child(kind).child(files).child(reuse))
                    .child(risks)
                    .into_any_element(),
            );
        }
        out
    }

    fn render_entry(&mut self, at: i64, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx).clone();
        let a = ai(cx);
        let Some(e) = self.store.lock().unwrap().data.history.iter().rev().find(|e| e.at == at).cloned() else { return Vec::new() };
        let mut out: Vec<AnyElement> = vec![div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .child(btn("ai-entry-back").small().icon_size(Icon::Left, px(14.)).text(a.history_back).on_click(cx.listener(|this, _, _, cx| {
                this.tab = Tab::History;
                cx.notify();
            })))
            .child(div().font_family(MONO).text_size(FS_SM).child(fmt_time(cx, e.at)))
            .child(div().text_size(FS_SM).text_color(p.muted).child(if e.whole { a.history_whole } else { a.history_file }))
            .into_any_element()];
        if !e.background.is_empty() {
            out.push(div().px(px(12.)).pb(px(8.)).font_family(PROSE).text_size(FS_SM).text_color(p.muted).child((a.background_line)(&e.background)).into_any_element());
        }
        if let Some(review) = &e.review {
            out.extend(self.review_rows(review, cx));
        }
        // 全局深度审查之前记的全量历史只有要点
        for item in &e.top {
            out.push(
                div()
                    .flex()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(4.))
                    .text_size(FS_SM)
                    .child(div().flex().flex_none().items_center().gap(px(4.)).h(px(18.)).child(dot(risk_color(&p, Some(item.level)), false).rounded(px(4.))).child(a.levels_short[item.level.index()]))
                    .child(div().flex_1().min_w_0().font_family(PROSE).child(format!("{} — {}", item.path, item.text)))
                    .into_any_element(),
            );
        }
        // 每个文件的第几块、指纹、缓存里的块（被清理了是 None）
        let cached: Vec<(String, usize, String, Option<CachedBlock>)> = {
            let s = self.store.lock().unwrap();
            e.files.iter().flat_map(|f| f.blocks.iter().enumerate().map(|(i, fp)| (f.path.clone(), i + 1, fp.clone(), s.data.blocks.get(fp).cloned()))).collect()
        };
        for (path, n, fp, b) in cached {
            match b {
                Some(b) => {
                    let block = Block::known(b.header, b.lines, fp);
                    let card = self.card(n, &path, &block, Some(&b.analysis), false, window, cx);
                    out.push(card);
                }
                None => out.push(div().px(px(12.)).py(px(4.)).border_t_1().border_color(p.border).text_size(FS_SM).text_color(p.muted).child(format!("{path} · {}", a.history_pruned)).into_any_element()),
            }
        }
        out
    }

    fn render_panel(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx).clone();
        let a = ai(cx);
        let tab = self.tab;
        let mut tabs = div().flex().flex_none().items_center().gap(px(2.)).px(px(8.)).py(px(6.)).border_b_1().border_color(p.border);
        for (i, (label, which)) in [(a.tab_file, Tab::File), (a.tab_review, Tab::Review)].into_iter().enumerate() {
            tabs = tabs.child(btn(("ai-tab", i)).small().text(label).on(tab == which).on_click(cx.listener(move |this, _, _, cx| {
                this.tab = which;
                cx.notify();
            })));
        }
        // 整轮的进度：在哪一步、跑了几个文件，随时能停
        if let Some(run) = &self.run {
            let text = match run.phase {
                Phase::Conventions => a.conventions.to_owned(),
                Phase::Files => (a.progress)(run.done, run.total),
                Phase::Review => a.reviewing.to_owned(),
            };
            tabs = tabs.child(div().flex_1().min_w_0().ml(px(8.)).truncate().text_size(FS_SM).text_color(p.muted).child(text)).child(btn("ai-stop").small().text(a.stop).disabled(run.cancel.load(Ordering::Relaxed)).on_click(cx.listener(|this, _, _, cx| this.stop(cx))));
        }
        let mut content: Vec<AnyElement> = Vec::new();
        if !self.message.is_empty() {
            content.push(div().px(px(12.)).py(px(8.)).text_size(FS_SM).text_color(p.text).bg(alpha(p.hover, 0.6)).child(self.message.clone()).into_any_element());
        }
        content.extend(match tab {
            Tab::File => self.render_file_tab(window, cx),
            Tab::Review => self.render_review_tab(cx),
            Tab::History => self.render_history(cx),
            Tab::Entry(i) => self.render_entry(i, window, cx),
        });
        let body = div().id("ai-panel-body").size_full().overflow_y_scroll().track_scroll(&self.panel_scroll).pb(px(16.)).children(content);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .min_w_0()
            .min_h_0()
            .bg(p.surface)
            .child(tabs)
            .child(div().relative().flex_1().min_h_0().min_w_0().child(body).vertical_scrollbar(&self.panel_scroll))
            .into_any_element()
    }
}

impl Render for AiReview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let l = layout(cx);
        let zen = diff_view::zen(cx).is_some();
        // 三栏按可用宽度收：文件树最多三成、AI 栏最多四成五，diff 至少留 240；禅模式下 AI 栏有阅读宽度上限
        let total = f32::from(window.viewport_size().width) - if zen { 0. } else { l.sidebar.min(f32::from(window.viewport_size().width) * 0.36) + 1. };
        let files_w = if self.show_files { l.ai_files.min(total * 0.3) } else { 0. };
        let mut panel_w = if self.show_panel { l.ai_panel.min(total * 0.45) } else { 0. };
        if zen {
            panel_w = panel_w.min(ZEN_PANEL_MAX);
        }
        let room = total - files_w - panel_w;
        if room < 240. && self.show_panel {
            panel_w = (panel_w - (240. - room)).max(260.);
        }
        let mut row = div().flex().flex_1().min_w_0().min_h_0();
        if self.show_files {
            row = row.child(self.render_files(files_w, cx)).child(layout::splitter("split-ai-files", Key::AiFiles, true, 160., 560., false, cx));
        }
        let middle = if self.diff_error.is_empty() {
            self.diff.clone().into_any_element()
        } else {
            div().p(px(16.)).font_family(PROSE).text_color(p.muted).child(self.diff_error.clone()).into_any_element()
        };
        row = row.child(div().flex().flex_1().min_w(px(200.)).min_h_0().child(middle));
        if self.show_panel {
            row = row.child(layout::splitter("split-ai-panel", Key::AiPanel, true, 260., 720., true, cx)).child(self.render_panel(panel_w, window, cx));
        }
        div().flex().flex_col().flex_1().min_w_0().min_h_0().bg(p.bg).child(self.render_bar(cx)).child(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, blocks: usize) -> ScopeFile {
        ScopeFile { path: path.into(), blocks: vec![Block::default(); blocks], ..Default::default() }
    }

    fn rules(lines: &[&str]) -> Ignore {
        Ignore::new(&lines.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    /// 二进制、太大的文件没有改动块，全量分析也跳过它们：和被忽略的文件放在一起时不算「有要跑的」
    #[test]
    fn whole_run_needs_a_file_with_blocks_that_is_not_ignored() {
        let tests = rules(&["^tests/"]);
        assert!(!any_to_analyze(&[], &tests));
        assert!(!any_to_analyze(&[file("tests/a.rs", 2), file("logo.png", 0)], &tests));
        assert!(any_to_analyze(&[file("tests/a.rs", 2), file("src/a.rs", 1)], &tests));
        assert!(any_to_analyze(&[file("tests/a.rs", 2)], &Ignore::default()));
    }

    /// 已分析过的测试文件照常显示风险 / 复核标记：手动分析过多半想看结果
    #[test]
    fn only_unanalyzed_ignored_files_are_marked_ignored() {
        for state in [FileState::New, FileState::Partial(1, 3), FileState::Skip] {
            assert!(shows_ignored(&state, false), "{state:?}");
        }
        for state in [FileState::Done(Some(Risk::High)), FileState::Done(None), FileState::Recheck, FileState::Running, FileState::Queued] {
            assert!(!shows_ignored(&state, false), "{state:?}");
        }
        assert!(!shows_ignored(&FileState::New, true));
    }

    #[test]
    fn first_rules_switch_skipping_on_later_saves_keep_the_switch() {
        let prefs = |ignore: &[&str], skip| Prefs { ignore: ignore.iter().map(|s| s.to_string()).collect(), skip_ignored: skip, ..Default::default() };
        let new = vec!["^tests/".to_owned()];
        assert!(skip_after_save(&prefs(&[], false), &new));
        assert!(skip_after_save(&prefs(&["^fixtures/"], true), &new));
        assert!(!skip_after_save(&prefs(&["^fixtures/"], false), &new));
        assert!(!skip_after_save(&prefs(&["^fixtures/"], true), &[]));
    }

    /// 仅重跑全局审查要有一块分析过的、没被忽略的文件
    #[test]
    fn review_again_needs_an_analyzed_block_outside_ignored_files() {
        let mut store = Store::open(std::env::temp_dir().join("pushright-ai-test-none.json"));
        let (done, todo) = (Block::new("src/a.rs", "@@ -1 +1 @@".into(), vec!["+a".into()]), Block::new("src/a.rs", "@@ -5 +5 @@".into(), vec!["+b".into()]));
        let partial = ScopeFile { path: "src/a.rs".into(), blocks: vec![done.clone(), todo], ..Default::default() };
        let ignored = ScopeFile { path: "tests/a.rs".into(), blocks: vec![Block::new("tests/a.rs", "@@ -1 +1 @@".into(), vec!["+t".into()])], ..Default::default() };
        let tests = rules(&["^tests/"]);
        assert!(!any_analyzed(&[partial.clone(), ignored.clone()], &tests, &store));
        store.put("tests/a.rs", &ignored.blocks[0], Analysis::default());
        assert!(!any_analyzed(&[partial.clone(), ignored.clone()], &tests, &store));
        assert!(any_analyzed(std::slice::from_ref(&ignored), &Ignore::default(), &store));
        store.put("src/a.rs", &done, Analysis::default());
        assert!(any_analyzed(&[partial, ignored], &tests, &store));
    }

    /// 全量这一轮既没分析出新块、也没做成审查（仅重跑失败或被停下）时不记历史，上一次的审查照常显示
    #[test]
    fn whole_runs_record_only_new_blocks_or_a_review() {
        let files = vec![EntryFile { path: "a.rs".into(), blocks: vec!["fp".into()] }];
        assert!(!worth_recording(&Entry { files: files.clone(), reused: 3, ..Default::default() }));
        assert!(worth_recording(&Entry { files: files.clone(), reused: 2, fresh: 1, ..Default::default() }));
        assert!(worth_recording(&Entry { files: files.clone(), updated: 1, ..Default::default() }));
        assert!(worth_recording(&Entry { files, review: Some(GlobalReview::default()), ..Default::default() }));
    }
}
