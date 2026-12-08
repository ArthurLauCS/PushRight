mod common;

use common::{git, init};
use engine::ai::backend::{Client, Config};
use engine::ai::prompt::Lang;
use engine::ai::scope::{self, Kind, Scope};
use engine::ai::store::{slot, worktree_id, MarkStatus, Store};
use engine::ai::{export, Analysis, Dimension, Finding, GlobalReview, Place, Risk};
use engine::Repo;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn lines(from: u32, to: u32) -> String {
    (from..=to).map(|i| format!("l{i}\n")).collect()
}

fn paths(files: &[scope::ScopeFile]) -> Vec<(char, &str, usize)> {
    files.iter().map(|f| (f.status, f.path.as_str(), f.blocks.len())).collect()
}

/// main：f.rs、a b.txt；feat 分出去改了 f.rs 第 2 行，之后 main 上别人加了 other.txt；
/// 工作区再改 f.rs 第 18 行、a b.txt，加一个未跟踪的 new.txt
fn repo(name: &str) -> (std::path::PathBuf, Repo) {
    let dir = init(name);
    std::fs::write(dir.join("f.rs"), lines(1, 20)).unwrap();
    std::fs::write(dir.join("a b.txt"), "x\n").unwrap();
    git(&dir, 0, &["add", "."]);
    git(&dir, 1, &["commit", "-q", "-m", "base"]);
    git(&dir, 2, &["checkout", "-q", "-b", "feat"]);
    std::fs::write(dir.join("f.rs"), lines(1, 20).replace("l2\n", "L2\n")).unwrap();
    git(&dir, 3, &["commit", "-qam", "feat"]);
    git(&dir, 4, &["checkout", "-q", "main"]);
    std::fs::write(dir.join("other.txt"), "o\n").unwrap();
    git(&dir, 5, &["add", "."]);
    git(&dir, 6, &["commit", "-q", "-m", "other"]);
    git(&dir, 7, &["checkout", "-q", "feat"]);
    std::fs::write(dir.join("f.rs"), lines(1, 20).replace("l2\n", "L2\n").replace("l18\n", "L18\n")).unwrap();
    std::fs::write(dir.join("a b.txt"), "y\n").unwrap();
    std::fs::write(dir.join("new.txt"), "n1\nn2\n").unwrap();
    let repo = Repo::open(&dir).unwrap();
    (dir, repo)
}

#[test]
fn three_scopes_list_the_right_files_and_blocks() {
    let (_dir, repo) = repo("ai-scope");
    let worktree = scope::resolve(&repo, &Scope::default()).unwrap();
    assert_eq!(worktree.right, None);
    let files = scope::files(&repo, &worktree, true).unwrap();
    assert_eq!(paths(&files), [('M', "a b.txt", 1), ('M', "f.rs", 1), ('?', "new.txt", 1)]);
    assert_eq!(files[1].blocks[0].range(), "L18");
    assert_eq!(files[2].blocks[0].lines, ["+n1", "+n2"]);
    assert_eq!(paths(&scope::files(&repo, &worktree, false).unwrap()).len(), 2);

    let branch = Scope { kind: Kind::Branch, target: "main".into(), merge_base: true };
    let r = scope::resolve(&repo, &branch).unwrap();
    assert!(r.right.is_some());
    let committed = scope::files(&repo, &r, true).unwrap();
    assert_eq!(paths(&committed), [('M', "f.rs", 1)]);

    // 不从共同祖先比：main 后来的 other.txt 在这边看是被删掉了
    let direct = scope::resolve(&repo, &Scope { merge_base: false, ..branch.clone() }).unwrap();
    assert_eq!(paths(&scope::files(&repo, &direct, true).unwrap()), [('M', "f.rs", 1), ('D', "other.txt", 1)]);

    let both = scope::resolve(&repo, &Scope { kind: Kind::BranchWorktree, ..branch }).unwrap();
    let all = scope::files(&repo, &both, true).unwrap();
    assert_eq!(paths(&all), [('M', "a b.txt", 1), ('M', "f.rs", 2), ('?', "new.txt", 1)]);
    // 第 2 行那块在「分支已提交」和「已提交 + 工作区」里一模一样：指纹相同，缓存直接复用
    assert_eq!(all[1].blocks[0].fingerprint, committed[0].blocks[0].fingerprint);
    assert_eq!(all[1].blocks[1].fingerprint, files[1].blocks[0].fingerprint);

    // 中间栏的 diff 和分页预览
    let opts = engine::diff::Options::default();
    let d = scope::display(&repo, &both, "f.rs", None, false, opts).unwrap();
    assert_eq!(d.hunks.len(), 2);
    let p = scope::page(&repo, &both, "f.rs", None, false, 0, opts).unwrap();
    assert!(p.paged && p.hunks.len() == 2);
    assert_eq!(scope::display(&repo, &worktree, "new.txt", None, true, opts).unwrap().hunks[0].lines.len(), 2);

    assert_eq!(scope::default_target(&repo).as_deref(), Some("main"));
    assert_eq!(scope::resolve(&repo, &Scope { kind: Kind::Branch, ..Default::default() }).unwrap_err(), "PR_AI_NO_TARGET");
}

/// 未跟踪的符号链接只列出：不读它指向的文件，中间栏只显示它指向哪里。
/// 没有建符号链接权限的 Windows（os error 1314，未开开发者模式）上建不出链接，这个测试跳过
#[test]
fn untracked_symlink_is_listed_but_not_read() {
    let (dir, repo) = repo("ai-symlink");
    // 指向的文件放在 .git 里：不会被当成未跟踪文件列出来
    let secret = dir.join(".git").join("secret.env");
    std::fs::write(&secret, "TOKEN=hunter2\n").unwrap();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&secret, dir.join("local.env"));
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&secret, dir.join("local.env"));
    if let Err(e) = made {
        eprintln!("skipped: cannot create a symlink here ({e})");
        return;
    }
    let r = scope::resolve(&repo, &Scope::default()).unwrap();
    let files = scope::files(&repo, &r, true).unwrap();
    let link = files.iter().find(|f| f.path == "local.env").unwrap();
    assert!(link.symlink && link.untracked && link.blocks.is_empty());
    let d = scope::display(&repo, &r, "local.env", None, true, engine::diff::Options::default()).unwrap();
    let shown: Vec<String> = d.hunks.iter().flat_map(|h| h.lines.iter().map(|l| l.text.clone())).collect();
    assert_eq!(shown, [secret.to_string_lossy().into_owned()]);
}

/// 未跟踪的目录链接（Windows 的目录联接不用管理员权限就能建）：git 把里面的文件当未跟踪文件列出来，同样只列出、不读
#[test]
fn files_inside_an_untracked_linked_folder_are_not_read() {
    let (dir, repo) = repo("ai-junction");
    let outside = dir.join(".git").join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.env"), "TOKEN=hunter2\n").unwrap();
    let link = dir.join("linkdir");
    #[cfg(windows)]
    let made = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(&link).arg(&outside).output().is_ok_and(|o| o.status.success());
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&outside, &link).is_ok();
    assert!(made, "could not create the folder link");
    let r = scope::resolve(&repo, &Scope::default()).unwrap();
    let files = scope::files(&repo, &r, true).unwrap();
    let inside = files.iter().find(|f| f.path.starts_with("linkdir")).expect("git lists the link or the files inside it");
    assert!(inside.symlink && inside.blocks.is_empty(), "{inside:?}");
    let d = scope::display(&repo, &r, &inside.path, None, true, engine::diff::Options::default()).unwrap();
    assert!(d.hunks.iter().flat_map(|h| &h.lines).all(|l| !l.text.contains("hunter2")));
}

#[test]
fn renamed_file_and_unborn_head() {
    let dir = init("ai-unborn");
    std::fs::write(dir.join("first.txt"), "a\n").unwrap();
    let repo = Repo::open(&dir).unwrap();
    // 还没有提交：左边是空树，新文件都是未跟踪
    let r = scope::resolve(&repo, &Scope::default()).unwrap();
    assert_eq!(paths(&scope::files(&repo, &r, true).unwrap()), [('?', "first.txt", 1)]);
    git(&dir, 0, &["add", "."]);
    git(&dir, 1, &["commit", "-q", "-m", "one"]);
    git(&dir, 2, &["mv", "first.txt", "second name.txt"]);
    let r = scope::resolve(&repo, &Scope::default()).unwrap();
    let files = scope::files(&repo, &r, true).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!((files[0].status, files[0].path.as_str(), files[0].old_path.as_deref()), ('R', "second name.txt", Some("first.txt")));
}

#[test]
fn export_writes_current_md_and_keeps_status_clean() {
    let (dir, repo) = repo("ai-export");
    let r = scope::resolve(&repo, &Scope::default()).unwrap();
    let files = scope::files(&repo, &r, true).unwrap();
    let mut store = Store::open(dir.join("store-test.json"));
    let b = &files[1].blocks[0];
    store.put("f.rs", b, Analysis { title: "改第 18 行".into(), why: vec!["原因".into()], ..Default::default() });
    store.set_mark(&b.fingerprint, MarkStatus::Recheck, "再看看边界".into());
    let place = Place { path: "f.rs".into(), fingerprint: b.fingerprint.clone() };
    let review = GlobalReview { verdict: "先别提交".into(), findings: vec![Finding { level: Risk::Medium, dimension: Dimension::Tests, title: "第 18 行没有测试".into(), advice: "补一条边界测试".into(), places: vec![place], ..Default::default() }], ..Default::default() };
    let text = export::render(&store, &files, "工作区", Some(&review), Lang::Zh);
    // 跨文件发现在最前面，带建议处理和位置；后面照旧是需 AI 复核和全部评注
    assert!(text.contains("## 跨文件发现 (1)\n\n#### [中] 测试与验证缺口 · 第 18 行没有测试\n\n- 建议处理: 补一条边界测试\n- 涉及位置: `f.rs:L18`"));
    assert!(text.find("## 跨文件发现").unwrap() < text.find("## 需 AI 复核 (1)").unwrap());
    assert!(text.contains("`f.rs:L18`") && text.contains("再看看边界"));
    let file = export::write(&repo, &text).unwrap();
    assert!(file.ends_with("current.md"));
    export::write(&repo, &text).unwrap();
    let exclude = std::fs::read_to_string(dir.join(".git/info/exclude")).unwrap();
    assert_eq!(exclude.matches("/.ai-review/").count(), 1);
    let status = std::process::Command::new("git").current_dir(&dir).args(["status", "--porcelain", "--untracked-files=all"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&status.stdout).contains(".ai-review"));
}

/// 用 rustc 把一段源码编成假的 agy；没有 rustc 时为 None
fn compile(name: &str, source: &str) -> Option<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!("pushright-fake-agy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let src = dir.join(format!("{name}.rs"));
    std::fs::write(&src, source).ok()?;
    let exe = dir.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() });
    let ok = std::process::Command::new("rustc").args(["-O", "-o"]).arg(&exe).arg(&src).status().ok()?.success();
    ok.then_some(exe)
}

/// 假的 agy：按 stream-json 一行一轮作答，回复里带上轮次和进程号；内容含 SLOW 就拖 10 秒，含 FAIL 就报错
fn fake_agy() -> Option<std::path::PathBuf> {
    compile(
        "fake-agy",
        r#"use std::io::{BufRead, Write};
fn main() {
    let mut out = std::io::stdout();
    writeln!(out, "{{\"event\":\"init\"}}").unwrap();
    out.flush().unwrap();
    let mut turn = 0;
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        turn += 1;
        if line.contains("SLOW") { std::thread::sleep(std::time::Duration::from_secs(10)); }
        if line.contains("FAIL") {
            writeln!(out, "{{\"event\":\"result\",\"result\":{{\"status\":\"ERROR\",\"response\":\"\",\"error\":\"quota\"}}}}").unwrap();
        } else {
            writeln!(out, "{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"turn={} pid={}\"}}}}", turn, std::process::id()).unwrap();
        }
        out.flush().unwrap();
    }
}
"#,
    )
}

#[test]
fn agy_session_is_reused_and_restarted_after_cancel_or_error() {
    let Some(exe) = fake_agy() else {
        eprintln!("rustc not available, skipping");
        return;
    };
    let cfg = Config { agy: exe.display().to_string(), timeout: 60, ..Default::default() };
    let mut c = Client::new(cfg, String::new(), std::env::temp_dir());
    let never = AtomicBool::new(false);
    let first = c.complete("sys", "one", &never).unwrap();
    let second = c.complete("sys", "two", &never).unwrap();
    let pid = |s: &str| s.split("pid=").nth(1).unwrap().to_owned();
    assert!(first.starts_with("turn=1") && second.starts_with("turn=2"));
    assert_eq!(pid(&first), pid(&second));

    // 取消一轮慢的：进程被杀，下一轮在新进程里从第 1 轮开始，不会收到上一轮迟到的回复
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        flag.store(true, Ordering::Relaxed);
    });
    assert_eq!(c.complete("sys", "SLOW", &cancel).unwrap_err(), "PR_AI_CANCELLED");
    t.join().unwrap();
    let third = c.complete("sys", "three", &never).unwrap();
    assert!(third.starts_with("turn=1"));
    assert_ne!(pid(&third), pid(&first));

    assert_eq!(c.complete("sys", "FAIL", &never).unwrap_err(), "PR_AI_AGY: quota");
    assert!(c.complete("sys", "four", &never).unwrap().starts_with("turn=1"));
}

/// agy 起来了但迟迟不读输入（冷启动、卡在登录刷新）：提示词写不进去时点「停止」也要马上停下
#[test]
fn agy_stop_works_while_the_prompt_is_still_being_written() {
    let Some(exe) = compile("stalled-agy", "fn main() { std::thread::sleep(std::time::Duration::from_secs(15)); }\n") else {
        eprintln!("rustc not available, skipping");
        return;
    };
    let cfg = Config { agy: exe.display().to_string(), timeout: 60, ..Default::default() };
    let mut c = Client::new(cfg, String::new(), std::env::temp_dir());
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        flag.store(true, Ordering::Relaxed);
    });
    let started = std::time::Instant::now();
    let big = "x".repeat(4 << 20);
    assert_eq!(c.complete("sys", &big, &cancel).unwrap_err(), "PR_AI_CANCELLED");
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "took {:?}", started.elapsed());
    t.join().unwrap();
}

/// 主工作区和关联工作树各开一个页签，用的是同一份数据：两边先后保存，谁的结果都不能丢
#[test]
fn two_tabs_on_one_repo_keep_each_others_results() {
    let dir = init("ai-store-shared");
    let path = dir.join("store.json");
    let (a, b) = (Store::shared(path.clone()), Store::shared(path.clone()));
    let block = |l: &str| scope::Block::new("f.rs", "@@ -1 +1 @@".into(), vec![format!("+{l}")]);
    let (x, y) = (block("x"), block("y"));
    {
        let mut s = a.lock().unwrap();
        s.put("f.rs", &x, Analysis::default());
        s.set_mark(&x.fingerprint, MarkStatus::Recheck, "看看 x".into());
        s.save().unwrap();
    }
    {
        let mut s = b.lock().unwrap();
        s.put("f.rs", &y, Analysis::default());
        s.save().unwrap();
    }
    let reopened = Store::open(path);
    assert!(reopened.data.blocks.contains_key(&x.fingerprint), "the first tab's analysis was overwritten");
    assert!(reopened.data.blocks.contains_key(&y.fingerprint));
    assert_eq!(reopened.mark(&x.fingerprint).note, "看看 x");
}

/// 主工作区和关联工作树：块缓存共用一份；「工作区」范围的文件记忆各记各的，主工作区的结论不当成关联工作树的上次评注
#[test]
fn linked_worktree_shares_the_cache_but_not_worktree_memory() {
    let (dir, main) = repo("ai-worktrees");
    let linked_dir = dir.with_extension("linked");
    let _ = std::fs::remove_dir_all(&linked_dir);
    git(&dir, 8, &["worktree", "add", "-q", "-b", "other", linked_dir.to_str().unwrap(), "main"]);
    let linked = Repo::open(&linked_dir).unwrap();
    let stores = dir.with_extension("stores");
    let (a, b) = (Store::for_repo(&stores, &main), Store::for_repo(&stores, &linked));
    assert!(Arc::ptr_eq(&a, &b), "both worktrees should open the repo's one store");
    let (m, l) = (worktree_id(&main), worktree_id(&linked));
    assert_ne!(m, l);
    assert_eq!(worktree_id(&Repo::open(&dir).unwrap()), m);

    let x = scope::Block::new("f.rs", "@@ -1 +1 @@".into(), vec!["+x".into()]);
    {
        let mut s = a.lock().unwrap();
        s.put("f.rs", &x, Analysis { title: "x".into(), ..Default::default() });
        s.remember(&slot(Kind::Worktree, &m), "f.rs", std::slice::from_ref(&x), None);
        s.remember(&slot(Kind::Branch, &m), "f.rs", std::slice::from_ref(&x), None);
    }
    let s = b.lock().unwrap();
    assert!(s.analysis(&x.fingerprint).is_some());
    assert!(s.file_memory(&slot(Kind::Worktree, &l), "f.rs").is_none(), "main checkout's worktree memory leaked into the linked worktree");
    assert!(s.file_memory(&slot(Kind::Branch, &l), "f.rs").is_some());
    drop(s);
    let _ = std::fs::remove_dir_all(&linked_dir);
    let _ = std::fs::remove_dir_all(&stores);
}

/// 跳转进 AI 审查页：默认从共同祖先比较；从本地更改跳过来只换范围类型，目标分支和勾选保持页面上的
#[test]
fn jumps_keep_merge_base_checked_by_default() {
    assert!(Scope::default().merge_base);
    let from_changes = Scope { kind: Kind::Worktree, ..Default::default() };
    let page = Scope { kind: Kind::Branch, target: "main".into(), merge_base: false };
    assert_eq!(page.jump(from_changes.clone()), Scope { kind: Kind::Worktree, target: "main".into(), merge_base: false });
    assert!(Scope::default().jump(from_changes).merge_base);
    // 版本比较带着自己的目标分支和勾选
    let from_compare = Scope { kind: Kind::Branch, target: "dev".into(), merge_base: true };
    assert_eq!(page.jump(from_compare.clone()), from_compare);
}

/// 末尾没有换行的新文件：未跟踪时和 `git add` 之后是同一个块，缓存接着用
#[test]
fn new_file_without_final_newline_keeps_its_fingerprint_after_add() {
    let dir = init("ai-no-eol");
    std::fs::write(dir.join("base.txt"), "b\n").unwrap();
    git(&dir, 0, &["add", "."]);
    git(&dir, 1, &["commit", "-q", "-m", "base"]);
    std::fs::write(dir.join("n.txt"), "a\nb").unwrap();
    let repo = Repo::open(&dir).unwrap();
    let r = scope::resolve(&repo, &Scope::default()).unwrap();
    let untracked = scope::files(&repo, &r, true).unwrap();
    git(&dir, 2, &["add", "n.txt"]);
    let added = scope::files(&repo, &r, true).unwrap();
    assert_eq!(paths(&untracked), [('?', "n.txt", 1)]);
    assert_eq!(paths(&added), [('A', "n.txt", 1)]);
    assert_eq!(untracked[0].blocks[0].fingerprint, added[0].blocks[0].fingerprint);
}
