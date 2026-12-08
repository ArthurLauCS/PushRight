//! 提示词和回复解析。评注四段式：改之前为什么这么写、为什么改和前后区别、逐点拆解（含格式 / 注释 / 类型 / 死代码清理和依据）、
//! 可能产生的新 Bug 和边界（高 / 中 / 需留意契约 / 低）。要大白话，不许空洞的 AI 黑话。

use super::backend::extract_json;
use super::scope::Block;
use super::{Analysis, Detail, Dimension, Finding, Followup, GlobalReview, Place, Risk, RiskItem};
use crate::Result;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Zh,
    En,
}

/// 一个块在提示词里最多放这么多行；压缩过的单行文件每行也截断
const MAX_BLOCK_LINES: usize = 300;
const MAX_LINE_CHARS: usize = 400;
/// 全局深度审查里各块原文加起来最多约这么多字节，评注总是全带上
const MAX_REVIEW_DIFF_BYTES: usize = 120_000;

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
        "Also write fileSummary: 1-2 plain sentences on what the change to the WHOLE file does, covering the blocks below and the already-reviewed blocks listed for this file.",
        "In fileSummary, before, why, details and risks: put code in backticks; you may mark 1-2 key words per sentence with **bold**; no HTML tags.",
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

fn status_word(status: char, old_path: Option<&str>) -> String {
    match status {
        '?' => "new untracked file".into(),
        'A' => "added".into(),
        'D' => "deleted".into(),
        'R' => format!("renamed from {}", old_path.unwrap_or("?")),
        _ => "modified".into(),
    }
}

/// 块的原文：最多 `MAX_BLOCK_LINES` 行，每行截断
fn block_lines(out: &mut Vec<String>, b: &Block) {
    out.push(b.header.clone());
    for l in b.lines.iter().take(MAX_BLOCK_LINES) {
        out.push(clip_line(l));
    }
    if b.lines.len() > MAX_BLOCK_LINES {
        out.push(format!("... ({} more lines not shown)", b.lines.len() - MAX_BLOCK_LINES));
    }
}

fn background_line(background: &str) -> String {
    format!("Developer background note: {}", if background.trim().is_empty() { "(none)" } else { background.trim() })
}

fn conventions_lines(out: &mut Vec<String>, conventions: &str) {
    if !conventions.trim().is_empty() {
        out.push("Repository conventions summary (already checked; do not re-read these files unless something is missing):".into());
        out.push(conventions.trim().to_owned());
        out.push(String::new());
    }
}

pub fn analysis_user(file: &FileInput, background: &str, conventions: &str, memory: &Memory) -> String {
    let mut out = vec![background_line(background), String::new()];
    conventions_lines(&mut out, conventions);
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
    out.push(format!("File: {} ({})", file.path, status_word(file.status, file.old_path)));
    if !file.reviewed.is_empty() {
        out.push("Already-reviewed blocks of this file (unchanged, not shown; count them in fileSummary only):".into());
        out.extend(file.reviewed.iter().map(|t| format!("- {t}")));
    }
    out.push(String::new());
    for (id, b) in &file.blocks {
        out.push(format!("### Block {id}"));
        block_lines(&mut out, b);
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

pub fn review_system(lang: Lang) -> String {
    let limit = match lang {
        Lang::Zh => "at most 40 Chinese characters",
        Lang::En => "at most 90 characters",
    };
    [
        "You do a deep CROSS-FILE review of all the changes in the selected scope before the developer commits. Every change block below already has a per-block note; do not repeat those notes. Look for what a one-file-at-a-time review misses: how the changed files work together at runtime.".to_owned(),
        "Review these five dimensions:".into(),
        "- flow: cross-file logic and data flow (a value produced in one file and used in another, call order, state several files must change together)".into(),
        "- contract: interfaces, contracts and persistence compatibility (signatures, config tables, API, saved data, file or wire formats; callers left behind; old saved data that must still load)".into(),
        "- safety: errors, edge cases and concurrency (failure paths, empty / limit values, two actions at the same time, partial writes)".into(),
        "- architecture: responsibilities and repository conventions (logic placed in the wrong layer, the same rule written twice, breaking the conventions summary)".into(),
        "- tests: testing and verification gaps (changed behavior no test covers, tests that no longer check what they claim)".into(),
        "Answer from the material given. If you have read-only file/search tools, open a direct caller or a test file only to confirm a cross-file effect you suspect, at most 3 lookups for the whole reply; every lookup makes the developer wait. NEVER invent a rule, file or function you did not actually see.".into(),
        "For each finding write:".into(),
        "- level: \"high\" (likely bug or data loss), \"medium\" (a real edge case worth a test), \"contract\" (callers, config tables, API, data or file formats elsewhere must stay in sync), \"low\" (minor)".into(),
        "- dimension: one key from the list above".into(),
        format!("- title: plain-language headline of the problem ({limit})"),
        "- impact: 1-3 sentences on what goes wrong at runtime across files, as a concrete scenario".into(),
        "- advice: the concrete fix or check to do before committing".into(),
        "- blocks: the keys (like \"c3\") of EVERY change block involved, at least one".into(),
        "A dimension with no real problem gets no finding: never pad, and never copy a per-block risk unless the cross-file view changes what it means or how serious it is.".into(),
        "Then the whole change: verdict is one sentence telling the developer whether to commit now or what to settle first; overview is 2-3 sentences on what the change does across files.".into(),
        "Put code in backticks; you may mark 1-2 key words per sentence with **bold**; no HTML tags.".into(),
        lang_rule(lang).into(),
        "Reply with JSON only, no prose outside the JSON:".into(),
        "{\"verdict\":\"\",\"overview\":\"\",\"findings\":[{\"level\":\"medium\",\"dimension\":\"flow\",\"title\":\"\",\"impact\":\"\",\"advice\":\"\",\"blocks\":[\"c1\",\"c4\"]}]}".into(),
    ]
    .join("\n")
}

/// 全局深度审查里的一个文件：已分析的块和它们的评注，加上全文概览
pub struct ReviewFile {
    pub path: String,
    pub status: char,
    pub old_path: Option<String>,
    /// 全文修改概览；没有时为空
    pub summary: String,
    pub blocks: Vec<(Block, Analysis)>,
}

/// 全局深度审查里块号（c1、c2……）按文件、块的顺序编
fn review_keys(files: &[ReviewFile]) -> impl Iterator<Item = (String, &ReviewFile, &Block, &Analysis)> {
    files.iter().flat_map(|f| f.blocks.iter().map(move |(b, a)| (f, b, a))).enumerate().map(|(i, (f, b, a))| (format!("c{}", i + 1), f, b, a))
}

/// 全局深度审查的输入：修改背景、规范摘要、各文件的概览和每块的评注；块的原文按风险从重到轻放，放满 `MAX_REVIEW_DIFF_BYTES` 为止。
/// `pending`：范围里改了、还没分析的文件，只列路径，免得模型以为它们没改
pub fn review_user(files: &[ReviewFile], pending: &[String], background: &str, conventions: &str) -> String {
    let mut by_risk: Vec<(String, &Block, Option<Risk>)> = review_keys(files).map(|(key, _, b, a)| (key, b, a.risk())).collect();
    by_risk.sort_by_key(|(_, _, r)| r.unwrap_or(Risk::Low));
    let mut budget = MAX_REVIEW_DIFF_BYTES;
    let mut with_diff = HashSet::new();
    for (key, b, _) in by_risk {
        let size: usize = b.lines.iter().take(MAX_BLOCK_LINES).map(|l| l.len() + 1).sum();
        if size <= budget {
            budget -= size;
            with_diff.insert(key);
        }
    }
    let mut out = vec![background_line(background), String::new()];
    conventions_lines(&mut out, conventions);
    if !pending.is_empty() {
        out.push("Also changed in this scope but not reviewed yet (not included below):".into());
        out.extend(pending.iter().map(|p| format!("- {p}")));
        out.push(String::new());
    }
    let mut last = "";
    for (key, f, b, a) in review_keys(files) {
        if f.path != last {
            last = &f.path;
            out.push(format!("## File: {} ({})", f.path, status_word(f.status, f.old_path.as_deref())));
            if !f.summary.is_empty() {
                out.push(format!("File summary: {}", f.summary));
            }
            out.push(String::new());
        }
        out.push(format!("### Block {key} ({}): {}", b.range(), a.title));
        for w in &a.why {
            out.push(format!("- why: {w}"));
        }
        for r in &a.risks {
            out.push(format!("- risk [{}]: {}", r.level.key(), r.text));
        }
        if with_diff.contains(&key) {
            block_lines(&mut out, b);
        } else {
            out.push("(diff not shown: too much text in this scope)".into());
        }
        out.push(String::new());
    }
    out.join("\n")
}

/// 回复里的块号对回文件和指纹；对不上的块号丢掉。整体结论和发现都没有时算回复格式不对
pub fn parse_review(reply: &str, files: &[ReviewFile]) -> Result<GlobalReview> {
    let v = extract_json(reply)?;
    let keys: HashMap<String, Place> = review_keys(files).map(|(key, f, b, _)| (key, Place { path: f.path.clone(), fingerprint: b.fingerprint.clone() })).collect();
    let mut findings = Vec::new();
    for it in v["findings"].as_array().cloned().unwrap_or_default() {
        let (title, impact) = (s(&it["title"]), s(&it["impact"]));
        if title.is_empty() && impact.is_empty() {
            continue;
        }
        let mut places: Vec<Place> = Vec::new();
        for key in list(&it["blocks"]) {
            if let Some(p) = keys.get(key.trim_matches(['[', ']'])).filter(|p| !places.contains(p)) {
                places.push(p.clone());
            }
        }
        findings.push(Finding { level: Risk::parse(&s(&it["level"])), dimension: Dimension::parse(&s(&it["dimension"])), title, impact, advice: s(&it["advice"]), places });
    }
    let review = GlobalReview { verdict: s(&v["verdict"]), overview: s(&v["overview"]), findings };
    if review.verdict.is_empty() && review.overview.is_empty() && review.findings.is_empty() {
        return Err(format!("PR_AI_BAD_REPLY: {}", reply.chars().take(160).collect::<String>()));
    }
    Ok(review)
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

    fn review_files() -> Vec<ReviewFile> {
        let risky = Analysis { title: "save format".into(), risks: vec![RiskItem { level: Risk::High, text: "old saves".into() }], ..Default::default() };
        let plain = Analysis { title: "rename".into(), why: vec!["clearer".into()], ..Default::default() };
        let big = Block::new("a.rs", "@@ -1 +1,2 @@".into(), vec![format!("+{}", "x".repeat(MAX_REVIEW_DIFF_BYTES))]);
        let small = Block::new("a.rs", "@@ -9 +9 @@".into(), vec!["-old".into(), "+new".into()]);
        let saver = Block::new("b.rs", "@@ -3 +3 @@".into(), vec!["-v1".into(), "+v2".into()]);
        vec![
            ReviewFile { path: "a.rs".into(), status: 'M', old_path: None, summary: "renames `x`".into(), blocks: vec![(big, plain.clone()), (small, plain)] },
            ReviewFile { path: "b.rs".into(), status: 'R', old_path: Some("old.rs".into()), summary: String::new(), blocks: vec![(saver, risky)] },
        ]
    }

    #[test]
    fn review_prompt_puts_risky_diffs_first_and_lists_pending_files() {
        let files = review_files();
        let text = review_user(&files, &["c.rs".to_owned()], "move saves", "- tabs");
        assert!(text.contains("Developer background note: move saves"));
        assert!(text.contains("- tabs"));
        assert!(text.contains("not reviewed yet (not included below):\n- c.rs"));
        assert!(text.contains("## File: a.rs (modified)\nFile summary: renames `x`"));
        assert!(text.contains("## File: b.rs (renamed from old.rs)"));
        // 块号按文件、块的顺序编；原文按风险从重到轻放：b.rs 的高风险块先放，a.rs 的大块放不下
        assert!(text.contains("### Block c1 (L1): rename\n- why: clearer\n(diff not shown"));
        assert!(text.contains("### Block c2 (L9): rename\n- why: clearer\n@@ -9 +9 @@\n-old\n+new"));
        assert!(text.contains("### Block c3 (L3): save format\n- risk [high]: old saves\n@@ -3 +3 @@"));
    }

    #[test]
    fn review_maps_block_keys_back_and_rejects_empty_replies() {
        let files = review_files();
        let reply = r#"{"verdict":"先别提交","overview":"o","findings":[
            {"level":"high","dimension":"contract","title":"旧存档读不出","impact":"i","advice":"a","blocks":["c3","[c1]","c3","c9"]},
            {"level":"中","dimension":"测试","title":"t","blocks":"c2"},
            {"level":"low","dimension":"flow","blocks":["c1"]},
            {"level":"low","dimension":"??","impact":"no place","blocks":["c42"]}]}"#;
        let r = parse_review(reply, &files).unwrap();
        assert_eq!((r.verdict.as_str(), r.overview.as_str(), r.findings.len()), ("先别提交", "o", 3));
        let place = |path: &str, i: usize| Place { path: path.into(), fingerprint: files.iter().find(|f| f.path == path).unwrap().blocks[i].0.fingerprint.clone() };
        assert_eq!(r.findings[0], Finding { level: Risk::High, dimension: Dimension::Contract, title: "旧存档读不出".into(), impact: "i".into(), advice: "a".into(), places: vec![place("b.rs", 0), place("a.rs", 0)] });
        assert_eq!((r.findings[1].level, r.findings[1].dimension, r.findings[1].places.clone()), (Risk::Medium, Dimension::Tests, vec![place("a.rs", 1)]));
        // 块号都对不上的发现照样留着，只是没有位置
        assert_eq!((r.findings[2].dimension, r.findings[2].places.len()), (Dimension::Flow, 0));
        assert!(parse_review(r#"{"verdict":"","findings":[]}"#, &files).is_err());
        assert!(parse_review(r#"{"verdict":"可以提交","findings":[]}"#, &files).unwrap().findings.is_empty());
    }
}
