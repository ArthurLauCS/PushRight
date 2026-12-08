//! 提示词和回复解析。评注四段式：改之前为什么这么写、为什么改和前后区别、逐点拆解（含格式 / 注释 / 类型 / 死代码清理和依据）、
//! 可能产生的新 Bug 和边界（高 / 中 / 需留意契约 / 低）。要大白话，不许空洞的 AI 黑话。

use super::backend::extract_json;
use super::scope::Block;
use super::{Analysis, Detail, Followup, Risk, RiskItem, TopItem};
use crate::Result;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Zh,
    En,
}

/// 一个块在提示词里最多放这么多行；压缩过的单行文件每行也截断
const MAX_BLOCK_LINES: usize = 300;
const MAX_LINE_CHARS: usize = 400;

fn lang_rule(lang: Lang) -> &'static str {
    match lang {
        Lang::Zh => "Write every text field in Simplified Chinese.\n\
Explain everything in super plain, everyday language that a brand-new junior programmer can understand on the first read.\n\
Use concrete domain terms matching the repo (for games: 玩家登录、领取奖励、背包满了、掉线重连、配置表填错、存盘/读档; for apps and services: 用户点击、表单提交、接口超时、缓存过期). Always explain what happens at runtime FIRST, and put code identifiers in backticks only as pointers.\n\
STRICTLY FORBID hollow AI buzzwords and empty jargon: NEVER write phrases like 提升可维护性/可读性/健壮性/内聚性、降低耦合度、收敛边界、对齐契约、防御性编程、单一职责、状态流转、增强幂等性、消除写放大 without turning them into concrete, observable behavior (say \"玩家连点两次领奖不会把同一份奖励发两遍\" instead of \"保证幂等性\"; say \"以前每改一项设置就写一次磁盘，改 7 项写 7 次；现在最后只写 1 次\" instead of \"降低写放大\").",
        Lang::En => "Write every text field in English: plain, everyday wording a junior developer understands on the first read.\n\
Use concrete product / game terms matching the repo (what happens to the player, user or server before vs after). Put code identifiers in backticks only as pointers.\n\
STRICTLY AVOID hollow buzzwords (\"improves maintainability/cohesion/robustness\", \"reduces coupling\", \"aligns contracts\", \"ensures idempotency\") unless you state the exact concrete runtime behavior.",
    }
}

pub fn analysis_system(lang: Lang) -> String {
    let limit = match lang {
        Lang::Zh => "at most 28 Chinese characters",
        Lang::En => "at most 64 characters",
    };
    [
        "You review code changes for a developer who writes code with AI tools and wants to understand EVERY single edit before committing, even tiny formatting or style tweaks.",
        "Answer from the diff first. If you have read-only file/search tools, open a file only when a change cannot be explained without it (to confirm a rule name, or what a direct caller expects), at most 3 lookups for the whole reply; every lookup makes the developer wait. When a conventions summary is given below, trust it and do not re-read rule files. NEVER invent a rule or skill name you did not actually see.",
        "For each change block, write:",
        "- before: why the old code was written that way and how it behaved in practice. Infer it from the code; when the developer background note explains it, use that and set basis to \"background\", otherwise \"code\". For a block that only adds code, say what was missing or how things worked before.",
        "- why: 1-4 plain-language bullets on what problem this block solves and the concrete difference before vs after (from the player / user / server perspective).",
        "- details: a FINE-GRAINED list covering EVERY visible edit in the block. Do NOT skip small changes: every logic tweak, return-value change, type annotation, rename, removed check or dead code, comment change and pure formatting change (line wrap, quotes, indentation) gets its own entry:",
        "  * where: short locator such as `FileName.ext:L42` or `funcName`",
        "  * what: plain description of what changed (old -> new); if runtime behavior did not change at all, say so explicitly",
        "  * reason: novice-friendly explanation of WHY this exact line changed (what breaks without it, or why this style is preferred)",
        "  * source: the concrete basis: the exact verified rule / skill / formatter config, or the language idiom (e.g. \"Rust 惯例写法\", match the file language), \"修 Bug 必需\", \"按需求改动\", \"清理无用代码\", \"补齐类型标注\", \"顺手格式整理\". Never guess an unverified rule name.",
        "- risks: 0-3 concrete new bugs or edge cases this exact change may introduce, each with a level: \"high\" (likely bug or data loss), \"medium\" (a real edge case worth a test), \"contract\" (callers, config tables, API, data or file formats elsewhere must stay in sync), \"low\" (minor). Explain the exact failure scenario in plain words; no generic advice; an empty list is fine.",
        &format!("- title: plain-language headline of what the block does ({limit})."),
        "Also write fileSummary: 1-2 plain sentences on what the change to the WHOLE file does, covering the blocks below and the already-reviewed blocks listed for this file. Put code in backticks; you may mark 1-2 key words with **bold**; no HTML tags.",
        "When an earlier review of this file is given, update it instead of starting over: reuse what still holds, and in \"previous\" say for EACH earlier risk whether the current code fixed it (fixed true/false) with one plain sentence why.",
        lang_rule(lang),
        "Reply with JSON only, no prose outside the JSON:",
        "{\"fileSummary\":\"\",\"blocks\":[{\"id\":\"b1\",\"title\":\"\",\"basis\":\"code\",\"before\":\"\",\"why\":[\"\"],\"details\":[{\"where\":\"\",\"what\":\"\",\"reason\":\"\",\"source\":\"\"}],\"risks\":[{\"level\":\"low\",\"text\":\"\"}]}],\"previous\":[{\"risk\":\"\",\"fixed\":true,\"note\":\"\"}]}",
    ]
    .join("\n")
}

fn clip_line(l: &str) -> String {
    if l.chars().count() <= MAX_LINE_CHARS {
        return l.to_owned();
    }
    let n = l.chars().count() - MAX_LINE_CHARS;
    format!("{} ... ({n} more chars)", l.chars().take(MAX_LINE_CHARS).collect::<String>())
}

/// 文件上次的精简记忆：上次那些现在已经变了的块的结论和风险，加上人工「需 AI 复核」的批注
#[derive(Default, Clone, Debug)]
pub struct Memory {
    pub blocks: Vec<(String, Analysis)>,
    pub notes: Vec<String>,
}

impl Memory {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.notes.is_empty()
    }
}

pub struct FileInput<'a> {
    pub path: &'a str,
    /// 'A' 'M' 'D' 'R' '?' 之类
    pub status: char,
    pub old_path: Option<&'a str>,
    pub blocks: Vec<(String, &'a Block)>,
    /// 这个文件里命中缓存、这次不重审的块的标题：写全文概览时要算上它们
    pub reviewed: Vec<String>,
}

fn status_word(f: &FileInput) -> String {
    match f.status {
        '?' => "new untracked file".into(),
        'A' => "added".into(),
        'D' => "deleted".into(),
        'R' => format!("renamed from {}", f.old_path.unwrap_or("?")),
        _ => "modified".into(),
    }
}

pub fn analysis_user(file: &FileInput, background: &str, conventions: &str, memory: &Memory) -> String {
    let mut out = Vec::new();
    out.push(format!("Developer background note: {}", if background.trim().is_empty() { "(none)" } else { background.trim() }));
    out.push(String::new());
    if !conventions.trim().is_empty() {
        out.push("Repository conventions summary (already checked; do not re-read these files unless something is missing):".into());
        out.push(conventions.trim().to_owned());
        out.push(String::new());
    }
    if !memory.is_empty() {
        out.push("Earlier review of this file (those blocks have changed since; update the conclusions):".into());
        for (title, a) in &memory.blocks {
            out.push(format!("- Earlier block: {title}"));
            for w in a.why.iter().take(2) {
                out.push(format!("  why: {w}"));
            }
            for r in &a.risks {
                out.push(format!("  earlier risk [{}]: {}", r.level.key(), r.text));
            }
        }
        for n in &memory.notes {
            out.push(format!("- Reviewer asked the AI to re-check: {n}"));
        }
        out.push(String::new());
    }
    out.push(format!("File: {} ({})", file.path, status_word(file)));
    if !file.reviewed.is_empty() {
        out.push("Already-reviewed blocks of this file (unchanged, not shown; count them in fileSummary only):".into());
        out.extend(file.reviewed.iter().map(|t| format!("- {t}")));
    }
    out.push(String::new());
    for (id, b) in &file.blocks {
        out.push(format!("### Block {id}"));
        out.push(b.header.clone());
        for l in b.lines.iter().take(MAX_BLOCK_LINES) {
            out.push(clip_line(l));
        }
        if b.lines.len() > MAX_BLOCK_LINES {
            out.push(format!("... ({} more lines not shown)", b.lines.len() - MAX_BLOCK_LINES));
        }
        out.push(String::new());
    }
    out.join("\n")
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().map(s).filter(|x| !x.is_empty()).collect(),
        other => Some(s(other)).filter(|x| !x.is_empty()).into_iter().collect(),
    }
}

pub struct Reply {
    pub blocks: HashMap<String, Analysis>,
    pub previous: Vec<Followup>,
    /// 全文修改概览；模型没写时为空
    pub summary: String,
}

/// 回复里的块按 id 对回去；回复漏掉的块不在结果里
pub fn parse_analysis(reply: &str) -> Result<Reply> {
    let v = extract_json(reply)?;
    let raw = v["blocks"].as_array().cloned().unwrap_or_default();
    let mut blocks = HashMap::new();
    for b in raw {
        let id = s(&b["id"]);
        if id.is_empty() {
            continue;
        }
        let risks = b["risks"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| if r.is_string() { RiskItem { level: Risk::Low, text: s(r) } } else { RiskItem { level: Risk::parse(&s(&r["level"])), text: s(&r["text"]) } })
                    .filter(|r| !r.text.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let details = b["details"]
            .as_array()
            .map(|a| a.iter().map(|d| Detail { at: s(&d["where"]), what: s(&d["what"]), reason: s(&d["reason"]), source: s(&d["source"]) }).filter(|d| !d.what.is_empty() || !d.reason.is_empty()).collect())
            .unwrap_or_default();
        let basis = if s(&b["basis"]) == "background" { "background" } else { "code" }.to_owned();
        blocks.insert(id, Analysis { title: s(&b["title"]), basis, before: s(&b["before"]), why: list(&b["why"]), details, risks });
    }
    if blocks.is_empty() {
        return Err(format!("PR_AI_BAD_REPLY: {}", reply.chars().take(160).collect::<String>()));
    }
    let previous = v["previous"]
        .as_array()
        .map(|a| a.iter().map(|p| Followup { risk: s(&p["risk"]), fixed: p["fixed"].as_bool().unwrap_or(false), note: s(&p["note"]) }).filter(|p| !p.risk.is_empty()).collect())
        .unwrap_or_default();
    Ok(Reply { blocks, previous, summary: s(&v["fileSummary"]) })
}

pub fn summary_system(lang: Lang, max: usize) -> String {
    let len = match lang {
        Lang::Zh => "at most 68 Chinese characters",
        Lang::En => "at most 140 characters",
    };
    [
        format!("From the reviewed changes below, pick at most {max} things the developer should look at before committing, most important first."),
        "Prefer high and contract risks; merge duplicates; skip changes with nothing worth attention.".into(),
        format!("Each text names the concrete runtime problem in plain words ({len})."),
        lang_rule(lang).into(),
        "Reply with JSON only: {\"top\":[{\"block\":\"c2\",\"level\":\"high\",\"text\":\"\"}]}".into(),
    ]
    .join("\n")
}

/// 全量分析的要点：每块一行标题加风险
pub fn summary_user(items: &[(String, String, Analysis)]) -> String {
    items
        .iter()
        .map(|(key, path, a)| {
            let risks: Vec<String> = a.risks.iter().map(|r| format!("  - [{}] {}", r.level.key(), r.text)).collect();
            format!("[{key}] {path}: {}\n{}", a.title, if risks.is_empty() { "  - (no risks)".to_owned() } else { risks.join("\n") })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `keys`：要点里的块号 → (路径, 指纹)
pub fn parse_summary(reply: &str, keys: &HashMap<String, (String, String)>, max: usize) -> Result<Vec<TopItem>> {
    let v = extract_json(reply)?;
    let mut out = Vec::new();
    for it in v["top"].as_array().cloned().unwrap_or_default() {
        let key = s(&it["block"]).trim_matches(['[', ']']).to_owned();
        let text = s(&it["text"]);
        if let (Some((path, fp)), false) = (keys.get(&key), text.is_empty()) {
            out.push(TopItem { path: path.clone(), fingerprint: fp.clone(), level: Risk::parse(&s(&it["level"])), text });
        }
        if out.len() >= max {
            break;
        }
    }
    Ok(out)
}

/// 仓库里的规范来源：格式化 / lint 配置原文（小文件）、规则和技能文件（路径 + 截断的内容），以及它们整体的哈希
#[derive(Default, Debug)]
pub struct RepoRules {
    pub formatters: Vec<(String, String)>,
    pub rules: Vec<(String, String)>,
    pub hash: String,
}

const FORMATTER_FILES: [&str; 12] = ["stylua.toml", ".stylua.toml", ".editorconfig", ".prettierrc", ".prettierrc.json", ".prettierrc.yml", "rustfmt.toml", ".rustfmt.toml", ".luau-lsp.json", "selene.toml", ".eslintrc.json", "biome.json"];
const RULE_FILES: [&str; 6] = ["AGENTS.md", "CLAUDE.md", "GEMINI.md", "PROJECT_RULES.md", "CONTRIBUTING.md", ".github/copilot-instructions.md"];
const SKILL_DIRS: [&str; 5] = [".claude/skills", ".cursor/rules", ".codex/skills", ".github/instructions", ".gemini/rules"];
const MAX_FORMATTER_BYTES: u64 = 4096;
const MAX_RULE_ENTRIES: usize = 60;
const MAX_RULE_BYTES: u64 = 256 << 10;

fn skill_files(root: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
    if depth > 2 || out.len() >= MAX_RULE_ENTRIES {
        return;
    }
    let Ok(dir) = std::fs::read_dir(root.join(rel)) else { return };
    let mut entries: Vec<_> = dir.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if out.len() >= MAX_RULE_ENTRIES {
            break;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let child = format!("{rel}/{name}");
        // symlink_metadata：链接可能指到仓库外，内容会进提示词
        match e.path().symlink_metadata() {
            Ok(m) if m.is_file() && [".md", ".mdc", ".txt", ".json"].iter().any(|x| name.to_lowercase().ends_with(x)) => out.push(child),
            Ok(m) if m.is_dir() && !name.starts_with('.') => skill_files(root, &child, depth + 1, out),
            _ => {}
        }
    }
}

/// 读规范来源（只读）。没有任何规范文件时 hash 为空
pub fn repo_rules(root: &Path) -> RepoRules {
    let mut r = RepoRules::default();
    let read = |rel: &str, limit: u64| -> Option<String> {
        let m = root.join(rel).symlink_metadata().ok()?;
        (m.is_file() && m.len() > 0 && m.len() <= limit).then(|| std::fs::read(root.join(rel)).ok()).flatten().map(|b| crate::decode(&b))
    };
    for rel in FORMATTER_FILES {
        if let Some(text) = read(rel, MAX_FORMATTER_BYTES) {
            r.formatters.push((rel.to_owned(), text.trim().to_owned()));
        }
    }
    let mut names: Vec<String> = RULE_FILES.iter().map(|s| s.to_string()).collect();
    for dir in SKILL_DIRS {
        skill_files(root, dir, 0, &mut names);
    }
    for rel in names {
        if let Some(text) = read(&rel, MAX_RULE_BYTES) {
            r.rules.push((rel, text));
        }
    }
    if r.formatters.is_empty() && r.rules.is_empty() {
        return r;
    }
    let mut all = String::new();
    for (path, text) in r.formatters.iter().chain(&r.rules) {
        all.push_str(path);
        all.push('\0');
        all.push_str(text);
        all.push('\0');
    }
    r.hash = super::sha1(all.as_bytes());
    r
}

pub fn conventions_system(lang: Lang, can_read: bool) -> String {
    let how = if can_read {
        "Open and read the rule, skill and formatter files listed below (read-only; skip ones clearly unrelated to code style or review)."
    } else {
        "The rule, skill and formatter files are included below."
    };
    [
        "You prepare a short conventions summary that a code reviewer will reuse for every later review of this repository, so the files need not be read again.",
        how,
        "Write at most 20 terse bullets covering: code style and formatting rules, naming, comment language and style, testing expectations, forbidden patterns, and any rule a reviewer would cite as the reason for an edit. Name the file each bullet comes from, e.g. \"(AGENTS.md)\".",
        lang_rule(lang),
        "Reply with JSON only: {\"summary\":\"- bullet\\n- bullet\"}",
    ]
    .join("\n")
}

pub fn conventions_user(rules: &RepoRules, inline_rules: bool) -> String {
    let mut out = Vec::new();
    for (path, text) in &rules.formatters {
        out.push(format!("Formatter / lint config `{path}`:\n```\n{text}\n```"));
    }
    if inline_rules {
        // HTTP 后端读不了文件：规则原文截断后放进来，总量有上限
        let mut budget = 40_000usize;
        for (path, text) in &rules.rules {
            if budget == 0 {
                out.push(format!("Rule file `{path}` (omitted, too much text)"));
                continue;
            }
            let take: String = text.chars().take(budget.min(8_000)).collect();
            budget = budget.saturating_sub(take.chars().count());
            out.push(format!("Rule file `{path}`:\n```\n{take}\n```"));
        }
    } else {
        out.push("Rule / skill files:".into());
        out.extend(rules.rules.iter().map(|(p, _)| format!("- {p}")));
    }
    out.join("\n\n")
}

pub fn parse_conventions(reply: &str) -> String {
    match extract_json(reply) {
        Ok(v) => s(&v["summary"]),
        Err(_) => reply.trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blocks_and_followups() {
        let reply = r#"Here: {"blocks":[{"id":"b1","title":"T","before":"old","why":"one","details":[{"where":"a.rs:L1","what":"w","reason":"","source":"s"},{"where":"x"}],"risks":[{"level":"高","text":"boom"},"plain",{"level":"low","text":""}]},{"title":"no id"}],"previous":[{"risk":"r","fixed":true,"note":"n"},{"risk":""}]}"#;
        let r = parse_analysis(reply).unwrap();
        let a = &r.blocks["b1"];
        assert_eq!((a.title.as_str(), a.basis.as_str(), a.why.len(), a.details.len()), ("T", "code", 1, 1));
        assert_eq!(a.risks, vec![RiskItem { level: Risk::High, text: "boom".into() }, RiskItem { level: Risk::Low, text: "plain".into() }]);
        assert_eq!(r.previous, vec![Followup { risk: "r".into(), fixed: true, note: "n".into() }]);
        assert_eq!(r.summary, "");
        assert!(parse_analysis(r#"{"blocks":[]}"#).is_err());
        let r = parse_analysis(r#"{"fileSummary":" 改了 **登录** 流程 ","blocks":[{"id":"b1","title":"T"}]}"#).unwrap();
        assert_eq!(r.summary, "改了 **登录** 流程");
    }

    #[test]
    fn summary_maps_keys_back() {
        let keys = HashMap::from([("c1".to_owned(), ("a.rs".to_owned(), "fp1".to_owned()))]);
        let top = parse_summary(r#"{"top":[{"block":"[c1]","level":"contract","text":"t"},{"block":"c9","text":"x"}]}"#, &keys, 5).unwrap();
        assert_eq!(top, vec![TopItem { path: "a.rs".into(), fingerprint: "fp1".into(), level: Risk::Contract, text: "t".into() }]);
    }

    #[test]
    fn memory_and_reviewed_blocks_go_into_the_prompt() {
        let b = Block::new("a.rs", "@@ -1,1 +1,1 @@".into(), vec!["-x".into(), "+y".into()]);
        let file = FileInput { path: "a.rs", status: 'M', old_path: None, blocks: vec![("b1".into(), &b)], reviewed: vec!["cached title".into()] };
        let memory = Memory { blocks: vec![("old".into(), Analysis { risks: vec![RiskItem { level: Risk::Medium, text: "may overflow".into() }], ..Default::default() })], notes: vec!["check the loop".into()] };
        let text = analysis_user(&file, "", "- use tabs (AGENTS.md)", &memory);
        assert!(text.contains("earlier risk [medium]: may overflow"));
        assert!(text.contains("re-check: check the loop"));
        assert!(text.contains("use tabs"));
        assert!(text.contains("Already-reviewed blocks of this file (unchanged, not shown; count them in fileSummary only):\n- cached title"));
        assert!(text.contains("### Block b1\n@@ -1,1 +1,1 @@\n-x\n+y"));
    }
}
