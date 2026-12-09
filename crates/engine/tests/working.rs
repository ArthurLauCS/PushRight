mod common;

use common::{git, init};
use engine::groups::{self, Group};
use engine::{diff, refs, review, status, Repo};

fn lines(from: u32, to: u32) -> String {
    (from..=to).map(|i| format!("l{i}\n")).collect()
}

fn brief(repo: &Repo) -> Vec<(String, Option<char>, Option<char>)> {
    status::status(repo).unwrap().into_iter().map(|e| (e.path, e.staged, e.unstaged)).collect()
}

fn index_content(dir: &std::path::Path, path: &str) -> String {
    let out = std::process::Command::new("git").current_dir(dir).args(["show", &format!(":{path}")]).output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn stage_lines_commit_and_amend() {
    let dir = init("working");
    std::fs::write(dir.join("f.txt"), lines(1, 20)).unwrap();
    git(&dir, 0, &["add", "."]);
    git(&dir, 1, &["commit", "-q", "-m", "base"]);
    let repo = Repo::open(&dir).unwrap();
    let f = "f.txt".to_owned();

    // 两处改动相隔足够远，形成两个区块；第一个区块里既有替换也有纯新增
    let edited = lines(1, 20).replace("l2\n", "L2\nnew\n").replace("l18\n", "L18\n");
    std::fs::write(dir.join("f.txt"), &edited).unwrap();
    std::fs::write(dir.join("中文.txt"), [0xc4, 0xe3, 0xba, 0xc3, b'\n']).unwrap(); // GBK 的「你好」
    assert_eq!(brief(&repo), [("f.txt".into(), None, Some('M')), ("中文.txt".into(), None, Some('?'))]);

    let d = diff::worktree(&repo, &f, false, false).unwrap();
    assert_eq!(d.hunks.len(), 2);
    let h = &d.hunks[0];
    let shape: Vec<_> = h.lines.iter().map(|l| (l.kind, l.text.as_str(), l.old_no, l.new_no)).collect();
    assert_eq!(shape[..4], [(' ', "l1", Some(1), Some(1)), ('-', "l2", Some(2), None), ('+', "L2", None, Some(2)), ('+', "new", None, Some(3))]);

    // 只暂存「new」这一行：暂存区里 l2 保持原样，后面多一行 new
    assert!(diff::apply_lines(&repo, &f, false, 0, "@@ 过期的区块头 @@", &[3]).is_err());
    diff::apply_lines(&repo, &f, false, 0, &h.header, &[3]).unwrap();
    assert_eq!(index_content(&dir, "f.txt"), lines(1, 20).replace("l2\n", "l2\nnew\n"));
    assert_eq!(brief(&repo)[0], ("f.txt".into(), Some('M'), Some('M')));

    // 再把它从暂存区按行撤回
    let staged = diff::worktree(&repo, &f, true, false).unwrap();
    let pos = staged.hunks[0].lines.iter().position(|l| l.kind == '+').unwrap();
    diff::apply_lines(&repo, &f, true, 0, &staged.hunks[0].header, &[pos]).unwrap();
    assert_eq!(index_content(&dir, "f.txt"), lines(1, 20));

    // 暂存整个第二个区块
    let d = diff::worktree(&repo, &f, false, false).unwrap();
    let all: Vec<_> = (0..d.hunks[1].lines.len()).collect();
    diff::apply_lines(&repo, &f, false, 1, &d.hunks[1].header, &all).unwrap();
    assert_eq!(index_content(&dir, "f.txt"), lines(1, 20).replace("l18\n", "L18\n"));

    // 整文件暂存 / 取消暂存
    status::stage(&repo, &[f.clone()]).unwrap();
    assert_eq!(brief(&repo)[0], ("f.txt".into(), Some('M'), None));
    status::unstage(&repo, &[f.clone()]).unwrap();
    assert_eq!(brief(&repo)[0], ("f.txt".into(), None, Some('M')));

    // 未跟踪的 GBK 文件：解码显示，暂存后提交
    let gbk = diff::worktree(&repo, "中文.txt", false, true).unwrap();
    assert_eq!((gbk.hunks[0].lines[0].kind, gbk.hunks[0].lines[0].text.as_str()), ('+', "你好"));
    status::stage(&repo, &["中文.txt".into()]).unwrap();
    status::commit(&repo, "提交信息\n\n正文", false).unwrap();
    assert_eq!(brief(&repo), [("f.txt".into(), None, Some('M'))]);
    assert_eq!(status::last_message(&repo).unwrap(), "提交信息\n\n正文");
    let head = refs::list(&repo).unwrap().head_id.unwrap();
    let shown = diff::commit(&repo, &head, "中文.txt").unwrap();
    assert_eq!(shown.hunks[0].lines[0].text, "你好");

    status::commit(&repo, "改过的信息", true).unwrap();
    assert_eq!(status::last_message(&repo).unwrap(), "改过的信息");
    assert!(status::commit(&repo, "没有暂存内容", false).is_err());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn untracked_directories_list_preview_and_stage_individual_files() {
    let dir = init("untracked-directory");
    std::fs::write(dir.join(".gitignore"), "*.ignored\n").unwrap();
    git(&dir, 0, &["add", ".gitignore"]);
    git(&dir, 1, &["commit", "-q", "-m", "base"]);
    std::fs::create_dir_all(dir.join("新增 目录/nested")).unwrap();
    let paths = ["新增 目录/a.txt", "新增 目录/nested/b.txt"];
    for path in paths {
        std::fs::write(dir.join(path), format!("{path}\n")).unwrap();
    }
    std::fs::write(dir.join("新增 目录/skip.ignored"), "ignored\n").unwrap();
    let repo = Repo::open(&dir).unwrap();
    let expected: Vec<_> = paths.iter().map(|p| ((*p).into(), None, Some('?'))).collect();
    assert_eq!(brief(&repo), expected);
    // 用户配置隐藏未跟踪文件时，仍按文件列出。
    git(&dir, 0, &["config", "status.showUntrackedFiles", "no"]);
    assert_eq!(brief(&repo), expected);
    for path in paths {
        let shown = diff::worktree(&repo, path, false, true).unwrap();
        assert_eq!(shown.hunks[0].lines[0].text, path);
    }
    status::stage(&repo, &[paths[0].into()]).unwrap();
    assert_eq!(brief(&repo), [(paths[0].into(), Some('A'), None), (paths[1].into(), None, Some('?'))]);
    assert_eq!(diff::worktree(&repo, paths[0], true, false).unwrap().hunks[0].lines[0].text, paths[0]);
    status::unstage(&repo, &[paths[0].into()]).unwrap();
    assert_eq!(brief(&repo), expected);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn unstage_before_first_commit_and_binary() {
    let dir = init("unborn");
    let repo = Repo::open(&dir).unwrap();
    std::fs::write(dir.join("b.bin"), [0u8, 1, 2]).unwrap();
    assert!(diff::worktree(&repo, "b.bin", false, true).unwrap().binary);
    status::stage(&repo, &["b.bin".into()]).unwrap();
    assert_eq!(brief(&repo), [("b.bin".into(), Some('A'), None)]);
    assert!(diff::worktree(&repo, "b.bin", true, false).unwrap().binary);
    status::unstage(&repo, &["b.bin".into()]).unwrap();
    assert_eq!(brief(&repo), [("b.bin".into(), None, Some('?'))]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn line_counts_per_side() {
    let dir = init("line-counts");
    std::fs::write(dir.join("a.txt"), lines(1, 10)).unwrap();
    std::fs::write(dir.join("b.txt"), lines(1, 10)).unwrap();
    git(&dir, 0, &["add", "."]);
    git(&dir, 1, &["commit", "-q", "-m", "base"]);
    let repo = Repo::open(&dir).unwrap();
    let counts = || status::line_counts(&repo, &status::status(&repo).unwrap());

    // 只有未跟踪的文件：直接数文件的行，最后一行没换行也算
    std::fs::write(dir.join("new.txt"), "x\ny").unwrap();
    let c = counts();
    assert!(c.staged.is_empty());
    assert_eq!(c.unstaged.into_iter().collect::<Vec<_>>(), [("new.txt".to_owned(), (2, 0))]);

    // 暂存一处、工作区再改另一个文件：两侧各数各的
    std::fs::write(dir.join("a.txt"), lines(1, 10).replace("l3\n", "L3\n")).unwrap();
    status::stage(&repo, &["a.txt".into()]).unwrap();
    std::fs::write(dir.join("b.txt"), lines(1, 12)).unwrap();
    let c = counts();
    assert_eq!(c.staged.into_iter().collect::<Vec<_>>(), [("a.txt".to_owned(), (1, 1))]);
    assert_eq!(c.unstaged.get("b.txt"), Some(&(2, 0)));
    assert_eq!(c.unstaged.get("new.txt"), Some(&(2, 0)));
    assert!(!c.unstaged.contains_key("a.txt"));
    // diff 自己数的增删行和列表上的一致
    assert_eq!(diff::worktree(&repo, "a.txt", true, false).unwrap().counts(), Some((1, 1)));
}

#[test]
fn oversized_diffs_are_bounded_and_cannot_apply_stale_lines() {
    let dir = init("large-diff");
    let repo = Repo::open(&dir).unwrap();
    let large = "a line of text\n".repeat(400_000);
    std::fs::write(dir.join("large.txt"), &large).unwrap();
    assert!(diff::worktree(&repo, "large.txt", false, true).unwrap().too_large);
    assert_eq!(diff::worktree(&repo, "large.txt", false, true).unwrap().counts(), None);
    status::stage(&repo, &["large.txt".into()]).unwrap();
    assert!(diff::worktree(&repo, "large.txt", true, false).unwrap().too_large);
    status::commit(&repo, "large file", false).unwrap();
    let id = refs::list(&repo).unwrap().head_id.unwrap();
    assert!(diff::commit(&repo, &id, "large.txt").unwrap().too_large);
    std::fs::write(dir.join("large.txt"), large.replace('a', "b")).unwrap();
    assert!(diff::worktree(&repo, "large.txt", false, false).unwrap().too_large);
    assert!(diff::apply_lines(&repo, "large.txt", false, 0, "@@ -1 +1 @@", &[0]).is_err());
    assert_eq!(index_content(&dir, "large.txt"), large);
    assert!(diff::commit(&repo, &"a".repeat(40), "large.txt").is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn display_options_change_the_view_without_breaking_partial_staging() {
    let dir = init("diff-options");
    std::fs::write(dir.join("f.txt"), lines(1, 20)).unwrap();
    std::fs::write(dir.join("gone.txt"), lines(1, 3)).unwrap();
    git(&dir, 0, &["add", "."]);
    git(&dir, 1, &["commit", "-q", "-m", "base"]);
    let repo = Repo::open(&dir).unwrap();
    let with = |context, ignore_ws| diff::Options { context, ignore_ws };
    let view = |opts| diff::worktree_with(&repo, "f.txt", false, false, opts).unwrap();

    // 文件头、中间、文件尾各改一处，另有一行只动了缩进
    let edited = lines(1, 20).replace("l1\n", "L1\n").replace("l10\n", "L10\nnew\n").replace("l15\n", "  l15\n").replace("l20\n", "L20\n");
    std::fs::write(dir.join("f.txt"), &edited).unwrap();

    assert_eq!(view(with(None, false)).hunks.len(), 2);
    let changed = |d: &diff::Diff| d.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind != ' ').map(|l| l.text.clone()).collect::<Vec<_>>();
    assert!(changed(&view(with(None, false))).contains(&"  l15".to_owned()));
    assert!(!changed(&view(with(None, true))).iter().any(|t| t.contains("l15")));

    // 上下文 1 行：四处改动各成一个区块，文件头尾的行号照常
    let narrow = view(with(Some(1), false));
    assert_eq!(narrow.hunks.len(), 4);
    assert_eq!((narrow.hunks[0].lines[0].kind, narrow.hunks[0].lines[0].old_no), ('-', Some(1)));
    assert_eq!(narrow.hunks[3].lines.last().unwrap().new_no, Some(21));
    // 按界面显示的上下文暂存「new」一行；不带上下文参数时区块标题对不上
    let pos = narrow.hunks[1].lines.iter().position(|l| l.text == "new").unwrap();
    assert!(diff::apply_lines(&repo, "f.txt", false, 1, &narrow.hunks[1].header, &[pos]).is_err());
    diff::apply_lines_with(&repo, "f.txt", false, 1, &narrow.hunks[1].header, &[pos], Some(1)).unwrap();
    assert_eq!(index_content(&dir, "f.txt"), lines(1, 20).replace("l10\n", "l10\nnew\n"));

    // 整个文件：只有一个区块，修改标记还在，照样能按行暂存
    let whole = view(with(Some(1_000_000), false));
    assert_eq!(whole.hunks.len(), 1);
    assert_eq!(whole.hunks[0].lines.iter().filter(|l| l.kind == ' ').count(), 17);
    let tail: Vec<_> = whole.hunks[0].lines.iter().enumerate().filter(|(_, l)| l.text.ends_with("20")).map(|(i, _)| i).collect();
    diff::apply_lines_with(&repo, "f.txt", false, 0, &whole.hunks[0].header, &tail, Some(1_000_000)).unwrap();
    assert_eq!(index_content(&dir, "f.txt"), lines(1, 20).replace("l10\n", "l10\nnew\n").replace("l20\n", "L20\n"));

    // 没有上下文行的部分补丁不可靠，直接拒绝
    let bare = view(with(Some(0), false));
    assert_eq!(diff::apply_lines_with(&repo, "f.txt", false, 0, &bare.hunks[0].header, &[0], Some(0)).unwrap_err(), "PR_DIFF_FILTERED");

    // 新增和删除的文件
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    let gone = diff::worktree_with(&repo, "gone.txt", false, false, with(Some(1_000_000), false)).unwrap();
    assert_eq!(gone.hunks[0].lines.iter().map(|l| (l.kind, l.old_no)).collect::<Vec<_>>(), [('-', Some(1)), ('-', Some(2)), ('-', Some(3))]);
    std::fs::write(dir.join("added.txt"), lines(1, 2)).unwrap();
    git(&dir, 2, &["add", "added.txt"]);
    let added = diff::worktree_with(&repo, "added.txt", true, false, with(Some(0), true)).unwrap();
    assert_eq!(added.hunks[0].lines.iter().map(|l| (l.kind, l.new_no)).collect::<Vec<_>>(), [('+', Some(1)), ('+', Some(2))]);
}

#[test]
fn change_groups_commit_only_their_files() {
    let dir = init("groups");
    for f in ["a.txt", "b.txt", "gone.txt"] {
        std::fs::write(dir.join(f), "1\n").unwrap();
    }
    git(&dir, 0, &["add", "."]);
    git(&dir, 1, &["commit", "-q", "-m", "base"]);
    let repo = Repo::open(&dir).unwrap();
    let paths = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    let load = || groups::load(&repo, &status::status(&repo).unwrap());

    // 组里有修改、删除、未跟踪三种文件；b.txt 已暂存，不在组里
    std::fs::write(dir.join("a.txt"), "2\n").unwrap();
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    std::fs::write(dir.join("new.txt"), "n\n").unwrap();
    std::fs::write(dir.join("b.txt"), "2\n").unwrap();
    git(&dir, 2, &["add", "b.txt"]);

    // 移到另一个组的文件从原来的组里拿掉，已在目标组的不重复
    let mut list = vec![Group { name: "feat: 分组\n\n正文".into(), paths: Vec::new() }, Group { name: "其他".into(), paths: Vec::new() }];
    groups::assign(&mut list, &paths(&["a.txt", "new.txt"]), Some(1));
    groups::assign(&mut list, &paths(&["a.txt", "gone.txt", "new.txt"]), Some(0));
    groups::assign(&mut list, &paths(&["new.txt"]), Some(0));
    assert_eq!(list[0].paths, paths(&["a.txt", "gone.txt", "new.txt"]));
    assert!(list[1].paths.is_empty());
    groups::save(&repo, &list).unwrap();
    assert_eq!(load(), list);

    // 提交这个组：只提交组里的文件，组外已暂存的 b.txt 留在暂存区；提交完组被删掉
    groups::commit(&repo, &list[0]).unwrap();
    assert_eq!(brief(&repo), [("b.txt".into(), Some('M'), None)]);
    assert_eq!(status::last_message(&repo).unwrap(), "feat: 分组\n\n正文");
    let out = std::process::Command::new("git").current_dir(&dir).args(["show", "--name-status", "--format=", "HEAD"]).output().unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "M\ta.txt\nD\tgone.txt\nA\tnew.txt\n");
    assert_eq!(load(), [Group { name: "其他".into(), paths: Vec::new() }]);

    // 刷新时清理：没有改动的（new.txt）和已暂存的（b.txt）移出组，变空的组保留
    std::fs::write(dir.join("a.txt"), "3\n").unwrap();
    std::fs::write(dir.join("c.txt"), "c\n").unwrap();
    let list = vec![Group { name: "x".into(), paths: paths(&["a.txt", "new.txt", "b.txt", "c.txt"]) }, Group { name: "空".into(), paths: paths(&["new.txt"]) }];
    groups::save(&repo, &list).unwrap();
    let pruned = vec![Group { name: "x".into(), paths: paths(&["a.txt", "c.txt"]) }, Group { name: "空".into(), paths: Vec::new() }];
    assert_eq!(load(), pruned);
    assert_eq!(load(), pruned);

    // 钩子拒绝提交：暂存区原样，未跟踪文件不留「待添加」记录，组还在
    std::fs::write(dir.join(".git/hooks/pre-commit"), "#!/bin/sh\nexit 1\n").unwrap();
    assert!(groups::commit(&repo, &pruned[0]).is_err());
    assert_eq!(brief(&repo), [("a.txt".into(), None, Some('M')), ("b.txt".into(), Some('M'), None), ("c.txt".into(), None, Some('?'))]);
    assert_eq!(load(), pruned);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn review_snapshots_show_only_changes_since_review() {
    let dir = init("review");
    std::fs::write(dir.join("a.txt"), "1\n2\n3\n").unwrap();
    std::fs::write(dir.join("gone.txt"), "g\n").unwrap();
    git(&dir, 0, &["add", "."]);
    git(&dir, 1, &["commit", "-q", "-m", "base"]);
    let repo = Repo::open(&dir).unwrap();
    let load = || review::load(&repo, &status::status(&repo).unwrap());
    let marks = |list: &[(&str, bool)]| list.iter().map(|(p, c)| (p.to_string(), *c)).collect::<std::collections::HashMap<_, _>>();
    let changes = |d: diff::Diff| d.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind != ' ').map(|l| format!("{}{}", l.kind, l.text)).collect::<Vec<_>>();
    let opts = diff::Options::default();

    // 审阅后再改：只看审阅后的改动，全部改动里还有审阅前的那行
    std::fs::write(dir.join("a.txt"), "1\n2x\n3\n").unwrap();
    review::set(&repo, "a.txt", true).unwrap();
    assert_eq!(load(), marks(&[("a.txt", false)]));
    std::fs::write(dir.join("a.txt"), "1\n2x\n3y\n").unwrap();
    assert_eq!(load(), marks(&[("a.txt", true)]));
    assert_eq!(changes(review::diff(&repo, "a.txt", opts).unwrap().unwrap()), ["-3", "+3y"]);
    assert_eq!(changes(diff::worktree(&repo, "a.txt", false, false).unwrap()), ["-2", "-3", "+2x", "+3y"]);

    // 改回审阅时的内容就又是已审阅；再标一次换成新快照
    std::fs::write(dir.join("a.txt"), "1\n2x\n3\n").unwrap();
    assert_eq!(load(), marks(&[("a.txt", false)]));
    std::fs::write(dir.join("a.txt"), "1\n2x\n3z\n").unwrap();
    review::set(&repo, "a.txt", true).unwrap();
    assert_eq!(load(), marks(&[("a.txt", false)]));

    // 审阅时文件已删除：又出现时整个文件都是审阅后的新增
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    review::set(&repo, "gone.txt", true).unwrap();
    assert_eq!(load(), marks(&[("a.txt", false), ("gone.txt", false)]));
    std::fs::write(dir.join("gone.txt"), "back\n").unwrap();
    assert_eq!(load(), marks(&[("a.txt", false), ("gone.txt", true)]));
    assert_eq!(changes(review::diff(&repo, "gone.txt", opts).unwrap().unwrap()), ["+back"]);

    // 取消审阅；不再有改动的文件（恢复成提交里的内容）刷新时去掉记录
    review::set(&repo, "a.txt", false).unwrap();
    git(&dir, 2, &["checkout", "--", "gone.txt"]);
    assert!(load().is_empty());
    assert!(review::diff(&repo, "a.txt", opts).unwrap().is_none());

    // 快照对象被 Git 回收了：没有审阅后的改动可看，标记仍显示有新改动
    review::set(&repo, "a.txt", true).unwrap();
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(".git/pushright/review.json")).unwrap()).unwrap();
    let blob = saved["a.txt"]["blob"].as_str().unwrap();
    std::fs::remove_file(dir.join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();
    assert!(review::diff(&repo, "a.txt", opts).unwrap().is_none());
    assert_eq!(load(), marks(&[("a.txt", true)]));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn status_does_not_take_the_index_lock() {
    // 别的 git 进程（或被强行结束的进程留下的锁）占着 index.lock 时，读状态不受影响，也不去碰它
    let dir = init("status-lock");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(&dir, 0, &["add", "."]);
    git(&dir, 1, &["commit", "-q", "-m", "a"]);
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    let repo = Repo::open(&dir).unwrap();
    let lock = dir.join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    let index = std::fs::read(dir.join(".git/index")).unwrap();
    assert_eq!(brief(&repo), [("a.txt".to_owned(), None, Some('M'))]);
    assert!(lock.exists());
    std::fs::remove_file(&lock).unwrap();
    // 没有锁时也不改写索引
    brief(&repo);
    assert_eq!(std::fs::read(dir.join(".git/index")).unwrap(), index);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn workflow_settings_recent_messages_and_check_command() {
    use engine::workflow::{self, Settings};
    let dir = init("workflow");
    let repo = Repo::open(&dir).unwrap();
    assert_eq!(workflow::read(&repo).unwrap(), Settings::default());
    assert!(workflow::recent_messages(&repo, 5).unwrap().is_empty(), "a repository without commits has no messages");
    assert_eq!(workflow::run_check(&repo).unwrap_err(), "PR_NO_CHECK_COMMAND");

    // Git 自己的 commit.template 文件是后备
    std::fs::write(dir.join("tpl.txt"), "type: \n\nwhy:\n").unwrap();
    git(&dir, 0, &["config", "commit.template", "tpl.txt"]);
    assert_eq!(workflow::read(&repo).unwrap().template, "type: \n\nwhy:");

    let settings = Settings { template: "类型：\n\n说明：".into(), check_command: "git --version".into(), check_before_commit: true };
    workflow::write(&repo, &settings).unwrap();
    assert_eq!(workflow::read(&Repo::open(&dir).unwrap()).unwrap(), settings, "multi-line values survive the round trip");
    let log = workflow::run_check(&repo).unwrap();
    assert!(log.ok && log.output.starts_with("git version") && log.command == "git --version", "{log:?}");

    // 失败的命令：退出码非 0，输出里既有标准输出也有错误输出，在仓库根目录执行
    std::fs::write(dir.join("marker.txt"), "x").unwrap();
    let failing = if cfg!(windows) { "dir /b marker.txt & echo oops 1>&2 & exit /b 3" } else { "ls marker.txt; echo oops 1>&2; exit 3" };
    workflow::write(&repo, &Settings { check_command: failing.into(), ..Settings::default() }).unwrap();
    let log = workflow::run_check(&repo).unwrap();
    assert!(!log.ok && log.output.contains("marker.txt") && log.output.contains("oops"), "{log:?}");
    // 清空后回到 Git 的模板文件，其余恢复默认
    let cleared = workflow::read(&repo).unwrap();
    assert_eq!((cleared.template.as_str(), cleared.check_before_commit), ("type: \n\nwhy:", false));

    for (n, message) in ["one", "two\n\nbody", "one"].into_iter().enumerate() {
        git(&dir, n as u32, &["commit", "-q", "--allow-empty", "-m", message]);
    }
    assert_eq!(workflow::recent_messages(&repo, 5).unwrap(), ["one", "two\n\nbody"], "newest first, duplicates removed");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(windows)]
#[test]
fn workflow_check_preserves_nested_powershell_unicode() {
    use engine::workflow::{self, Settings};
    let dir = init("workflow-unicode-shell");
    let repo = Repo::open(&dir).unwrap();
    let command = "powershell.exe -NoProfile -Command \"Write-Output ([string][char]0x8FD0 + [char]0x884C); [Console]::Error.WriteLine([string][char]0x9519 + [char]0x8BEF); exit 7\"";
    workflow::write(&repo, &Settings { check_command: command.into(), ..Settings::default() }).unwrap();
    let log = workflow::run_check(&repo).unwrap();
    assert!(!log.ok, "a failing check must stay failed: {log:?}");
    assert_eq!(log.command, command);
    assert_eq!(log.output.lines().collect::<Vec<_>>(), ["运行", "错误"], "{log:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(windows)]
#[test]
#[ignore = "requires Python on PATH; run explicitly on Windows"]
fn workflow_check_preserves_python_unicode() {
    use engine::workflow::{self, Settings};
    let dir = init("workflow-unicode-python");
    let repo = Repo::open(&dir).unwrap();
    std::fs::write(dir.join("check.py"), "import sys\nprint(chr(0x1f680) + chr(0x8d44) + chr(0x6e90))\nprint(chr(0x9519) + chr(0x8bef), file=sys.stderr)\n").unwrap();
    let command = "python -X utf8=0 check.py";
    workflow::write(&repo, &Settings { check_command: command.into(), ..Settings::default() }).unwrap();
    let log = workflow::run_check(&repo).unwrap();
    assert!(log.ok, "{log:?}");
    assert_eq!(log.command, command);
    assert_eq!(log.output.lines().collect::<Vec<_>>(), ["🚀资源", "错误"], "{log:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}
