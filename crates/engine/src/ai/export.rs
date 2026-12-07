//! 给外部 AI CLI 读的复核文件 `.ai-review/current.md`：先列「需 AI 复核」的块和人工批注，再列这次范围里的全部评注。
//! 第一次写时把 `/.ai-review/` 加进 `info/exclude`（关联工作树里是主仓库那份），`git status` 保持干净。

use super::prompt::Lang;
use super::scope::ScopeFile;
use super::store::{MarkStatus, Store};
use super::{Analysis, Risk};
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
    marks: [&'static str; 3],
    levels: [&'static str; 4],
}

const ZH: Words = Words {
    title: "AI 审查结果",
    intro: "PushRight 的 AI 审查写出的文件，供 AI 编码工具读取后回修。「需 AI 复核」一节是开发者点名要再看的块和批注。",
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
    marks: ["未标记", "已审核", "需 AI 复核"],
    levels: ["高", "中", "需留意契约", "低"],
};

const EN: Words = Words {
    title: "AI review",
    intro: "Written by PushRight's AI review for AI coding tools to read and fix. The \"Needs AI re-check\" section lists the blocks and notes the developer flagged.",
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
    marks: ["Not marked", "Reviewed", "Needs AI re-check"],
    levels: ["High", "Medium", "Contract", "Low"],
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

/// `files` 是当前范围里的文件，`scope` 是界面上显示的范围说明
pub fn render(store: &Store, files: &[ScopeFile], scope: &str, lang: Lang) -> String {
    let w = if lang == Lang::Zh { &ZH } else { &EN };
    let mut out = vec![format!("# {}", w.title), String::new(), w.intro.to_owned(), String::new(), format!("{}: {scope}", w.scope), String::new()];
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
