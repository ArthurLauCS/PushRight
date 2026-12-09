use crate::{Repo, Result};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Serialize, Debug, PartialEq, Clone)]
pub struct Entry {
    pub path: String,
    /// 重命名/复制的来源路径
    pub old_path: Option<String>,
    /// 暂存区相对 HEAD 的状态字母（A M D R C T），无变化为 None
    pub staged: Option<char>,
    /// 工作区相对暂存区的状态字母，未跟踪文件为 '?'
    pub unstaged: Option<char>,
    pub conflicted: bool,
}

// 差异预览和暂存都以文件为单位，不能让 Git 把未跟踪目录折叠成文件条目。
pub fn status(repo: &Repo) -> Result<Vec<Entry>> {
    Ok(parse(&String::from_utf8_lossy(&repo.git(&["status", "--porcelain=v2", "--untracked-files=all", "-z"])?)))
}

/// porcelain v2 的记录以 NUL 分隔；重命名记录后面多跟一个来源路径字段。
pub(crate) fn parse(out: &str) -> Vec<Entry> {
    let state = |c: Option<char>| c.filter(|&c| c != '.');
    let mut fields = out.split('\0');
    let mut entries = Vec::new();
    while let Some(rec) = fields.next() {
        let (kind, rest) = rec.split_once(' ').unwrap_or((rec, ""));
        // 路径前的定宽字段数：普通 7 个，重命名多一个相似度，冲突 9 个
        let skip = match kind {
            "1" => 7,
            "2" => 8,
            "u" => 9,
            "?" => 0,
            _ => continue,
        };
        let path = rest.splitn(skip + 1, ' ').last().unwrap_or_default().to_owned();
        let mut xy = rest.chars();
        entries.push(match kind {
            "?" => Entry { path, old_path: None, staged: None, unstaged: Some('?'), conflicted: false },
            "u" => Entry { path, old_path: None, staged: None, unstaged: Some('U'), conflicted: true },
            _ => Entry {
                path,
                old_path: (kind == "2").then(|| fields.next().unwrap_or_default().to_owned()),
                staged: state(xy.next()),
                unstaged: state(xy.next()),
                conflicted: false,
            },
        });
    }
    entries
}

/// 本地更改列表里每个文件的增删行数，两侧分开：已暂存（暂存区比 HEAD）和未暂存（工作区比暂存区）；
/// 未跟踪的文件算作全部新增。二进制文件和超过 1 MB 的未跟踪文件没有。只是列表上的装饰，git 出错时就是空的
#[derive(Default, Clone)]
pub struct LineCounts {
    pub staged: HashMap<String, (u32, u32)>,
    pub unstaged: HashMap<String, (u32, u32)>,
}

pub fn line_counts(repo: &Repo, entries: &[Entry]) -> LineCounts {
    // 哪一侧没有已跟踪的文件就不起那条 git，干净的仓库一个进程也不起
    let numstat = |needed: bool, args: &[&str]| {
        if !needed {
            return HashMap::new();
        }
        repo.git(args).map(|out| parse_numstat(&String::from_utf8_lossy(&out))).unwrap_or_default()
    };
    let any_staged = entries.iter().any(|e| e.staged.is_some());
    let any_unstaged = entries.iter().any(|e| e.unstaged.is_some_and(|c| c != '?'));
    // 两条 git 同时跑：这台机器每起一个 git 进程就要几十毫秒
    std::thread::scope(|s| {
        let staged = s.spawn(|| numstat(any_staged, &["diff", "--cached", "--numstat", "-z", "-M"]));
        let mut unstaged = numstat(any_unstaged, &["diff", "--numstat", "-z", "--no-renames"]);
        for e in entries.iter().filter(|e| e.unstaged == Some('?')) {
            if let Some(n) = new_file_lines(repo, &e.path) {
                unstaged.insert(e.path.clone(), (n, 0));
            }
        }
        LineCounts { staged: staged.join().unwrap_or_default(), unstaged }
    })
}

/// `--numstat -z`：`增\t删\t路径\0`，重命名是 `增\t删\t\0旧路径\0新路径\0`（按新路径记）；二进制文件的增删写 `-`，跳过
fn parse_numstat(out: &str) -> HashMap<String, (u32, u32)> {
    let mut fields = out.split('\0');
    let mut counts = HashMap::new();
    while let Some(stat) = fields.next().filter(|f| !f.is_empty()) {
        let mut parts = stat.splitn(3, '\t');
        let (added, deleted) = (parts.next().and_then(|n| n.parse().ok()), parts.next().and_then(|n| n.parse().ok()));
        let path = match parts.next().unwrap_or_default() {
            "" => fields.nth(1).unwrap_or_default(),
            path => path,
        };
        if let Some(lines) = added.zip(deleted) {
            counts.insert(path.to_owned(), lines);
        }
    }
    counts
}

/// 未跟踪文件的行数：最后一行没有换行也算一行
fn new_file_lines(repo: &Repo, path: &str) -> Option<u32> {
    const MAX: u64 = 1 << 20;
    let file = repo.path.join(path);
    if std::fs::metadata(&file).ok()?.len() > MAX {
        return None;
    }
    let bytes = std::fs::read(&file).ok()?;
    if crate::looks_binary(&bytes) {
        return None;
    }
    let breaks = bytes.iter().filter(|&&b| b == b'\n').count();
    Some((breaks + usize::from(bytes.last().is_some_and(|&b| b != b'\n'))) as u32)
}

/// 路径走 stdin 传给 git，不受命令行长度限制。
fn with_paths(repo: &Repo, args: &[&str], paths: &[String]) -> Result<()> {
    let args = [args, &["--pathspec-from-file=-", "--pathspec-file-nul"]].concat();
    repo.git_in(&args, paths.join("\0").as_bytes()).map(drop)
}

pub fn stage(repo: &Repo, paths: &[String]) -> Result<()> {
    with_paths(repo, &["add", "-A"], paths)
}

pub fn unstage(repo: &Repo, paths: &[String]) -> Result<()> {
    with_paths(repo, &["reset", "-q"], paths)
}

pub fn commit(repo: &Repo, message: &str, amend: bool) -> Result<()> {
    let mut args = vec!["commit", "-q", "-F", "-"];
    // 合并、变基等进行中时，提交框预填的是 Git 准备的说明；和 Git 用编辑器提交时的默认一样去掉 `# Conflicts:` 这类注释行
    if crate::conflict::operation(repo)?.is_some() {
        args.push("--cleanup=strip");
    }
    if amend {
        args.push("--amend");
    }
    repo.git_in(&args, message.as_bytes()).map(drop)
}

/// 只提交 `paths` 在工作区里的当前内容，其他文件已暂存的内容原样留在暂存区（`git commit --only`）。
/// 它只认已跟踪的路径：未跟踪的先登记为待添加（`add -N`），提交失败时再撤掉
pub fn commit_paths(repo: &Repo, message: &str, paths: &[String]) -> Result<()> {
    let untracked: Vec<String> = status(repo)?.into_iter().filter(|e| e.unstaged == Some('?') && paths.contains(&e.path)).map(|e| e.path).collect();
    if !untracked.is_empty() {
        with_paths(repo, &["add", "-N"], &untracked)?;
    }
    // 路径占了 stdin，说明走参数
    let r = with_paths(repo, &["commit", "-q", "--only", "-m", message], paths);
    if r.is_err() && !untracked.is_empty() {
        let _ = unstage(repo, &untracked);
    }
    r
}

/// 上一次提交的完整信息，amend 时预填用。
pub fn last_message(repo: &Repo) -> Result<String> {
    Ok(crate::decode(&repo.git(&["log", "-1", "--format=%B"])?).trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_v2() {
        let out = [
            "1 .M N... 100644 100644 100644 aaa bbb 带 空格.txt",
            "1 A. N... 000000 100644 100644 aaa bbb new.txt",
            "2 R. N... 100644 100644 100644 aaa bbb R100 新名.txt",
            "旧名.txt",
            "u UU N... 100644 100644 100644 100644 a b c conflict.txt",
            "? untracked dir/",
            "",
        ]
        .join("\0");
        let e = parse(&out);
        let brief: Vec<_> = e.iter().map(|e| (e.path.as_str(), e.staged, e.unstaged)).collect();
        assert_eq!(
            brief,
            [
                ("带 空格.txt", None, Some('M')),
                ("new.txt", Some('A'), None),
                ("新名.txt", Some('R'), None),
                ("conflict.txt", None, Some('U')),
                ("untracked dir/", None, Some('?')),
            ]
        );
        assert_eq!(e[2].old_path.as_deref(), Some("旧名.txt"));
        assert!(e[3].conflicted);
    }

    #[test]
    fn numstat_keys_renames_by_new_path_and_skips_binary() {
        let out = ["3\t1\tsrc/a.rs", "0\t2\t", "旧名.txt", "新名.txt", "-\t-\tlogo.png", ""].join("\0");
        let counts = parse_numstat(&out);
        assert_eq!(counts.get("src/a.rs"), Some(&(3, 1)));
        assert_eq!(counts.get("新名.txt"), Some(&(0, 2)));
        assert_eq!(counts.len(), 2);
    }
}
