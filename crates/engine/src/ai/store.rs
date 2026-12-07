//! 每个仓库一份 AI 审查数据（应用数据目录里的一个 JSON，不碰工作区）：
//! - 块级缓存：指纹 → 评注和块的原文。同一块在哪种审查范围下出现都直接复用，界面语言不进指纹
//! - 文件记忆：按「范围类型 + 路径」记每个文件上次分析时的块指纹和「上次风险修了没有」，下次只改了几块时带给模型做增量更新；
//!   工作区那次的结论不带进分支对比，反过来也一样
//! - 人工标记：每块「已审核 / 需 AI 复核」和一句批注
//! - 仓库规范摘要：规范文件的哈希变了就重新提炼
//! - 审查历史：最近 30 次；超过 14 天没用到、也没有历史或记忆引用的块自动清掉

use super::scope::{Block, Kind, Scope};
use super::{now, sha1, Analysis, Followup, TopItem};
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
    /// 全量分析（否则是单文件）
    pub whole: bool,
    pub scope: Scope,
    pub left: String,
    pub right: Option<String>,
    pub files: Vec<EntryFile>,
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
    /// 范围类型 → 路径 → 文件记忆。旧版按路径记的 `files` 读的时候直接丢掉
    pub memory: HashMap<Kind, HashMap<String, FileMemory>>,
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

impl Store {
    /// `dir` 里这个仓库的那份：按共用的 Git 目录取名，同一仓库的各个工作树共用
    pub fn for_repo(dir: &Path, repo: &Repo) -> Arc<Mutex<Store>> {
        let common = repo.git_dirs().1.to_lowercase().replace('\\', "/");
        Store::shared(dir.join(format!("{}.json", &sha1(common.as_bytes())[..16])))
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
        let remembered = d.memory.values().flat_map(|files| files.values().flat_map(|m| &m.blocks));
        let referenced: HashSet<&String> = d.history.iter().flat_map(|e| e.files.iter().flat_map(|f| &f.blocks)).chain(remembered).collect();
        let stale: Vec<String> = d.blocks.iter().filter(|(k, b)| b.used < now - BLOCK_TTL && !referenced.contains(k)).map(|(k, _)| k.clone()).collect();
        for k in stale {
            d.blocks.remove(&k);
        }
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

    pub fn mark(&self, fingerprint: &str) -> Mark {
        self.data.marks.get(fingerprint).cloned().unwrap_or_default()
    }

    pub fn set_mark(&mut self, fingerprint: &str, status: MarkStatus, note: String) {
        self.data.marks.insert(fingerprint.to_owned(), Mark { status, note });
    }

    /// 这种范围下这个文件上次分析时记下的
    pub fn file_memory(&self, kind: Kind, path: &str) -> Option<&FileMemory> {
        self.data.memory.get(&kind)?.get(path)
    }

    /// 文件的增量记忆：同一种范围下上次分析过、这次不在了（被改掉）的块的结论，加上上次那些块上「需 AI 复核」的批注
    pub fn memory(&self, kind: Kind, path: &str, current: &[Block]) -> Option<super::prompt::Memory> {
        let m = self.file_memory(kind, path)?;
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
    pub fn remember(&mut self, kind: Kind, path: &str, blocks: &[Block], previous: Option<Vec<Followup>>) {
        let keep = previous.unwrap_or_else(|| self.file_memory(kind, path).map(|m| m.previous.clone()).unwrap_or_default());
        self.data.memory.entry(kind).or_default().insert(path.to_owned(), FileMemory { at: now(), blocks: blocks.iter().map(|b| b.fingerprint.clone()).collect(), previous: keep });
    }

    /// 「看上次评注」：历史里这个文件最近一次块和现在不一样的记录（块完全相同的那些就是现在这份评注，跳过）
    pub fn last_for(&self, path: &str, current: &[Block]) -> Option<(&Entry, &EntryFile)> {
        let now_set: HashSet<&String> = current.iter().map(|b| &b.fingerprint).collect();
        self.data.history.iter().rev().find_map(|e| e.files.iter().find(|f| f.path == path && f.blocks.iter().collect::<HashSet<_>>() != now_set).map(|f| (e, f)))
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
        s.remember(Kind::Worktree, "f.rs", &[a.clone(), b.clone()], None);
        s.set_mark(&a.fingerprint, MarkStatus::Recheck, "look again".into());
        // 这次 a 没变，b 改成了 c
        let m = s.memory(Kind::Worktree, "f.rs", &[a.clone(), c.clone()]).unwrap();
        assert_eq!(m.blocks.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["B"]);
        assert_eq!(m.notes, ["A — look again"]);
        assert!(s.memory(Kind::Worktree, "other.rs", &[]).is_none());
        // 换一种范围：工作区那次的结论和批注都不带过去
        assert!(s.memory(Kind::Branch, "f.rs", &[a.clone(), c.clone()]).is_none());
        assert!(s.file_memory(Kind::BranchWorktree, "f.rs").is_none());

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
    fn memory_by_kind_survives_save_and_old_files_field_is_dropped() {
        let dir = std::env::temp_dir().join(format!("pushright-ai-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("repo.json");
        // 旧版的文件记忆按路径记在 files 里：读进来丢掉记忆，缓存的块还在，文件不当损坏处理
        std::fs::write(&path, r#"{"blocks":{"fp":{"path":"f.rs","used":1}},"files":{"f.rs":{"at":1,"blocks":["fp"]}}}"#).unwrap();
        let mut s = Store::open(path.clone());
        assert!(s.data.blocks.contains_key("fp"));
        assert!(s.data.memory.is_empty());
        let a = block("f.rs", "a");
        s.remember(Kind::BranchWorktree, "f.rs", std::slice::from_ref(&a), None);
        s.save().unwrap();
        let back = Store::open(path.clone());
        assert_eq!(back.file_memory(Kind::BranchWorktree, "f.rs").map(|m| m.blocks.clone()), Some(vec![a.fingerprint.clone()]));
        assert!(back.file_memory(Kind::Worktree, "f.rs").is_none());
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
