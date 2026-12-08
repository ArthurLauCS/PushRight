//! 给外部 AI CLI 读的复核文件 `.ai-review/current.md`：范围有全局深度审查时先列高 / 中 / 契约级的跨文件发现，
//! 再列「需 AI 复核」的块和人工批注，最后是这次范围里的全部评注。
//! 第一次写时把 `/.ai-review/` 加进 `info/exclude`（关联工作树里是主仓库那份），`git status` 保持干净。

use super::prompt::Lang;
use super::scope::{Block, ScopeFile};
use super::store::{MarkStatus, Store};
use super::{Analysis, Finding, GlobalReview, Place, Risk};
use crate::{decode, err, Repo, Result};
use std::path::PathBuf;

const DIR: &str = ".ai-review";
const RULE: &str = "/.ai-review/";

struct Words {
    title: &'static str,
    intro: &'static str,
    scope: &'static str,
    recheck: &'static str,
    all: &'static str,
    none: &'static str,
    at: &'static str,
    status: &'static str,
    note: &'static str,
    risks: &'static str,
    no_risks: &'static str,
    why: &'static str,
    details: &'static str,
    before: &'static str,
    cross: &'static str,
    impact: &'static str,
    advice: &'static str,
    places: &'static str,
    marks: [&'static str; 3],
    levels: [&'static str; 4],
    dimensions: [&'static str; 5],
}

const ZH: Words = Words {
    title: "AI 审查结果",
    intro: "PushRight 的 AI 审查写出的文件，供 AI 编码工具读取后回修。「跨文件发现」是全局深度审查找出的高 / 中 / 契约级问题，「需 AI 复核」一节是开发者点名要再看的块和批注。",
    scope: "审查范围",
    recheck: "需 AI 复核",
    all: "全部评注",
    none: "（还没有分析过的块）",
    at: "位置",
    status: "状态",
    note: "批注",
    risks: "风险",
    no_risks: "没有发现明显风险",
    why: "为什么改",
    details: "逐点拆解",
    before: "改之前",
    cross: "跨文件发现",
    impact: "影响",
    advice: "建议处理",
    places: "涉及位置",
    marks: ["未标记", "已审核", "需 AI 复核"],
    levels: ["高", "中", "需留意契约", "低"],
    dimensions: ["跨文件逻辑与数据流", "接口、契约与持久化兼容", "异常、边界与并发安全", "架构职责与仓库规范", "测试与验证缺口"],
};

const EN: Words = Words {
    title: "AI review",
    intro: "Written by PushRight's AI review for AI coding tools to read and fix. \"Cross-file findings\" are the high, medium and contract issues from the global review; the \"Needs AI re-check\" section lists the blocks and notes the developer flagged.",
    scope: "Scope",
    recheck: "Needs AI re-check",
    all: "All notes",
    none: "(no analyzed blocks yet)",
    at: "Where",
    status: "Status",
    note: "Note",
    risks: "Risks",
    no_risks: "No obvious risks found",
    why: "Why",
    details: "Details",
    before: "Before",
    cross: "Cross-file findings",
    impact: "Impact",
    advice: "Fix",
    places: "Where",
    marks: ["Not marked", "Reviewed", "Needs AI re-check"],
    levels: ["High", "Medium", "Contract", "Low"],
    dimensions: ["Cross-file logic and data flow", "Interfaces, contracts and saved data", "Errors, edge cases and concurrency", "Responsibilities and repo conventions", "Testing gaps"],
};

/// AI 写的字收成一行，免得里面的换行变成新的标题或列表项
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn level(w: &Words, r: Risk) -> &'static str {
    w.levels[r.index()]
}

fn block_md(w: &Words, out: &mut Vec<String>, path: &str, range: &str, a: &Analysis, status: MarkStatus, note: &str) {
    let risk = a.risk().map(|r| format!(" [{}]", level(w, r))).unwrap_or_default();
    out.push(format!("#### {} · {}{risk}", path, one_line(&a.title)));
    out.push(String::new());
    out.push(format!("- {}: `{path}:{range}`", w.at));
    out.push(format!("- {}: {}", w.status, w.marks[status as usize]));
    if !note.trim().is_empty() {
        out.push(format!("- {}: {}", w.note, one_line(note)));
    }
    out.push(format!("- {}:", w.risks));
    if a.risks.is_empty() {
        out.push(format!("  - {}", w.no_risks));
    }
    for r in &a.risks {
        out.push(format!("  - [{}] {}", level(w, r.level), one_line(&r.text)));
    }
    out.push(format!("- {}:", w.why));
    for x in &a.why {
        out.push(format!("  - {}", one_line(x)));
    }
    if !a.details.is_empty() {
        out.push(format!("- {}:", w.details));
        for d in &a.details {
            let head = [if d.at.is_empty() { String::new() } else { format!("`{}`", one_line(&d.at).replace('`', "'")) }, if d.source.is_empty() { String::new() } else { format!("[{}]", one_line(&d.source)) }].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            let body = [one_line(&d.what), one_line(&d.reason)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" — ");
            out.push(format!("  - {}{body}", if head.is_empty() { String::new() } else { format!("{head}: ") }));
        }
    }
    out.push(format!("- {}: {}", w.before, one_line(&a.before)));
    out.push(String::new());
}

/// 发现指向的块在哪几行：先在当前范围里找，范围里已经没有（文件又改了）就用缓存里的原文，都没有只写路径
fn place_md(store: &Store, files: &[ScopeFile], p: &Place) -> String {
    let current = files.iter().filter(|f| f.path == p.path).flat_map(|f| &f.blocks).find(|b| b.fingerprint == p.fingerprint).map(Block::range);
    let cached = || store.data.blocks.get(&p.fingerprint).map(|b| Block::known(b.header.clone(), b.lines.clone(), p.fingerprint.clone()).range());
    match current.or_else(cached) {
        Some(range) => format!("`{}:{range}`", p.path),
        None => format!("`{}`", p.path),
    }
}

fn finding_md(w: &Words, out: &mut Vec<String>, store: &Store, files: &[ScopeFile], f: &Finding) {
    out.push(format!("#### [{}] {} · {}", level(w, f.level), w.dimensions[f.dimension.index()], one_line(&f.title)));
    out.push(String::new());
    if !f.impact.is_empty() {
        out.push(format!("- {}: {}", w.impact, one_line(&f.impact)));
    }
    if !f.advice.is_empty() {
        out.push(format!("- {}: {}", w.advice, one_line(&f.advice)));
    }
    if !f.places.is_empty() {
        out.push(format!("- {}: {}", w.places, f.places.iter().map(|p| place_md(store, files, p)).collect::<Vec<_>>().join(", ")));
    }
    out.push(String::new());
}

/// `files` 是当前范围里的文件，`scope` 是界面上显示的范围说明，`review` 是这个范围最近一次的全局深度审查
pub fn render(store: &Store, files: &[ScopeFile], scope: &str, review: Option<&GlobalReview>, lang: Lang) -> String {
    let w = if lang == Lang::Zh { &ZH } else { &EN };
    let mut out = vec![format!("# {}", w.title), String::new(), w.intro.to_owned(), String::new(), format!("{}: {scope}", w.scope), String::new()];
    let mut cross: Vec<&Finding> = review.map(|r| r.findings.iter().filter(|f| f.level != Risk::Low).collect()).unwrap_or_default();
    cross.sort_by_key(|f| f.level);
    if !cross.is_empty() {
        out.push(format!("## {} ({})", w.cross, cross.len()));
        out.push(String::new());
        for f in cross {
            finding_md(w, &mut out, store, files, f);
        }
    }
    let analyzed: Vec<(&ScopeFile, &super::scope::Block, &Analysis)> = files.iter().flat_map(|f| f.blocks.iter().filter_map(move |b| store.analysis(&b.fingerprint).map(|a| (f, b, a)))).collect();
    let recheck: Vec<_> = analyzed.iter().filter(|(_, b, _)| store.mark(&b.fingerprint).status == MarkStatus::Recheck).collect();
    if !recheck.is_empty() {
        out.push(format!("## {} ({})", w.recheck, recheck.len()));
        out.push(String::new());
        for (f, b, a) in &recheck {
            let m = store.mark(&b.fingerprint);
            block_md(w, &mut out, &f.path, &b.range(), a, m.status, &m.note);
        }
    }
    out.push(format!("## {}", w.all));
    out.push(String::new());
    if analyzed.is_empty() {
        out.push(w.none.to_owned());
    }
    for (f, b, a) in &analyzed {
        let m = store.mark(&b.fingerprint);
        block_md(w, &mut out, &f.path, &b.range(), a, m.status, &m.note);
    }
    out.join("\n")
}

/// 写出（覆盖）`.ai-review/current.md`，返回它的完整路径
pub fn write(repo: &Repo, text: &str) -> Result<PathBuf> {
    exclude(repo)?;
    let dir = repo.path.join(DIR);
    std::fs::create_dir_all(&dir).map_err(err)?;
    let file = dir.join("current.md");
    std::fs::write(&file, text).map_err(err)?;
    Ok(file)
}

/// `/.ai-review/` 不在 `info/exclude` 里就加上
fn exclude(repo: &Repo) -> Result<()> {
    let rel = decode(&repo.git(&["rev-parse", "--git-path", "info/exclude"])?).trim().to_owned();
    let path = repo.path.join(&rel);
    let current = std::fs::read(&path).map(|b| decode(&b)).unwrap_or_default();
    if current.lines().any(|l| matches!(l.trim(), RULE | ".ai-review/" | ".ai-review" | "/.ai-review")) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let sep = if current.is_empty() || current.ends_with('\n') { "" } else { "\n" };
    std::fs::write(&path, format!("{current}{sep}{RULE}\n")).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::Dimension;

    #[test]
    fn cross_file_findings_lead_the_file_without_low_ones() {
        let mut store = Store::open(std::env::temp_dir().join("pushright-ai-test-none.json"));
        let now_block = Block::new("a.rs", "@@ -1 +4,2 @@".into(), vec!["+x".into(), "+y".into()]);
        let gone = Block::new("b.rs", "@@ -7 +7 @@".into(), vec!["-old".into(), "+new".into()]);
        store.put("a.rs", &now_block, Analysis { title: "adds x".into(), ..Default::default() });
        store.put("b.rs", &gone, Analysis::default());
        let files = vec![ScopeFile { path: "a.rs".into(), status: 'M', blocks: vec![now_block.clone()], ..Default::default() }];
        let place = |path: &str, b: &Block| Place { path: path.into(), fingerprint: b.fingerprint.clone() };
        let finding = |level, title: &str, places| Finding { level, dimension: Dimension::Contract, title: title.into(), impact: "old saves fail".into(), advice: "bump the version".into(), places };
        let review = GlobalReview {
            findings: vec![
                finding(Risk::Contract, "callers", vec![]),
                finding(Risk::Low, "tiny", vec![place("a.rs", &now_block)]),
                finding(Risk::High, "saves", vec![place("a.rs", &now_block), place("b.rs", &gone), Place { path: "c.rs".into(), fingerprint: "none".into() }]),
            ],
            ..Default::default()
        };
        let text = render(&store, &files, "scope", Some(&review), Lang::En);
        let cross = text.find("## Cross-file findings (2)").unwrap();
        // 高的排在契约前面，低的不写；位置先找当前范围，再找缓存，都没有只写路径
        assert!(text.contains("#### [High] Interfaces, contracts and saved data · saves\n\n- Impact: old saves fail\n- Fix: bump the version\n- Where: `a.rs:L4-L5`, `b.rs:L7`, `c.rs`"));
        assert!(text.find("· saves").unwrap() < text.find("· callers").unwrap());
        assert!(!text.contains("tiny"));
        assert!(cross < text.find("## All notes").unwrap());
        assert!(!render(&store, &files, "scope", None, Lang::En).contains("## Cross-file"));
    }
}
