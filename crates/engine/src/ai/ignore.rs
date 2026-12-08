//! AI 审查的忽略规则：每行一条正则，对仓库相对路径（git 给的，`/` 分隔）做子串匹配，命中任意一条就算忽略。
//! 全量分析跳过命中的文件，它们也不进全局要点和全量历史；文件仍列在文件树里，可以单独分析。

use regex::{Regex, RegexSet};

/// 写法有误的一行：第几行（从 1 数，空行也算）、这一行的规则、正则库报的原因
#[derive(Debug, PartialEq)]
pub struct BadLine {
    pub line: usize,
    pub pattern: String,
    pub reason: String,
}

/// 设置里填的多行文本拆成规则：去掉每行首尾空白，跳过空行；有一行写错就返回第一处错误
pub fn parse(text: &str) -> Result<Vec<String>, BadLine> {
    let mut out = Vec::new();
    let mut last = 0;
    for (i, raw) in text.lines().enumerate() {
        let pattern = raw.trim();
        if pattern.is_empty() {
            continue;
        }
        if let Err(e) = Regex::new(pattern) {
            return Err(BadLine { line: i + 1, pattern: pattern.to_owned(), reason: reason(&e) });
        }
        out.push(pattern.to_owned());
        last = i + 1;
    }
    // 运行时所有规则编成一组：每条单独编得过，合起来也可能超出正则库的大小上限，算在最后一条上
    if let Err(e) = RegexSet::new(&out) {
        return Err(BadLine { line: last, pattern: out.pop().unwrap_or_default(), reason: reason(&e) });
    }
    Ok(out)
}

/// 正则库的报错有好几行（原文、指向出错位置的 ^、原因），对话框里一行放得下的只有最后的原因
fn reason(e: &regex::Error) -> String {
    let text = e.to_string();
    let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(&text);
    last.trim().trim_start_matches("error:").trim().to_owned()
}

/// 编好的忽略规则；没有能用的规则时谁都不命中
#[derive(Clone, Debug, Default)]
pub struct Ignore {
    set: Option<RegexSet>,
    /// 写错、没编进来的规则条数
    bad: usize,
}

impl Ignore {
    /// 设置里存的是保存时校验过的规则，写错的只会来自手改 settings.json：跳过它们、记下条数，页面上提示去设置里改。
    /// 逐条先编一遍再编成一组，是因为组里有一条写错整组都编不出来
    pub fn new(patterns: &[String]) -> Ignore {
        let given: Vec<&str> = patterns.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
        let valid: Vec<&str> = given.iter().copied().filter(|p| Regex::new(p).is_ok()).collect();
        if valid.is_empty() {
            return Ignore { set: None, bad: given.len() };
        }
        match RegexSet::new(&valid) {
            Ok(set) => Ignore { set: Some(set), bad: given.len() - valid.len() },
            // 合起来超出大小上限：一条都用不了
            Err(_) => Ignore { set: None, bad: given.len() },
        }
    }

    /// 没有能用的规则
    pub fn is_empty(&self) -> bool {
        self.set.is_none()
    }

    pub fn bad(&self) -> usize {
        self.bad
    }

    pub fn matches(&self, path: &str) -> bool {
        self.set.as_ref().is_some_and(|s| s.is_match(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(lines: &[&str]) -> Ignore {
        Ignore::new(&lines.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn parse_trims_lines_and_skips_blank_ones() {
        assert_eq!(parse("  ^tests/  \n\n\t_test\\.rs$\n   \n").unwrap(), vec!["^tests/", "_test\\.rs$"]);
        assert_eq!(parse("").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn parse_reports_the_first_bad_line_counting_blank_lines() {
        let e = parse("^tests/\n\nfoo(\nbar[").unwrap_err();
        assert_eq!(e.line, 3);
        assert_eq!(e.pattern, "foo(");
        assert!(!e.reason.is_empty() && !e.reason.contains('\n'), "{:?}", e.reason);
    }

    /// 每条单独都合法、合起来超出正则库大小上限的规则不让保存：运行时是合起来用的，存进去会整组失效
    #[test]
    fn parse_rejects_rules_too_big_together() {
        assert!(parse("\\w{200}").is_ok());
        let e = parse("\\w{200}\n\nx\\w{200}").unwrap_err();
        assert_eq!((e.line, e.pattern.as_str()), (3, "x\\w{200}"));
        let r = rules(&["\\w{200}", "x\\w{200}"]);
        assert!(r.is_empty());
        assert_eq!(r.bad(), 2);
    }

    #[test]
    fn a_path_matching_any_rule_is_ignored() {
        let r = rules(&["^tests/", "_test\\.rs$", "\\.snap$"]);
        assert!(r.matches("tests/api.rs"));
        assert!(r.matches("src/net/client_test.rs"));
        assert!(r.matches("ui/__snapshots__/button.snap"));
        assert!(!r.matches("src/tests_helper.rs"));
        assert!(!r.matches("src/net/client.rs"));
    }

    /// 不写 ^ / $ 时，路径中间命中也算
    #[test]
    fn rules_match_anywhere_in_the_path() {
        assert!(rules(&["/fixtures/"]).matches("crates/app/fixtures/a.json"));
        assert!(rules(&["Test\\.rs$"]).matches("src/HitTest.rs"));
    }

    /// 区分大小写：业务文件名里恰好带 Test 的，规则写成 `_test` 就不会误伤
    #[test]
    fn rules_are_case_sensitive() {
        assert!(!rules(&["/fixtures/"]).matches("crates/app/Fixtures/a.json"));
        assert!(!rules(&["_test\\.rs$"]).matches("src/HitTest.rs"));
    }

    #[test]
    fn no_rules_match_nothing() {
        assert!(Ignore::default().is_empty());
        assert!(!Ignore::default().matches("tests/api.rs"));
        assert!(rules(&["  ", ""]).is_empty());
        assert_eq!(rules(&["  ", ""]).bad(), 0);
    }

    /// 手改 settings.json 写错的规则：跳过并记下条数，不连累其他条
    #[test]
    fn bad_rules_are_skipped_and_counted() {
        let some = rules(&["foo(", "^tests/"]);
        assert!(some.matches("tests/a.rs"));
        assert_eq!(some.bad(), 1);
        let all = rules(&["foo(", "bar["]);
        assert!(all.is_empty());
        assert_eq!(all.bad(), 2);
        assert!(!all.matches("foo("));
    }
}
