//! 每个仓库一份 AI 审查数据（应用数据目录里的一个 JSON，不碰工作区）：
//! - 块级缓存：指纹 → 评注和块的原文。同一块在哪种审查范围下出现都直接复用，界面语言不进指纹
//! - 文件概览：文件所有块的指纹 → 一两句全文修改概览，和块级缓存一样跨范围复用；没有概览的文件（旧缓存）照常显示各块评注
//! - 文件记忆：按「格子 + 路径」记每个文件上次分析时的块指纹和「上次风险修了没有」，下次只改了几块时带给模型做增量更新。
//!   格子见 `slot`：工作区那次的结论不带进分支对比，一个工作树的结论也不带进另一个工作树
//! - 人工标记：每块「已审核 / 需 AI 复核」和一句批注
//! - 仓库规范摘要：规范文件的哈希变了就重新提炼
//! - 审查历史：最近 30 次，全量那条带着全局深度审查；超过 14 天没用到、也没有历史或记忆引用的块自动清掉，没有引用的文件概览也清掉

use super::scope::{Block, Kind, Scope};
use super::{now, sha1, Analysis, Followup, GlobalReview, TopItem};
use crate::{err, Repo, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

const MAX_HISTORY: usize = 30;
const BLOCK_TTL: i64 = 14 * 86_400;
const MEMORY_TTL: i64 = 30 * 86_400;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct CachedBlock {
    pub path: String,
    pub header: String,
    pub lines: Vec<String>,
    pub analysis: Analysis,
    /// 最近一次被用到的时间（Unix 秒）
    pub used: i64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct FileMemory {
    pub at: i64,
    /// 上次分析完这个文件时它所有块的指纹
    pub blocks: Vec<String>,
    /// 上次分析时模型对更早那次风险的回访
    pub previous: Vec<Followup>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum MarkStatus {
    #[default]
    None,
    Reviewed,
    Recheck,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Mark {
    pub status: MarkStatus,
    pub note: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Conventions {
    pub hash: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct EntryFile {
    pub path: String,
    pub blocks: Vec<String>,
}

/// 一次单文件或全量分析的快照
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Entry {
    pub at: i64,
    /// 全量分析或仅重跑全局审查（否则是单文件）
    pub whole: bool,
    pub scope: Scope,
    /// 分析时文件记忆那一格（`slot`）：全局深度审查只给同一格看，另一个工作树停在同一个提交上时不拿这边的结果
    pub slot: String,
    pub left: String,
    pub right: Option<String>,
    pub files: Vec<EntryFile>,
    /// 这一轮的全局深度审查（审查失败、被停下或单文件分析时没有）
    pub review: Option<GlobalReview>,
    /// 旧格式的全局要点：全局深度审查之前记下的全量历史才有，新记录不写
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub top: Vec<TopItem>,
    /// 直接用了缓存的块、带着上次记忆增量更新的块、第一次分析的块
    pub reused: usize,
    pub updated: usize,
    pub fresh: usize,
    pub background: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Data {
    pub blocks: HashMap<String, CachedBlock>,
    /// 文件全文修改概览：按文件这次所有块的指纹记（`summary_key`），块完全相同时在哪种范围、哪个工作树下都直接复用
    pub summaries: HashMap<String, String>,
    /// 格子（`slot`）→ 路径 → 文件记忆。旧版按路径记的 `files` 读的时候直接丢掉；
    /// 上一版带工作区的两种范围不分工作树（键是 `worktree` / `branchWorktree`），查不到，30 天后清掉
    pub memory: HashMap<String, HashMap<String, FileMemory>>,
    pub marks: HashMap<String, Mark>,
    pub conventions: Option<Conventions>,
    /// 最新的在最后
    pub history: Vec<Entry>,
    /// 上次选的目标分支、上次填的修改背景
    pub target: String,
    pub background: String,
}

pub struct Store {
    path: PathBuf,
    pub data: Data,
}

/// 文件记忆记在哪一格。分支已提交只看提交，各工作树共用一格；工作区和「已提交 + 工作区」带着未提交的改动，
/// 每个工作树（`worktree_id`）各记各的：两个工作树改了同一个文件，不把另一边的结论当成上次评注
pub fn slot(kind: Kind, worktree: &str) -> String {
    match kind {
        Kind::Branch => "branch".to_owned(),
        Kind::Worktree => format!("worktree@{worktree}"),
        Kind::BranchWorktree => format!("branchWorktree@{worktree}"),
    }
}

/// 文件概览的键：文件全部块的指纹按顺序连起来的哈希（指纹里已经有路径）
fn summary_key<'a>(fingerprints: impl IntoIterator<Item = &'a String>) -> String {
    sha1(fingerprints.into_iter().map(String::as_str).collect::<Vec<_>>().join("\n").as_bytes())
}

/// 工作树按自己的 Git 目录区分（主工作区是 .git，关联工作树是 .git/worktrees/<名字>），`git worktree move` 之后不变
pub fn worktree_id(repo: &Repo) -> String {
    dir_key(repo.git_dirs().0)
}

/// 按 Git 目录取的短名。关联工作树报的共用目录是 `.git/worktrees/<名字>/../..`，不换成真实路径就和主工作区的 `.git` 对不上；
/// 去掉 canonicalize 加的 `\\?\`，主工作区的名字和换成真实路径之前一样
fn dir_key(dir: String) -> String {
    let real = std::fs::canonicalize(&dir).map(|p| p.display().to_string()).unwrap_or(dir);
    let real = real.strip_prefix(r"\\?\").unwrap_or(&real);
    sha1(real.to_lowercase().replace('\\', "/").as_bytes())[..16].to_owned()
}

impl Store {
    /// `dir` 里这个仓库的那份：按共用的 Git 目录取名，同一仓库的各个工作树共用
    pub fn for_repo(dir: &Path, repo: &Repo) -> Arc<Mutex<Store>> {
        Store::shared(dir.join(format!("{}.json", dir_key(repo.git_dirs().1))))
    }

    /// 同一个文件在进程里只开一份：同一仓库开在几个页签（主工作区和关联工作树）时拿到同一个，保存时不会拿旧数据盖掉别的页签的结果
    pub fn shared(path: PathBuf) -> Arc<Mutex<Store>> {
        static OPEN: Mutex<Vec<(PathBuf, Weak<Mutex<Store>>)>> = Mutex::new(Vec::new());
        let mut open = OPEN.lock().unwrap();
        open.retain(|(_, s)| s.strong_count() > 0);
        if let Some(s) = open.iter().find(|(p, _)| *p == path).and_then(|(_, s)| s.upgrade()) {
            return s;
        }
        let s = Arc::new(Mutex::new(Store::open(path.clone())));
        open.push((path, Arc::downgrade(&s)));
        s
    }

    /// 读不到当作空的，不挡住审查；损坏的文件改名成 .bad 留着，不被下一次保存覆盖
    pub fn open(path: PathBuf) -> Store {
        let data = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                let _ = std::fs::rename(&path, path.with_extension("bad"));
                Data::default()
            }),
            Err(_) => Data::default(),
        };
        Store { path, data }
    }

    /// 清理后写回；先写临时文件再换名，写到一半被结束也不会坏
    pub fn save(&mut self) -> Result<()> {
        self.prune(now());
        let bytes = serde_json::to_vec(&self.data).map_err(err)?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, bytes).map_err(err)?;
        std::fs::rename(&tmp, &self.path).map_err(err)
    }

    pub fn prune(&mut self, now: i64) {
        let d = &mut self.data;
        if d.history.len() > MAX_HISTORY {
            let extra = d.history.len() - MAX_HISTORY;
            d.history.drain(..extra);
        }
        for files in d.memory.values_mut() {
            files.retain(|_, m| m.at >= now - MEMORY_TTL);
        }
        d.memory.retain(|_, files| !files.is_empty());
        // 历史和记忆里每个文件当时的整组块
        let file_sets: Vec<&Vec<String>> = d.history.iter().flat_map(|e| e.files.iter().map(|f| &f.blocks)).chain(d.memory.values().flat_map(|files| files.values().map(|m| &m.blocks))).collect();
        let referenced: HashSet<&String> = file_sets.iter().flat_map(|set| set.iter()).collect();
        let stale: Vec<String> = d.blocks.iter().filter(|(k, b)| b.used < now - BLOCK_TTL && !referenced.contains(k)).map(|(k, _)| k.clone()).collect();
        for k in stale {
            d.blocks.remove(&k);
        }
        let summarized: HashSet<String> = file_sets.into_iter().map(summary_key).collect();
        d.summaries.retain(|k, _| summarized.contains(k));
        let blocks = &d.blocks;
        d.marks.retain(|k, m| blocks.contains_key(k) && (m.status != MarkStatus::None || !m.note.is_empty()));
    }

    /// 命中缓存的评注，并记下这次用到了
    pub fn hit(&mut self, fingerprint: &str) -> Option<Analysis> {
        let b = self.data.blocks.get_mut(fingerprint)?;
        b.used = now();
        Some(b.analysis.clone())
    }

    pub fn put(&mut self, path: &str, block: &Block, analysis: Analysis) {
        self.data.blocks.insert(block.fingerprint.clone(), CachedBlock { path: path.to_owned(), header: block.header.clone(), lines: block.lines.clone(), analysis, used: now() });
    }

    pub fn analysis(&self, fingerprint: &str) -> Option<&Analysis> {
        self.data.blocks.get(fingerprint).map(|b| &b.analysis)
    }

    /// 记下文件的全文修改概览，`blocks` 是文件这次的全部块
    pub fn put_summary(&mut self, blocks: &[Block], text: String) {
        self.data.summaries.insert(summary_key(blocks.iter().map(|b| &b.fingerprint)), text);
    }

    /// 文件块完全是这一组时的全文修改概览
    pub fn summary<'a>(&self, fingerprints: impl IntoIterator<Item = &'a String>) -> Option<&str> {
        self.data.summaries.get(&summary_key(fingerprints)).map(String::as_str)
    }

    pub fn mark(&self, fingerprint: &str) -> Mark {
        self.data.marks.get(fingerprint).cloned().unwrap_or_default()
    }

    pub fn set_mark(&mut self, fingerprint: &str, status: MarkStatus, note: String) {
        self.data.marks.insert(fingerprint.to_owned(), Mark { status, note });
    }

    /// 这一格里这个文件上次分析时记下的
    pub fn file_memory(&self, slot: &str, path: &str) -> Option<&FileMemory> {
        self.data.memory.get(slot)?.get(path)
    }

    /// 文件的增量记忆：同一格里上次分析过、这次不在了（被改掉）的块的结论，加上上次那些块上「需 AI 复核」的批注
    pub fn memory(&self, slot: &str, path: &str, current: &[Block]) -> Option<super::prompt::Memory> {
        let m = self.file_memory(slot, path)?;
        let now_set: HashSet<&String> = current.iter().map(|b| &b.fingerprint).collect();
        let mut out = super::prompt::Memory::default();
        for fp in &m.blocks {
            let Some(b) = self.data.blocks.get(fp) else { continue };
            if !now_set.contains(fp) {
                out.blocks.push((b.analysis.title.clone(), b.analysis.clone()));
            }
            let mark = self.mark(fp);
            if mark.status == MarkStatus::Recheck && !mark.note.trim().is_empty() {
                out.notes.push(format!("{} — {}", b.analysis.title, mark.note.trim()));
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// 记下文件这次的块。`previous` 为 None（全部命中缓存、没发请求）时留着上次的风险回访，否则换成这次的
    pub fn remember(&mut self, slot: &str, path: &str, blocks: &[Block], previous: Option<Vec<Followup>>) {
        let keep = previous.unwrap_or_else(|| self.file_memory(slot, path).map(|m| m.previous.clone()).unwrap_or_default());
        self.data.memory.entry(slot.to_owned()).or_default().insert(path.to_owned(), FileMemory { at: now(), blocks: blocks.iter().map(|b| b.fingerprint.clone()).collect(), previous: keep });
    }

    /// 「看上次评注」：历史里这个文件最近一次块和现在不一样的记录（块完全相同的那些就是现在这份评注，跳过）
    pub fn last_for(&self, path: &str, current: &[Block]) -> Option<(&Entry, &EntryFile)> {
        let now_set: HashSet<&String> = current.iter().map(|b| &b.fingerprint).collect();
        self.data.history.iter().rev().find_map(|e| e.files.iter().find(|f| f.path == path && f.blocks.iter().collect::<HashSet<_>>() != now_set).map(|f| (e, f)))
    }

    /// 这一格、这两端最近一次全量记录：全局深度审查（或旧格式的要点）从这里取
    pub fn whole(&self, slot: &str, left: &str, right: Option<&str>) -> Option<&Entry> {
        self.data.history.iter().rev().find(|e| e.whole && e.slot == slot && e.left == left && e.right.as_deref() == right)
    }

    /// 一次快照里四档风险各有几块
    pub fn stats(&self, e: &Entry) -> [usize; 4] {
        let mut n = [0; 4];
        for fp in e.files.iter().flat_map(|f| &f.blocks) {
            if let Some(r) = self.analysis(fp).and_then(Analysis::risk) {
                n[r.index()] += 1;
            }
        }
        n
    }

    /// 记一条历史。时间比上一条晚至少 1 秒：界面按时间找记录，全量那条和紧接着的单文件那条常在同一秒
    pub fn record(&mut self, mut entry: Entry) {
        if let Some(last) = self.data.history.last() {
            entry.at = entry.at.max(last.at + 1);
        }
        self.data.history.push(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(path: &str, line: &str) -> Block {
        Block::new(path, "@@ -1 +1 @@".into(), vec![format!("+{line}")])
    }

    #[test]
    fn memory_lists_changed_blocks_and_recheck_notes() {
        let mut s = Store::open(std::env::temp_dir().join("pushright-ai-test-none.json"));
        let (a, b, c) = (block("f.rs", "a"), block("f.rs", "b"), block("f.rs", "c"));
        let titled = |t: &str| Analysis { title: t.into(), ..Default::default() };
        s.put("f.rs", &a, titled("A"));
        s.put("f.rs", &b, titled("B"));
        let main = slot(Kind::Worktree, "main");
        s.remember(&main, "f.rs", &[a.clone(), b.clone()], None);
        s.set_mark(&a.fingerprint, MarkStatus::Recheck, "look again".into());
        // 这次 a 没变，b 改成了 c
        let m = s.memory(&main, "f.rs", &[a.clone(), c.clone()]).unwrap();
        assert_eq!(m.blocks.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["B"]);
        assert_eq!(m.notes, ["A — look again"]);
        assert!(s.memory(&main, "other.rs", &[]).is_none());
        // 换一种范围：工作区那次的结论和批注都不带过去
        assert!(s.memory(&slot(Kind::Branch, "main"), "f.rs", &[a.clone(), c.clone()]).is_none());
        assert!(s.file_memory(&slot(Kind::BranchWorktree, "main"), "f.rs").is_none());
        // 换一个工作树：同一个文件、同一种范围也不带过去，缓存的块照样命中
        assert!(s.memory(&slot(Kind::Worktree, "linked"), "f.rs", &[a.clone(), c.clone()]).is_none());
        assert!(s.hit(&b.fingerprint).is_some());
        // 分支已提交不看工作区，各工作树共用一格
        assert_eq!(slot(Kind::Branch, "main"), slot(Kind::Branch, "linked"));
        assert_ne!(slot(Kind::BranchWorktree, "main"), slot(Kind::BranchWorktree, "linked"));

        // 历史：先分析 a+b，后分析 a+c。现在是 a+c 时「上次」是 a+b 那条；文件改回 a+b 时「上次」是最近的 a+c
        let entry = |at: i64, blocks: &[&Block]| Entry { at, files: vec![EntryFile { path: "f.rs".into(), blocks: blocks.iter().map(|b| b.fingerprint.clone()).collect() }], ..Default::default() };
        s.record(entry(1, &[&a, &b]));
        s.record(entry(2, &[&a, &c]));
        assert_eq!(s.last_for("f.rs", &[a.clone(), c.clone()]).map(|(e, _)| e.at), Some(1));
        assert_eq!(s.last_for("f.rs", &[a.clone(), b.clone()]).map(|(e, _)| e.at), Some(2));
        assert!(s.last_for("g.rs", &[]).is_none());
        // 同一秒记的两条也能按时间分开
        s.record(entry(2, &[&a]));
        assert_eq!(s.data.history.iter().map(|e| e.at).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn global_review_stays_with_its_worktree() {
        let mut s = Store::open(std::env::temp_dir().join("pushright-ai-test-none.json"));
        let review = |t: &str| Some(GlobalReview { verdict: t.into(), ..Default::default() });
        let verdict = |e: Option<&Entry>| e.and_then(|e| e.review.as_ref()).map(|r| r.verdict.clone());
        // 两个工作树停在同一个提交 c1 上：主工作区做过一次全量分析
        let whole = |slot: String, right: Option<&str>, t: &str| Entry { whole: true, slot, left: "c1".into(), right: right.map(Into::into), review: review(t), ..Default::default() };
        s.record(whole(slot(Kind::Worktree, "main"), None, "main worktree"));
        s.record(whole(slot(Kind::Branch, "main"), Some("c2"), "branch"));
        assert_eq!(verdict(s.whole(&slot(Kind::Worktree, "main"), "c1", None)), Some("main worktree".into()));
        assert!(s.whole(&slot(Kind::Worktree, "linked"), "c1", None).is_none());
        assert!(s.whole(&slot(Kind::BranchWorktree, "main"), "c1", None).is_none());
        // 分支已提交只看提交，哪个工作树都一样
        assert_eq!(verdict(s.whole(&slot(Kind::Branch, "linked"), "c1", Some("c2"))), Some("branch".into()));
        assert!(s.whole(&slot(Kind::Branch, "linked"), "c1", Some("c3")).is_none());
        // 仅重跑全局审查记的新一条盖过上一条；单文件记录不算
        s.record(whole(slot(Kind::Worktree, "main"), None, "again"));
        s.record(Entry { slot: slot(Kind::Worktree, "main"), left: "c1".into(), ..Default::default() });
        assert_eq!(verdict(s.whole(&slot(Kind::Worktree, "main"), "c1", None)), Some("again".into()));
    }

    #[test]
    fn file_summary_follows_the_exact_block_set() {
        let mut s = Store::open(std::env::temp_dir().join("pushright-ai-test-none.json"));
        let (a, b, c) = (block("f.rs", "a"), block("f.rs", "b"), block("f.rs", "c"));
        let fps = |bs: &[&Block]| bs.iter().map(|b| b.fingerprint.clone()).collect::<Vec<_>>();
        s.put_summary(&[a.clone(), b.clone()], "a and b".into());
        assert_eq!(s.summary(&fps(&[&a, &b])), Some("a and b"));
        // 块变了（多一块、少一块、换了顺序）就没有概览，界面退回各块评注
        assert!(s.summary(&fps(&[&a, &b, &c])).is_none());
        assert!(s.summary(&fps(&[&a])).is_none());
        assert!(s.summary(&fps(&[&b, &a])).is_none());
        // 记忆或历史还引用着这组块时清理不动它，都不引用了才清掉
        let main = slot(Kind::Worktree, "main");
        s.remember(&main, "f.rs", &[a.clone(), b.clone()], None);
        s.prune(now());
        assert_eq!(s.summary(&fps(&[&a, &b])), Some("a and b"));
        s.record(Entry { files: vec![EntryFile { path: "f.rs".into(), blocks: fps(&[&a, &b]) }], ..Default::default() });
        s.remember(&main, "f.rs", &[a.clone(), c.clone()], None);
        s.prune(now());
        assert_eq!(s.summary(&fps(&[&a, &b])), Some("a and b"));
        s.data.history.clear();
        s.prune(now());
        assert!(s.summary(&fps(&[&a, &b])).is_none());
    }

    #[test]
    fn old_top_points_still_load_and_new_entries_do_not_write_them() {
        let dir = std::env::temp_dir().join(format!("pushright-ai-top-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("repo.json");
        // 全局深度审查之前的全量记录：只有 top，块里也没有概览
        std::fs::write(&path, r#"{"blocks":{"fp":{"path":"f.rs","used":1}},"history":[{"at":5,"whole":true,"slot":"branch","left":"c1","right":"c2","files":[{"path":"f.rs","blocks":["fp"]}],"top":[{"path":"f.rs","fingerprint":"fp","level":"contract","text":"keep callers in sync"}]}]}"#).unwrap();
        let mut s = Store::open(path.clone());
        assert!(!path.with_extension("bad").exists());
        let e = s.whole("branch", "c1", Some("c2")).unwrap();
        assert!(e.review.is_none());
        assert_eq!(e.top, vec![TopItem { path: "f.rs".into(), fingerprint: "fp".into(), level: crate::ai::Risk::Contract, text: "keep callers in sync".into() }]);
        assert!(s.summary(&["fp".to_owned()]).is_none());
        s.record(Entry { whole: true, slot: "branch".into(), left: "c1".into(), right: Some("c2".into()), review: Some(GlobalReview { verdict: "ok".into(), ..Default::default() }), ..Default::default() });
        s.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("\"top\"").count(), 1);
        let back = Store::open(path.clone());
        assert_eq!(back.data.history.len(), 2);
        assert_eq!(back.whole("branch", "c1", Some("c2")).and_then(|e| e.review.clone()).map(|r| r.verdict), Some("ok".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_by_slot_survives_save_and_old_layouts_still_load() {
        let dir = std::env::temp_dir().join(format!("pushright-ai-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("repo.json");
        // 最早一版按路径记在 files 里：读进来丢掉记忆，缓存的块还在，文件不当损坏处理
        std::fs::write(&path, r#"{"blocks":{"fp":{"path":"f.rs","used":1}},"files":{"f.rs":{"at":1,"blocks":["fp"]}}}"#).unwrap();
        let mut s = Store::open(path.clone());
        assert!(s.data.blocks.contains_key("fp"));
        assert!(s.data.memory.is_empty());
        let a = block("f.rs", "a");
        let wt = slot(Kind::BranchWorktree, "wt1");
        s.remember(&wt, "f.rs", std::slice::from_ref(&a), None);
        s.save().unwrap();
        let back = Store::open(path.clone());
        assert_eq!(back.file_memory(&wt, "f.rs").map(|m| m.blocks.clone()), Some(vec![a.fingerprint.clone()]));
        assert!(back.file_memory(&slot(Kind::Worktree, "wt1"), "f.rs").is_none());
        assert!(back.file_memory(&slot(Kind::BranchWorktree, "wt2"), "f.rs").is_none());
        assert!(!path.with_extension("bad").exists());

        // 上一版按范围类型记、不分工作树：分支已提交的记忆照用，带工作区的两种分不清是哪个工作树，查不到
        std::fs::write(&path, r#"{"blocks":{"fp":{"path":"f.rs","used":1}},"memory":{"branch":{"f.rs":{"at":1,"blocks":["fp"]}},"worktree":{"f.rs":{"at":1,"blocks":["fp"]}}}}"#).unwrap();
        let s = Store::open(path.clone());
        assert_eq!(s.file_memory(&slot(Kind::Branch, "wt1"), "f.rs").map(|m| m.blocks.clone()), Some(vec!["fp".to_owned()]));
        assert!(s.file_memory(&slot(Kind::Worktree, "wt1"), "f.rs").is_none());
        assert!(!path.with_extension("bad").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_keeps_referenced_and_recent_blocks() {
        let mut s = Store::open(std::env::temp_dir().join("pushright-ai-test-none.json"));
        let now = 100 * 86_400;
        let (old, kept, recent) = (block("f", "old"), block("f", "kept"), block("f", "recent"));
        for (b, used) in [(&old, 0), (&kept, 0), (&recent, now - 86_400)] {
            s.put("f", b, Analysis::default());
            s.data.blocks.get_mut(&b.fingerprint).unwrap().used = used;
        }
        s.set_mark(&old.fingerprint, MarkStatus::Reviewed, String::new());
        for i in 0..(MAX_HISTORY + 5) {
            s.record(Entry { at: i as i64, files: vec![EntryFile { path: "f".into(), blocks: if i == MAX_HISTORY + 4 { vec![kept.fingerprint.clone()] } else { vec![] } }], ..Default::default() });
        }
        s.prune(now);
        assert_eq!(s.data.history.len(), MAX_HISTORY);
        assert!(s.data.blocks.contains_key(&kept.fingerprint));
        assert!(s.data.blocks.contains_key(&recent.fingerprint));
        assert!(!s.data.blocks.contains_key(&old.fingerprint));
        assert!(s.data.marks.is_empty());
    }
}
