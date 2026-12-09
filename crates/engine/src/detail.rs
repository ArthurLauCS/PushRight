use crate::{err, Repo, Result};
use gix::ObjectId;
use serde::Serialize;

#[derive(Serialize, Clone)]
pub struct Detail {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    pub author_time: i64,
    pub committer: String,
    pub committer_time: i64,
    pub message: String,
    pub files: Vec<FileChange>,
}

#[derive(Serialize, Clone)]
pub struct FileChange {
    /// git 的状态字母：A M D R C T
    pub status: char,
    pub path: String,
    /// 重命名/复制的来源路径
    pub old_path: Option<String>,
    /// 新增、删除的行数；二进制文件，以及只列名字的列表（AI 审查范围）没有
    pub lines: Option<(u32, u32)>,
}

/// 单个提交的完整信息和改动文件列表；合并提交对比第一个父提交。
pub fn detail(repo: &Repo, id: &str) -> Result<Detail> {
    // id 来自界面，先解析成对象 id 再拼进命令行
    let oid = ObjectId::from_hex(id.as_bytes()).map_err(err)?;
    let gix = repo.gix();
    let commit = gix.find_commit(oid).map_err(err)?;
    let c = commit.decode().map_err(err)?;
    let (author, committer) = (c.author().map_err(err)?, c.committer().map_err(err)?);
    // ponytail: 提交信息按 UTF-8 有损解码，未处理 encoding 头（GBK 提交）；M2 做编码探测时一并处理
    let detail = Detail {
        id: oid.to_string(),
        parents: c.parents().map(|p| p.to_string()).collect(),
        author: author.name.to_string(),
        author_email: author.email.to_string(),
        author_time: author.seconds(),
        committer: committer.name.to_string(),
        committer_time: committer.seconds(),
        message: c.message.to_string().trim_end().to_owned(),
        files: Vec::new(),
    };
    let out = repo.git(&["show", "--format=", "--raw", "--numstat", "-z", "-M", "--diff-merges=first-parent", &oid.to_string()])?;
    Ok(Detail { files: parse_raw_numstat(&String::from_utf8_lossy(&out)), ..detail })
}

/// 贮藏的完整信息。普通改动在贮藏提交里，`-u` 保存的未跟踪文件在第三个父提交里。
pub fn stash(repo: &Repo, name: &str) -> Result<Detail> {
    let id = crate::tools::revision(repo, name)?;
    let mut result = detail(repo, &id)?;
    let gix = repo.gix();
    let commit = gix.find_commit(ObjectId::from_hex(id.as_bytes()).map_err(err)?).map_err(err)?;
    if let Some(untracked) = commit.decode().map_err(err)?.parents().nth(2) {
        for file in detail(repo, &untracked.to_string())?.files {
            if !result.files.iter().any(|existing| existing.path == file.path) { result.files.push(file); }
        }
    }
    Ok(result)
}

/// `--name-status -z` 的格式：状态\0路径\0，重命名/复制是 状态\0旧路径\0新路径\0
pub(crate) fn parse_name_status(out: &str) -> Vec<FileChange> {
    let mut fields = out.split('\0');
    let mut files = Vec::new();
    while let Some(status) = fields.next().and_then(|s| s.chars().next()) {
        let Some(first) = fields.next() else { break };
        let renamed = matches!(status, 'R' | 'C');
        files.push(FileChange {
            status,
            old_path: renamed.then(|| first.to_owned()),
            path: if renamed { fields.next().unwrap_or_default() } else { first }.to_owned(),
            lines: None,
        });
    }
    files
}

/// `--raw --numstat -z` 的格式：先是每个文件一条 raw 记录 `:旧模式 新模式 旧对象 新对象 状态\0路径\0`（重命名/复制多一个路径），
/// 再按同样的顺序每个文件一条 numstat 记录 `增\t删\t路径\0`，重命名/复制是 `增\t删\t\0旧路径\0新路径\0`，二进制文件的增删写 `-`
pub(crate) fn parse_raw_numstat(out: &str) -> Vec<FileChange> {
    let mut fields = out.split('\0').peekable();
    let mut files = Vec::new();
    while let Some(raw) = fields.next_if(|f| f.starts_with(':')) {
        let status = raw.rsplit(' ').next().and_then(|s| s.chars().next()).unwrap_or('M');
        let first = fields.next().unwrap_or_default();
        let renamed = matches!(status, 'R' | 'C');
        let path = if renamed { fields.next().unwrap_or_default() } else { first };
        files.push(FileChange { status, old_path: renamed.then(|| first.to_owned()), path: path.to_owned(), lines: None });
    }
    for file in &mut files {
        let Some(stat) = fields.next() else { break };
        let mut parts = stat.splitn(3, '\t');
        let (added, deleted) = (parts.next().and_then(|n| n.parse().ok()), parts.next().and_then(|n| n.parse().ok()));
        if parts.next().is_some_and(str::is_empty) {
            fields.next();
            fields.next();
        }
        file.lines = added.zip(deleted);
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_records_take_counts_from_numstat() {
        let out = ":100644 100644 aaa bbb M\0src/a.rs\0:100644 100644 ccc ddd R090\0old.rs\0new.rs\0:000000 100644 000 eee A\0logo.png\0\
                   3\t1\tsrc/a.rs\0" .to_owned() + "0\t2\t\0old.rs\0new.rs\0-\t-\tlogo.png\0";
        let files = parse_raw_numstat(&out);
        let shape: Vec<_> = files.iter().map(|f| (f.status, f.path.as_str(), f.old_path.as_deref(), f.lines)).collect();
        assert_eq!(shape, [('M', "src/a.rs", None, Some((3, 1))), ('R', "new.rs", Some("old.rs"), Some((0, 2))), ('A', "logo.png", None, None)]);
    }
}
