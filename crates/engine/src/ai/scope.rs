//! 三种审查范围：工作区（HEAD → 工作区）、分支已提交（目标分支 → HEAD）、分支已提交 + 工作区（目标分支 → 工作区）。
//! 一次 `git diff` 读出整个范围的补丁，切成文件、再切成区块；一个区块就是一个改动块，按路径和行内容算指纹，
//! 行号不进指纹：块在文件里上下挪了几行，结论照样复用。

use super::sha1;
use crate::detail::parse_name_status;
use crate::diff::{self, Diff, Hunk, Line, Options};
use crate::{decode, Repo, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;

/// 整个范围的补丁上限；超了就逐个文件取
const MAX_SCOPE_PATCH: usize = 32 << 20;
/// 未跟踪的新文件超过这么大或这么多行就只列出、不分析
const MAX_NEW_FILE: u64 = 256 << 10;
const MAX_NEW_LINES: usize = 3000;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// HEAD → 工作区：已暂存和未暂存的改动一起
    #[default]
    Worktree,
    /// 目标分支 → HEAD：当前分支已提交的改动
    Branch,
    /// 目标分支 → 工作区：已提交和未提交的改动合在一起
    BranchWorktree,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Scope {
    pub kind: Kind,
    /// 目标分支，工作区范围不用
    pub target: String,
    /// 从共同祖先比较，排除目标分支上别人后来的提交；默认勾上
    pub merge_base: bool,
}

impl Default for Scope {
    fn default() -> Scope {
        Scope { kind: Kind::Worktree, target: String::new(), merge_base: true }
    }
}

impl Scope {
    /// 从本地更改、版本比较跳过来：带了目标分支就连同它的「从共同祖先比较」一起换，没带就只换范围类型
    pub fn jump(&self, to: Scope) -> Scope {
        if to.target.is_empty() { Scope { kind: to.kind, ..self.clone() } } else { to }
    }
}

/// 范围解析成的两端：左边是提交号（没有提交的新仓库是空树），右边 None 表示工作区
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Resolved {
    pub left: String,
    pub right: Option<String>,
}

/// 文件里的行号范围，含两头
pub type LineRange = (u32, u32);

/// 一个改动块：`@@` 区块，行带前缀（' ' 上下文、'+' 新增、'-' 删除、'\\' 文件末尾无换行）
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Block {
    pub header: String,
    pub old_start: u32,
    pub new_start: u32,
    pub lines: Vec<String>,
    pub fingerprint: String,
}

impl Block {
    pub fn new(path: &str, header: String, lines: Vec<String>) -> Block {
        let fingerprint = sha1(format!("{path}\n{}", lines.join("\n")).as_bytes());
        Block::known(header, lines, fingerprint)
    }

    /// 指纹已经有了（缓存和历史里的块）：不用再算一遍
    pub fn known(header: String, lines: Vec<String>, fingerprint: String) -> Block {
        let start = |sign: char| header.split(' ').find(|s| s.starts_with(sign)).and_then(|s| s[1..].split(',').next()?.parse::<u32>().ok()).unwrap_or(0);
        let (old_start, new_start) = (start('-'), start('+'));
        Block { header, old_start, new_start, lines, fingerprint }
    }

    /// 第一行增删在两边的行号（删除行只有旧行号，新增行只有新行号），diff 定位用
    pub fn first_change(&self) -> (Option<u32>, Option<u32>) {
        let (mut old, mut new) = (self.old_start, self.new_start);
        for l in &self.lines {
            match l.chars().next() {
                Some('+') => return (None, Some(new)),
                Some('-') => return (Some(old), None),
                Some('\\') => {}
                _ => {
                    old += 1;
                    new += 1;
                }
            }
        }
        (None, None)
    }

    /// 第一处到最后一处增删（含夹在中间的上下文）在旧文件、新文件里的行号范围，diff 里框出这一块用。
    /// 纯新增没有旧的一边，纯删除没有新的一边，没有增删时两边都没有
    pub fn span(&self) -> (Option<LineRange>, Option<LineRange>) {
        let changed = |l: &&String| l.starts_with(['+', '-']);
        let (Some(first), Some(last)) = (self.lines.iter().position(|l| changed(&l)), self.lines.iter().rposition(|l| changed(&l))) else { return (None, None) };
        let grow = |r: Option<LineRange>, n: u32| Some(r.map_or((n, n), |(lo, _)| (lo, n)));
        let (mut old, mut new) = (self.old_start, self.new_start);
        let (mut olds, mut news) = (None, None);
        for (i, l) in self.lines.iter().enumerate().take(last + 1) {
            // 这一行占哪一边：增加只在新文件，删除只在旧文件，上下文两边都有
            let (in_old, in_new) = match l.chars().next() {
                Some('+') => (false, true),
                Some('-') => (true, false),
                Some('\\') => (false, false),
                _ => (true, true),
            };
            if i >= first && in_old {
                olds = grow(olds, old);
            }
            if i >= first && in_new {
                news = grow(news, new);
            }
            old += u32::from(in_old);
            new += u32::from(in_new);
        }
        (olds, news)
    }

    /// 新文件里的行范围（纯删除时是旧文件的），如 `L12-L20`
    pub fn range(&self) -> String {
        let (mut old, mut new) = (self.old_start, self.new_start);
        let (mut lo, mut hi, mut old_side) = (u32::MAX, 0, true);
        for l in &self.lines {
            match l.chars().next() {
                Some('+') => {
                    if old_side {
                        (lo, hi, old_side) = (u32::MAX, 0, false);
                    }
                    lo = lo.min(new);
                    hi = hi.max(new);
                    new += 1;
                }
                Some('-') => {
                    if old_side {
                        lo = lo.min(old);
                        hi = hi.max(old);
                    }
                    old += 1;
                }
                Some('\\') => {}
                _ => {
                    old += 1;
                    new += 1;
                }
            }
        }
        match (lo, hi) {
            (u32::MAX, _) => format!("L{}", self.new_start),
            (a, b) if a == b => format!("L{a}"),
            (a, b) => format!("L{a}-L{b}"),
        }
    }
}

/// 范围里的一个改动文件
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct ScopeFile {
    /// git 的状态字母；未跟踪的新文件是 '?'
    pub status: char,
    pub path: String,
    pub old_path: Option<String>,
    pub untracked: bool,
    pub binary: bool,
    /// 太大，只列出不分析
    pub too_large: bool,
    /// 未跟踪的符号链接，或链接目录里的文件：只列出，不读它指向的内容，也不发给 AI
    pub symlink: bool,
    pub blocks: Vec<Block>,
}

/// 路径本身或它经过的某一级目录是链接（Windows 的目录联接也算：git 会把联接目录里的文件当未跟踪文件列出来）
fn is_symlink(repo: &Repo, path: &str) -> bool {
    let mut at = repo.path.clone();
    path.split('/').filter(|part| !part.is_empty()).any(|part| {
        at.push(part);
        at.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink())
    })
}

fn empty_tree(repo: &Repo) -> Result<String> {
    Ok(decode(&repo.git_in(&["hash-object", "-t", "tree", "--stdin"], b"")?).trim().to_owned())
}

pub fn resolve(repo: &Repo, scope: &Scope) -> Result<Resolved> {
    let head = crate::tools::revision(repo, "HEAD").ok();
    if scope.kind == Kind::Worktree {
        let left = match head {
            Some(h) => h,
            None => empty_tree(repo)?,
        };
        return Ok(Resolved { left, right: None });
    }
    let target = scope.target.trim();
    if target.is_empty() {
        return Err("PR_AI_NO_TARGET".into());
    }
    let head = head.ok_or("PR_AI_NO_HEAD")?;
    let mut left = crate::tools::revision(repo, target)?;
    if scope.merge_base {
        left = crate::tools::merge_base(repo, &left, &head).map_err(|_| "PR_AI_NO_MERGE_BASE".to_owned())?;
    }
    Ok(Resolved { left, right: (scope.kind == Kind::Branch).then_some(head) })
}

/// C 风格加引号的路径（`"a/\346\226\207 b.txt"`）还原成原样
fn unquote(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return s.to_owned() };
    let bytes = inner.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 >= bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let c = bytes[i + 1];
        i += 2;
        match c {
            b'0'..=b'7' => {
                let mut v = (c - b'0') as u32;
                for _ in 0..2 {
                    if let Some(d @ b'0'..=b'7') = bytes.get(i).copied() {
                        v = v * 8 + (d - b'0') as u32;
                        i += 1;
                    }
                }
                out.push(v as u8);
            }
            b'a' => out.push(7),
            b'b' => out.push(8),
            b't' => out.push(b'\t'),
            b'n' => out.push(b'\n'),
            b'v' => out.push(11),
            b'f' => out.push(12),
            b'r' => out.push(b'\r'),
            other => out.push(other),
        }
    }
    decode(&out)
}

/// `--- a/x`、`+++ b/x` 里的路径：去掉前缀；名字带空格时 git 在末尾加一个制表符
fn side_path(rest: &str, prefix: &str) -> Option<String> {
    let rest = rest.strip_suffix('\t').unwrap_or(rest);
    if rest == "/dev/null" {
        return None;
    }
    let path = unquote(rest);
    Some(path.strip_prefix(prefix).unwrap_or(&path).to_owned())
}

/// `diff --git a/x b/x`（只改了权限、没有 ---/+++ 行时）里的新路径
fn header_path(body: &str) -> Option<String> {
    if let Some(quoted) = body.strip_prefix('"') {
        // 第一个带引号的名字之后是第二个
        let end = quoted.find("\" ").map(|i| i + 2)?;
        return side_path(body[end..].trim_start(), "b/");
    }
    let half = body.len().checked_sub(1)? / 2;
    let (a, b) = (body.get(..half)?, body.get(half + 1..)?);
    (a.strip_prefix("a/")? == b.strip_prefix("b/")?).then(|| b[2..].to_owned())
}

/// 多文件补丁按文件切开，键是新路径（删除的文件是旧路径）
fn split_files(patch: &[u8]) -> HashMap<String, &[u8]> {
    let mut out = HashMap::new();
    let mut starts: Vec<usize> = Vec::new();
    let mut pos = 0;
    for line in patch.split_inclusive(|&b| b == b'\n') {
        if line.starts_with(b"diff --git ") {
            starts.push(pos);
        }
        pos += line.len();
    }
    starts.push(patch.len());
    for w in starts.windows(2) {
        let section = &patch[w[0]..w[1]];
        let (mut minus, mut plus, mut renamed, mut head) = (None, None, None, None);
        for line in section.split(|&b| b == b'\n') {
            let line = decode(line);
            let line = line.trim_end_matches('\r');
            if line.starts_with("@@") {
                break;
            }
            if let Some(r) = line.strip_prefix("diff --git ") {
                head = header_path(r);
            } else if let Some(r) = line.strip_prefix("--- ") {
                minus = side_path(r, "a/");
            } else if let Some(r) = line.strip_prefix("+++ ") {
                plus = side_path(r, "b/");
            } else if let Some(r) = line.strip_prefix("rename to ").or_else(|| line.strip_prefix("copy to ")) {
                renamed = Some(unquote(r));
            }
        }
        if let Some(path) = plus.or(renamed).or(minus).or(head) {
            out.insert(path, section);
        }
    }
    out
}

fn blocks_of(path: &str, d: &Diff) -> Vec<Block> {
    d.hunks.iter().map(|h| Block::new(path, h.header.clone(), h.lines.iter().map(|l| format!("{}{}", l.kind, l.text)).collect())).collect()
}

/// 未跟踪的新文件：整个文件是一个新增块；符号链接只列出（它可能指到仓库外的密钥文件）
fn new_file(repo: &Repo, path: &str) -> ScopeFile {
    let mut f = ScopeFile { status: '?', path: path.to_owned(), untracked: true, ..Default::default() };
    if is_symlink(repo, path) {
        f.symlink = true;
        return f;
    }
    let mut bytes = Vec::new();
    let read = std::fs::File::open(repo.path.join(path)).and_then(|file| file.take(MAX_NEW_FILE + 1).read_to_end(&mut bytes));
    if read.is_err() || bytes.len() as u64 > MAX_NEW_FILE {
        f.too_large = read.is_ok();
        return f;
    }
    if crate::looks_binary(&bytes) {
        f.binary = true;
        return f;
    }
    let text = decode(&bytes);
    let mut lines: Vec<String> = text.lines().map(|l| format!("+{}", l.trim_end_matches('\r'))).collect();
    if lines.len() > MAX_NEW_LINES {
        f.too_large = true;
    } else if !lines.is_empty() {
        let header = format!("@@ -0,0 +1,{} @@", lines.len());
        // 和 git diff 一样标出末尾没有换行：`git add` 之后还是同一个指纹
        if !text.ends_with('\n') {
            lines.push("\\ No newline at end of file".to_owned());
        }
        f.blocks = vec![Block::new(path, header, lines)];
    }
    f
}

/// 范围里所有改动的文件和它们的改动块（上下文 3 行，不忽略空白：和显示偏好无关，指纹才稳定）
pub fn files(repo: &Repo, r: &Resolved, untracked: bool) -> Result<Vec<ScopeFile>> {
    let mut ends = vec![r.left.as_str()];
    if let Some(right) = &r.right {
        ends.push(right);
    }
    let mut args = vec!["diff", "--name-status", "-z", "-M", "--no-ext-diff"];
    args.extend(&ends);
    args.push("--");
    let list = parse_name_status(&decode(&repo.git(&args)?));
    let mut args = vec!["-c", "core.quotepath=false", "diff", "-M", "-U3", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/"];
    args.extend(&ends);
    args.push("--");
    let patch = repo.git_limited(&args, MAX_SCOPE_PATCH)?;
    let sections = if patch.len() > MAX_SCOPE_PATCH { HashMap::new() } else { split_files(&patch) };
    let mut out = Vec::with_capacity(list.len());
    for c in list {
        let d = match sections.get(&c.path) {
            Some(section) => diff::parse(section),
            None => display(repo, r, &c.path, c.old_path.as_deref(), false, Options { context: Some(3), ignore_ws: false })?,
        };
        let blocks = if d.binary || d.too_large { Vec::new() } else { blocks_of(&c.path, &d) };
        out.push(ScopeFile { status: c.status, path: c.path, old_path: c.old_path, binary: d.binary, too_large: d.too_large, blocks, ..Default::default() });
    }
    if untracked && r.right.is_none() {
        let listed = repo.git(&["ls-files", "--others", "--exclude-standard", "-z"])?;
        out.extend(decode(&listed).split('\0').filter(|p| !p.is_empty()).map(|p| new_file(repo, p)));
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// 中间栏显示用的 diff，跟着界面的上下文行数、忽略空白
pub fn display(repo: &Repo, r: &Resolved, path: &str, old_path: Option<&str>, untracked: bool, opts: Options) -> Result<Diff> {
    if untracked && is_symlink(repo, path) {
        return Ok(link_diff(repo, path));
    }
    if untracked {
        return diff::worktree_with(repo, path, false, true, opts);
    }
    match &r.right {
        Some(right) => diff::between_with(repo, &r.left, right, path, old_path, opts),
        None => diff::against_with(repo, &r.left, path, old_path, opts),
    }
}

/// 未跟踪的符号链接只显示它指向哪里（`git add` 后 Git 存的也是这一行），不打开指向的文件；链接目录里的文件什么都不显示
fn link_diff(repo: &Repo, path: &str) -> Diff {
    let Ok(target) = std::fs::read_link(repo.path.join(path)) else { return Diff::default() };
    let line = Line { kind: '+', text: target.to_string_lossy().into_owned(), old_no: None, new_no: Some(1) };
    Diff { hunks: vec![Hunk { header: "@@ -0,0 +1 @@".into(), lines: vec![line] }], ..Default::default() }
}

/// 大文件的只读分页预览
pub fn page(repo: &Repo, r: &Resolved, path: &str, old_path: Option<&str>, untracked: bool, skip: usize, opts: Options) -> Result<Diff> {
    match (&r.right, untracked) {
        (_, true) => diff::page_with(repo, "untracked", "", "", path, None, skip, opts),
        (Some(right), false) => diff::page_with(repo, "compare", &r.left, right, path, old_path, skip, opts),
        (None, false) => diff::page_with(repo, "against", &r.left, "", path, old_path, skip, opts),
    }
}

/// 目标分支的默认推荐：按顺序取第一个存在的
pub fn default_target(repo: &Repo) -> Option<String> {
    ["origin/develop", "develop", "origin/main", "main", "origin/master", "master"].into_iter().find(|name| crate::tools::revision(repo, name).is_ok()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unquotes_git_paths() {
        assert_eq!(unquote("\"b/\\346\\226\\207 \\\"x\\\".txt\""), "b/文 \"x\".txt");
        assert_eq!(unquote("b/plain.txt"), "b/plain.txt");
        assert_eq!(side_path("b/a b.txt\t", "b/"), Some("a b.txt".into()));
        assert_eq!(side_path("/dev/null", "b/"), None);
        assert_eq!(header_path("a/x y.txt b/x y.txt"), Some("x y.txt".into()));
    }

    #[test]
    fn block_fingerprint_ignores_line_numbers() {
        let lines = vec![" a".to_owned(), "-b".to_owned(), "+B".to_owned(), " c".to_owned()];
        let one = Block::new("f.rs", "@@ -1,3 +1,3 @@".into(), lines.clone());
        let moved = Block::new("f.rs", "@@ -40,3 +42,3 @@ fn x()".into(), lines.clone());
        let other = Block::new("g.rs", "@@ -1,3 +1,3 @@".into(), lines);
        assert_eq!(one.fingerprint, moved.fingerprint);
        assert_ne!(one.fingerprint, other.fingerprint);
        assert_eq!(moved.first_change(), (Some(41), None));
        assert_eq!(moved.span(), (Some((41, 41)), Some((43, 43))));
        assert_eq!(moved.range(), "L43");
        let deleted = Block::new("f.rs", "@@ -5,4 +5,1 @@".into(), vec![" a".into(), "-b".into(), "-c".into(), "-d".into()]);
        assert_eq!(deleted.range(), "L6-L8");
        assert_eq!(deleted.span(), (Some((6, 8)), None));
    }

    #[test]
    fn block_span_covers_first_to_last_change_with_context_between() {
        let lines = [" a", "+b", " c", "-d", "+e", " f"].map(String::from).to_vec();
        let block = Block::new("f.rs", "@@ -10,4 +10,5 @@".into(), lines);
        // 旧文件：c 是 11、d 是 12；新文件：b 是 11、c 是 12、e 是 13；前后的 a、f 不算
        assert_eq!(block.span(), (Some((11, 12)), Some((11, 13))));
        let added = Block::new("f.rs", "@@ -3,0 +4,2 @@".into(), vec!["+x".into(), "+y".into()]);
        assert_eq!(added.span(), (None, Some((4, 5))));
        assert_eq!(Block::new("f.rs", "@@ -1 +1 @@".into(), vec![" a".into()]).span(), (None, None));
    }
}
