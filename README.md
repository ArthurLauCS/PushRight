# PushRight

**See your branches. Push to the right place.**

[English](README.md) · [简体中文](README.zh-CN.md)

A Git desktop client written in Rust, with a native GPU-rendered interface (gpui) instead of a web view. PushRight makes push destinations explicit, recommends a remote branch with the same name, and defaults Pull to **Rebase instead of merge**.

## Why PushRight

1. **Pushes go to the right place.** Every push states its remote and branch. When the local branch and its upstream have different names, PushRight asks you to choose and recommends the same-name remote branch. Force push uses `--force-with-lease --force-if-includes`.
2. **The Git command sits next to the action.** In the Chinese interface, menus, dialogs and buttons append the command they run; toolbar buttons show it in the tooltip. The command log lists every command executed and its output, so you learn what to type in a terminal.
3. **Consequences are explained before you confirm.** Merge, rebase, reset, discard and similar operations describe the outcome in plain language, with before/after diagrams and recovery advice. Some operations offer one-click undo.
4. **Color-vision-friendly diffs.** Blue / Orange, Purple / Gold and Cyan / Rose presets, or independent custom added/deleted colors. Diff lines keep + / − signs and borders, so color is never the only cue. The extension applies the same palette to native VS Code / Cursor diffs.
5. **One extension instead of several.** The VS Code / Cursor extension combines source control, end-of-line authorship, whole-file blame, CodeLens, file history, line history, previous / next revision, comparison with any revision, commit search and the commit graph.
6. **Automatic refresh and fetch.** The desktop app refreshes open repositories every minute and fetches when they open and every ten minutes, including background tabs. It updates remote refs only: no automatic pull, merge or working-file changes. Each can be turned off.
7. **Pull rebases by default.** Every Pull asks, with **Rebase instead of merge** checked.
8. **Conflicts are resolved block by block.** Ours and theirs appear side by side for each conflict; files deleted on one side, submodules and binary files are resolved by taking one side; in-progress operations can be continued or aborted at any time.
9. **Worktrees and repository tools.** Worktree overview, arbitrary revision comparison, reviewed-file marks, remote URLs, interactive rebase and reflog recovery are available in the interface.
10. **Works on large repositories.** Measured on a Linux repository with 1.48 million commits and a 128 MiB file; see the [performance report (Chinese)](docs/PERFORMANCE.md).
11. **English and Simplified Chinese, light and dark themes**, with individual author styles.
12. **The desktop app and extension share one engine.** The extension includes its own engine; its Open Commit Graph command opens the desktop app. MIT licensed.

The extension updates automatically when installed from VS Code Marketplace. The desktop app has no automatic updates yet; download the installer for each new version.

## This release

Version **1.10.0** redesigns the desktop app with a softer warm-gray palette, unifies every UI and code role on bundled **Maple Mono CN** (Regular and Bold, removing Noto Serif SC and LXGW WenKai on upgrade), and compacts the top chrome into two rows with a top-right **Settings** popover and a collapsible 48 px icon rail. Diff headers now display status, directory, bold file name and `+N −M` counts alongside inline word-level diff highlights and smooth in-memory split dragging; file lists across Local changes, Commit detail, AI review and Pull / merge requests share one row layout with `+N −M` line counts; Commit history keeps a persistent commit info strip above files and diffs; Local changes merges into a single scrollable accordion above a pinned composer; and AI review flattens nested cards into a single layer aligned on one header baseline. This release also fixes modal/dialog/Git guide/commit search height collapse, sections **Repository settings**, aligns Chinese component strings, and cleans up narrow-window layouts at 1024×640. Side-by-side diff split ratios reset once to 50% on upgrade. See the [release notes](docs/RELEASE_1.10.0.md).

Version **1.9.0** upgrades **AI review** with a five-dimension cross-file **Global review**, whole-file summaries, a redesigned notes panel and yellow diff framing. After a full run—or on demand via **Re-run global review**—PushRight reviews analyzed blocks across files for logic and data flow, contract and persistence compatibility, edge cases and concurrency, repository conventions and test gaps, exporting high, medium and contract findings at the top of `.ai-review/current.md`. In **This file**, a **Whole-file summary** box sits above redesigned block cards (**Before**, **Why**, clickable **Details**, and **Possible new issues**) with inline code and bold keyword highlights; clicking a block card, jump chip or global location chip frames that hunk in yellow inside unified, side-by-side and full-file diffs, and clicking a detail item lights up its lines with `▸`. See the [release notes](docs/RELEASE_1.9.0.md).

Version **1.8.0** adds an **AI review** page that explains every changed block in plain language before you commit: what the code did before, why it changed, a point-by-point breakdown and possible new issues. It covers three scopes (working tree, branch commits, and commits + working tree), caches unchanged blocks across runs and worktrees, keeps incremental file memory and review history, exports "Needs AI re-check" marks to `.ai-review/current.md` out of `git status`, and supports regex ignore patterns to skip generated or test files during full runs. It runs through local `agy` (read-only) or an OpenAI / Anthropic-compatible API. See the [release notes](docs/RELEASE_1.8.0.md).

Version **1.7.0** helps review and land changes that pile up across several worktrees. **Change groups** sort the files on Local Changes into named groups, and each group is committed on its own with its name as the message. **Review marks** remember a file as you reviewed it: when it changes again, its diff shows only what changed since, and reviewed files can be hidden. The worktree page can list the worktrees of all open and recent repositories with merged, unpushed and last-activity columns, and **Clean up merged** removes those that are merged, clean and pushed. `Ctrl+=` / `Ctrl+-` / `Ctrl+0` zoom the code in diffs and the conflict view, and code uses the bundled Maple Mono CN font, so Chinese lines align. See the [release notes](docs/RELEASE_1.7.0.md).

Version **1.6.2** strips Git's comment lines, such as the `# Conflicts:` list, from the prepared message when you commit during a merge, cherry-pick or revert. Extension **1.3.0** ships with it: Source Control refreshes after terminal commits in linked worktrees and submodules, the branch picker opens the worktree that already has a branch checked out, and Search Commits takes the text right away. See the [release notes](docs/RELEASE_1.6.2.md).

Version **1.6.1** fixes the conflict view. Files with long lines no longer push the conflict pane and its buttons past the window. Modify/delete, rename and submodule conflicts show both sides and can be resolved by taking one side, where choosing the deleted side deletes the file. Text files with a late NUL byte and lines that merely start with `<<<<<<<` are read correctly, and the “working tree is clean” hint no longer covers the file filter. See the [release notes](docs/RELEASE_1.6.1.md).

Version **1.6.0** restyles the desktop app: a flatter look with a calmer palette, one font per role (Segoe UI Variable Text for the interface, Noto Serif SC for titles, LXGW WenKai for prose, Cascadia Code for code), repository tabs with a bottom rule and a new-tab button, and a dark title bar that follows the theme. The extension's commit graph uses the same palette. See the [release notes](docs/RELEASE_1.6.0.md).

Version **1.5.0** lets you pick the assignee and reviewer when creating a GitLab merge request: the assignee defaults to you and the reviewer to the one you picked last for that project, with reviewers you have used listed first. An open merge request's reviewer can be changed or cleared, and the overview shows who is reviewing. Searching long dropdowns in dialogs, such as target branches and project members, now filters the list. See the [release notes](docs/RELEASE_1.5.0.md).

Version **1.4.1** gives the desktop app a new icon: a yellow signpost pointing right with a branch on it, so it no longer looks like the author's other apps in the taskbar. Nothing else changes. See the [release notes](docs/RELEASE_1.4.1.md).

Version **1.4.0** adds line comments to pull / merge requests: drag over the line numbers of a diff to comment on those lines, and existing comments show under the lines they belong to. On GitLab, approving, commenting on, merging or closing a merge request whose reviewers do not include you shows a reminder first, and you can still go ahead. Zen mode fills the window with just the file list and the diff, and the pull / merge request list can be resized. See the [release notes](docs/RELEASE_1.4.0.md).

Version **1.3.0** adds a Pull / merge requests page for GitHub and GitLab, including self-hosted servers: filter the list, read the description, checks, reviews, commits and changed files, then check out, merge, approve, close or create one from a branch. Long branch and file lists render only their visible rows, so repositories with tens of thousands of commits and a thousand branches stay smooth. Scrollbars stay visible, the horizontal diff scrollbar no longer covers the last line, and tabs show the repository and branch centered in bold. See the [release notes](docs/RELEASE_1.3.0.md).

Version **1.2.1** puts repository tabs on their own row, sharing its width: drag to reorder, double-click or right-click to rename, and each tab shows its branch, so several worktrees of one repository are easy to tell apart. The sidebar lists GitHub pull requests with review and check status; create, check out and merge them from the app. Diff text can be selected and copied, and Diff Colors has color pickers with a live preview. See the [release notes](docs/RELEASE_1.2.1.md).

Version **1.2.0** rewrites the desktop app in Rust with a native GPU-rendered interface, replacing the Tauri web view. The look, layout, features and both languages stay the same. On the same machine, a repository opens in about 0.5–0.7 s using one process and about 124 MB of memory, down from 7 processes and about 415 MB. WebView2 is no longer required. See the [release notes](docs/RELEASE_1.2.0.md).

In VS Code / Cursor, **PushRight: Open Commit Graph** and **Show in Commit Graph** now open the repository in the desktop app; if it is already running, it switches to that repository. The VSIX shrinks from 13 MB to 1.7 MB. Choose the date time zone with **PushRight: Time Zone…**.

Choose **System time zone**, **UTC** or a region such as **Asia/Shanghai** in the top-right **Settings** popover of the desktop app. The setting applies to every repository in that app, including commit details, history, blame, worktrees and the dates and months in repository statistics. Changes apply immediately and survive restarts; daylight saving follows each commit's date. The desktop app and each editor store their preferences separately.

Chinese action labels append native Git commands across menus, dialogs, buttons and extension commands; toolbar buttons show the name only, with the command in the tooltip. **Repository settings**, available in the desktop toolbar and extension Source Control menu, can disable revert for the local repository. Both apps and linked worktrees share `pushright.disableRevert` in the local Git config; other repositories are unaffected. Revert remains allowed by default. When disabled, PushRight blocks starting or continuing revert while allowing abort. Terminal Git and other tools are outside this setting's scope.

The desktop app refreshes open repositories every minute and fetches when they open and every ten minutes, including background tabs. Both defaults can be disabled independently under **Automatic refresh and fetch** in the top-right **Settings** popover. Busy repositories defer work; failures appear in the command log and retry on schedule. Background fetch preserves `FETCH_HEAD`, the index and working files. Force push also uses `--force-if-includes` to protect remote commits fetched in the background. These timers run while the desktop app is open, not after it exits; the extension does not enable them.

**v1.10.0 (MIT licensed)** is available for Windows x64. It starts in English and includes complete English and Simplified Chinese UI packs. Switch languages in the top-right **Settings** popover; your choice is remembered.

![PushRight 1.6.0: commit graph, branches and file differences](docs/images/desktop-1.6.0.png)

The first screenshot shows the 1.6.0 desktop app on PushRight's own repository; the other screenshot, from 1.2.0, uses a local demo repository and fictional identities.

Source code for this release is available as [ZIP](https://github.com/ArthurLauCS/PushRight/archive/refs/tags/v1.10.0.zip) or [tar.gz](https://github.com/ArthurLauCS/PushRight/archive/refs/tags/v1.10.0.tar.gz).

## Download and install

**[Download desktop installer](https://github.com/ArthurLauCS/PushRight/releases/download/v1.10.0/PushRight-Setup-1.10.0.exe)** · **[Download VSIX (VS Code / Cursor)](https://github.com/ArthurLauCS/PushRight/releases/download/v1.6.2/pushright-win32-x64-1.3.0.vsix)** · [SHA256 checksums](https://github.com/ArthurLauCS/PushRight/releases/download/v1.10.0/SHA256SUMS.txt)

Download `PushRight-Setup-1.10.0.exe` from [GitHub Releases](https://github.com/ArthurLauCS/PushRight/releases/tag/v1.10.0) and run it. It installs for the current user under `%LOCALAPPDATA%\Programs\PushRight` and needs no administrator rights.

- Windows 10 / 11 x64; built and checked on Windows x64.
- Install [Git for Windows](https://git-scm.com/downloads/win) and make `git` available on PATH.
- The installer offers English and Simplified Chinese. App language is selected independently.
- The installer is unsigned; Windows may show an unknown-publisher prompt. Verify against the release's `SHA256SUMS.txt` using `Get-FileHash .\PushRight-Setup-1.10.0.exe -Algorithm SHA256`.

Upgrading from 1.1.x removes the previous version automatically. Preferences are now stored in `%APPDATA%\PushRight\settings.json`; language, theme, time zone, diff colors, author styles and recent repositories from 1.1.x are not carried over and need to be set once again.

Configure your identity in Git or edit it per repository in the app:

```sh
git config --global user.name "Your Name"
git config --global user.email "you@example.com"
```

PushRight uses system Git credentials or SSH configuration. Complete authentication in a terminal first if needed; the app does not provide account sign-in or interactive terminal prompts.

New branch names in the creation dialogs must match `(fix|feat)_(S|C|SC)_lowerCamelCase`, for example `feat_S_userLogin` or `fix_SC_branchPicker`. The suffix starts with a lowercase letter and contains only ASCII letters and digits. The desktop new-branch dialog and editor picker let you choose a starting branch; the desktop new-worktree dialog also validates new branch names. Existing branch names are unaffected.

## Usage

Open a local repository, or pass its path when launching:

```powershell
& "C:\path\to\pushright.exe" "C:\path\to\repository"
```

### Diff colors

The top-right **Settings** popover's **Diff colors** dialog has a color picker each for added and deleted lines, with the theme colors and Blue / Orange, Purple / Gold and Cyan / Rose swatches, and previews the result as you pick. Preferences persist locally; **Restore original colors** follows the app theme again. Diff lines retain + / − markers and colored borders.

### Commit and push

1. Review changes, stage files, hunks or selected lines, and enter a commit message.
2. Check the remote and branch before pushing. When a branch name differs from its upstream, the app requires an explicit choice and recommends the same-name remote branch.
3. Push uses an explicit remote and branch refspec. Force push uses `--force-with-lease --force-if-includes`; check the destination and expected effect first.

For example, if local `feature/login` accidentally tracks `origin/main`, the dialog recommends `origin/feature/login` and makes the mismatch visible.

### Pull with Rebase instead of merge

Click **Pull**. The dialog shows the upstream and checks **Rebase instead of merge** every time, even if the previous pull used merge. The dialog cannot be skipped with “Don't show again.”

- Checked: explicitly runs `git pull --rebase`, overriding `pull.rebase=false` and branch-level merge preferences.
- Unchecked: explicitly runs `git pull --no-rebase`, which may create a merge commit. Keep the box checked when your team requires it.
- Commit or stash unfinished work first. Automatic stashing and updates to other local branch refs are disabled for this operation.
- On conflicts, resolve and **Continue**, or **Abort** to restore the previous local state. During rebase, “ours” is upstream plus commits already replayed; “theirs” is the local commit being replayed.

![PushRight 1.2.0: Pull with Rebase instead of merge checked by default](docs/images/pull-rebase-1.2.0.png)

This is a **pull strategy** for any current branch. It does not determine how a feature branch merges into `dev`, `main` or `master`, or approve a hosted PR/MR. Follow the repository's separate merge policy. Rebase rewrites replayed commit IDs; coordinate before rewriting shared history. See the [Git pull reference](https://git-scm.com/docs/git-pull).

### Individual author styles

Right-click an author to set that person's background and border. Styles use the raw email, falling back to the name only when email is absent. Identical names with different emails remain separate. Settings are saved locally across repositories.

Left-click an author to highlight their commits temporarily. Keyboard users can focus an author and press `Shift+F10` to open styling.

### Commit identity

The **Local changes** commit panel shows the effective Git name and email. **Edit identity** saves repository-level `user.name` and `user.email`, without changing global configuration or existing commits. Linked worktrees share repository configuration.

The app reports effective identities and overrides from environment variables, `author.*`, `committer.*` or worktree configuration. Amending preserves the original author; the panel shows the current committer.

### AI review

Open **AI review** from the sidebar, or jump straight to it from **Local changes** or the **Compare** page (available there when the right side is the current branch).

- **Three scopes**: **Working tree** (`HEAD` to working tree), **Branch commits** (current branch against a target branch), and **Commits + working tree**. Branch scopes compare from the common ancestor by default and remember the target branch per repository. Untracked text files can be included as whole-file additions; untracked symbolic links and files inside untracked linked folders are listed only and never read or sent.
- **Three-column layout and diff framing**: file tree with per-file analysis status and `+N −M` counts, the native diff view, and a two-tab notes panel (**This file** and **Global review**), all aligned on one header baseline. Both splitters can be dragged and both side panels collapsed, and zen mode works here too. **This file** opens with a **Whole-file summary** box (summary, risk counts, and block jump chips) above single-layer block cards (**Before**, **Why**, clickable **Details**, and **Possible new issues**). Clicking a block card, jump chip or global location chip marks that hunk in the diff with a yellow left rail and top bar (across unified, side-by-side and full-file views); clicking a detail item highlights the referenced lines inside the block with `▸`.
- **Global review**: runs a cross-file review across the whole selected scope along five dimensions (cross-file logic and data flow; interfaces, contracts and persistence compatibility; edge cases, error handling and concurrency; architecture and repository conventions; test and verification gaps). The **Global review** tab shows an overall verdict banner, dimension filters, and grouped findings with actionable **Fix:** advice and multi-file jump chips. **Re-run global review** refreshes the cross-file review from existing per-file notes without re-analyzing every file.
- **Block-level cache and file memory**: each Git hunk is cached by path and content across re-runs, scopes and worktrees, so unchanged blocks come back immediately. Re-analyzing a modified file carries a short memory of its last review (kept per scope kind, and per worktree for uncommitted scopes) so the AI notes whether earlier risks were fixed.
- **History**: single-file and full runs are saved locally (up to 30 per repository) under `%APPDATA%\PushRight\ai-review\`, so past notes stay readable even after commits land.
- **Marks and export**: mark blocks as **Reviewed** or **Needs AI re-check** with a one-line note. Re-check marks write `.ai-review/current.md` for an AI coding tool to pick up, kept out of `git status` via `info/exclude`; when a global review is present, high, medium and contract cross-file findings are included at the top of the export.
- **Resilient runs**: if a single file times out or hits a per-file request error, it is marked **Failed** and the rest of the run continues; two consecutive file failures or an unusable backend stops the run.
- **Ignore patterns**: in **AI settings**, add regular expressions one per line to match against repository-relative paths (for example `^tests/` or `_test\.rs$`). With **Ignore matching files** enabled above the file tree, **Analyze all**, **Re-analyze all**, global review and full-run snapshots skip matching files. Ignored files stay in the tree greyed out—unanalyzed ones show **Ignored**, analyzed ones keep their risk or re-check mark—and can still be viewed or analyzed one at a time.
- **Backends**: use local `agy` (no API key required, run read-only in plan mode with write, command, URL and MCP permissions denied) or an OpenAI / Anthropic-compatible API, with API keys stored in Windows Credential Manager.

### Large repositories and files

The initial view loads 2,000 commits; full history follows in the background. The graph uses a compact skeleton, checkpoints every 1,024 rows and visible-window metadata. Existing branch switches and ref renames reuse the graph when the set of starting commit IDs stays unchanged.

Editable diff reads retain at most 4 MiB + 1 byte. Larger patches or previews beyond 5,000 lines offer read-only pages of 1,000 lines; lines beyond 64 KiB are clipped with a notice. Whole-file staging and commits remain available.

Measurements on a local Linux repository with 1.48 million commits and a 128 MiB file, including scope and reproduction commands, are in the [performance report (Chinese)](docs/PERFORMANCE.md).

### Included features

- Repository tabs sized to their content on the top row, shrinking together when crowded; drag to reorder, double-click or right-click to rename (handy for several worktrees of one repository). Each tab shows the checked-out branch. Recent repositories and session restoration.
- Virtualized graph, branches, tags, persistent commit info strip and file diffs with inline word-level highlights and `+N −M` file line counts; drag to select diff text and copy it with `Ctrl+C`; zoom code with `Ctrl+=` / `Ctrl+-` / `Ctrl+0`; zen mode fills the window with the file list and the diff.
- Pull / merge requests for GitHub and GitLab (including self-hosted servers): list, details with checks, reviews, commits and changed files; check out, merge, approve, close and create; on GitLab pick the assignee and reviewer when creating and change the reviewer later; comment on selected diff lines and read existing line comments. Tokens come from environment variables, `gh` or Git credentials, or are pasted once and kept in Windows Credential Manager.
- Stage, unstage, commit and amend; file, hunk and selected-line operations; change groups that commit named sets of files one at a time.
- Review marks on Local Changes: a file changed after you reviewed it shows only the new changes, and reviewed files can be hidden.
- AI review page with three scopes, whole-file summary, 5-dimension cross-file global review, yellow diff framing and line highlighting, block-level cache, incremental file memory, review history, `.ai-review/current.md` export, regex ignore patterns, and local `agy` or OpenAI / Anthropic-compatible API backends.
- Create, switch, rename and delete branches; merge, rebase, cherry-pick, revert, reset and tags.
- Fetch, explicit Pull mode, destination-aware Push and stashes.
- Worktrees, with an overview across repositories and cleanup of merged ones; conflict resolution, Continue and Abort.
- Repository tools: arbitrary revision/branch and merge-base comparisons, reviewed files, remote URLs, interactive rebase and reflog recovery.
- Before/after PNG/JPEG/GIF/WebP/BMP/ICO previews; clone and initialize from the welcome page.
- English / Simplified Chinese, light / dark themes, resizable panels, individual author styles, operation explanations and command logs.

App text, tooltips, explanations and app-generated errors are translated. Repository content, commit messages, branch names and raw Git/OS output stay verbatim. Native OS dialogs use the system language.

## VS Code / Cursor extension

Extension **1.3.0** activates as soon as a workspace with a Git repository opens, so Source Control shows its changes within seconds of opening a window and diff tabs from the last session reopen. It also follows terminal commits in linked worktrees and submodules, and the branch picker opens the worktree that already has a branch checked out. Open Commit Graph shows the repository in the desktop app. The sidebar graph keeps inline commit file lists and native diffs, Auto / All / branch filters, same-name push, submodule discovery, a fixed-order branch list with the checked-out branch ticked, and batch local ignore / tracking controls.

The same engine runs inside VS Code. Install the Windows x64 extension from [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=AthurLau.pushright) or download the VSIX from [GitHub Releases](https://github.com/ArthurLauCS/PushRight/releases/tag/v1.6.2). See the [extension guide](extension/README.md) for requirements and limits. To build from source:

```sh
pnpm install --frozen-lockfile
pnpm ext:package
code --install-extension extension/pushright-win32-x64-1.3.0.vsix
```

- **Source Control panel**: staged, unstaged and conflicted files; stage, unstage or discard files or selected lines; commit and amend; gutter change markers and Explorer badges. On first use PushRight explains what turning off VS Code's built-in Git means and lets you decide.
- **Push and pull checks**: Pull asks every time with **Rebase instead of merge** checked. Push recommends the same-name remote branch when the upstream has a different name, and the status bar warns about the mismatch. Force push uses `--force-with-lease --force-if-includes` and asks twice.
- **Authors in the editor**: author, date and subject at the end of the current line, with a hover card; whole-file blame (`Alt+B`) colored by author or by age; CodeLens above files, classes and functions; a status bar item. Author styles set in the commit graph also apply here, and "Highlight Only This Line's Author" marks that author's lines in the file and scrollbar.
- **History**: file history that follows the active editor, line history for a selection, previous / next revision (`Alt+,` / `Alt+.`), compare with any branch, tag or commit, and commit search by message, author, file, changed text or ID.
- **Commit graph**: "PushRight: Open Commit Graph" and "Show in Commit Graph" open the repository in the PushRight desktop app (an already running instance switches to it). Set `pushright.desktopPath` if the app is not installed in the default location.

Not included yet: macOS, Linux and remote (WSL / SSH) builds, issue integration. Submodules must already be initialized.

## Current limits

- Pull / merge requests show descriptions as plain Markdown text; line comments can be posted and read but not replied to, edited or resolved; labels, milestones, GitHub reviewers and creating from forks are not supported yet. GitLab merge requests take one assignee and one reviewer, the limit of GitLab Free. Issues are not integrated.
- Visible rows are virtualized, but complete history is still read in the background.
- Large patches offer read-only pages that rescan the Git stream; Git may still consume time and memory before producing output. Partial staging/discard remains limited to 4 MiB patches.
- The graph has at most 24 lanes, reduced by available width. Highly parallel histories can omit connections.
- Change groups, review marks and AI review are in the desktop app only (change groups and review marks work on whole files); the extension does not have them yet.
- AI review requires either local `agy` installed and signed in, or an API key for an OpenAI / Anthropic-compatible endpoint. Changed code in the selected scope is sent to the chosen backend during analysis.
- No automatic updates or macOS / Linux installers yet.
- Undo covers some local operations, not every Git action. Check prompts before destructive operations.

## Development

Requires Rust stable, MSVC C++ tools and Windows SDK for the desktop app; Node.js 24 and pnpm for the extension; [Inno Setup 6](https://jrsoftware.org/isinfo.php) for the installer.

```powershell
.\scripts\fonts.ps1                       # downloads MapleMono-CN.zip and extracts Regular and Bold (~18 MB each, ~37 MB total, not in git)
cargo run -p pushright -- C:\path\to\repo
cargo test --workspace
pnpm install --frozen-lockfile
pnpm check
pnpm test
pnpm desktop:build   # installer: target\installer\PushRight-Setup-<version>.exe
pnpm ext:build       # VS Code extension: engine sidecar, sidebar graph and host
pnpm ext:smoke       # runs the extension inside a throwaway VS Code profile
```

The app icon comes from `crates/app/assets/icon.svg` and `icon-small.svg`; after editing them run `python scripts/icon.py`.

| Path | Responsibility |
| --- | --- |
| `crates/app/` | Desktop app: native interface (gpui), English and Simplified Chinese text, icon and fonts |
| `crates/engine/` | Rust Git engine: gix reads and Git CLI operations |
| `crates/sidecar/` | The engine as a child process for the VS Code extension |
| `extension/` | VS Code extension: source control, blame, history and the sidebar commit graph |
| `src/lib/` | Svelte components and text packs used by the extension's sidebar graph and host |
| `installer/` | Inno Setup script for the desktop installer |
| `tests/` | Extension and shared-module regression checks |

## Feedback and licenses

Report problems in [Issues](https://github.com/ArthurLauCS/PushRight/issues) with the version, OS, reproduction steps and relevant logs. Remove credentials and private repository information before sharing logs.

Third-party notices are in [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) and included in the installation. PushRight is licensed under the [MIT License](LICENSE).
