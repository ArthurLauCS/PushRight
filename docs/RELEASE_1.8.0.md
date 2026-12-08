# PushRight 1.8.0 — AI review and ignore patterns

新增「AI 审查」页，在提交前逐块解释改动、标出可能的新问题，并用块级缓存、增量文件记忆、审查历史和正则忽略规则把日常审查接进工作流；支持本机只读 `agy` 或 OpenAI / Anthropic 兼容接口。

Adds an **AI review** page that explains every changed block and flags possible new issues before you commit, with block-level caching, incremental file memory, review history and regex ignore patterns, backed by local read-only `agy` or an OpenAI / Anthropic-compatible API.

## AI review

- **三种范围**：支持「工作区」（`HEAD` 到当前工作区）、「分支已提交」和「已提交 + 工作区」。分支范围默认从共同祖先比较，按仓库记住目标分支并在首次使用时推荐常见主干分支。工作区范围可选包含未跟踪文本文件（当作整文件新增）；未跟踪的符号链接和未跟踪链接目录（如 Windows junction）里的文件只列出，不读取也不发给 AI。
  **Three scopes**: **Working tree** (`HEAD` to the working tree), **Branch commits** and **Commits + working tree**. Branch scopes compare from the common ancestor by default, remember the target branch per repository and suggest a default on first use. Working-tree scopes can include untracked text files as whole-file additions; untracked symbolic links and files inside untracked linked folders (such as Windows junctions) are listed only and never read or sent.
- **三栏布局与入口**：文件树（带每文件分析状态）| 原生 diff | AI 评注，两条分隔线可拖动并记住宽度，左右两栏可收起，也支持禅模式；点评注卡片会把 diff 滚到对应块。除侧栏入口外，「本地更改」和「版本比较」页都提供快捷按钮（版本比较页在右边不是当前分支时停用并提示）。
  **Three-column layout and entry points**: file tree (with per-file analysis state) | native diff | AI notes, with draggable persisted splitters, collapsible side panels and zen mode; clicking a note card scrolls the diff to that block. Accessible from the sidebar and via shortcuts on **Local changes** and the **Compare** page (disabled there with a tip when the right side is not the current branch).
- **按块缓存、文件记忆与仓库规范**：一个 Git 差异块即一个缓存块（按路径和内容），重跑、换范围或跨工作树时未改动的块直接复用；全量分析跳过全命中的文件，优先从当前查看的文件开始并逐文件回显。改过的文件带着上次审查的简短记忆（按范围类型分开，含未提交改动的范围还按工作树分开，不串范围也不串工作树），说明上次指出的风险是否已修复。仓库规范摘要按规则与格式化文件的哈希缓存。
  **Block cache, file memory and repository conventions**: each Git hunk is cached by path and content, so unchanged blocks return immediately across re-runs, scopes and worktrees; full runs skip fully cached files, start with the file you are viewing and stream results file by file. Modified files carry a short memory of their last review (kept per scope kind, and per worktree for scopes with uncommitted changes, so conclusions never leak across scopes or worktrees) and report whether earlier risks were fixed. A repository conventions summary is cached by the hash of rule and formatter files.
- **历史与存储**：每次单文件和全量分析都记入审查历史（每仓库留最近 30 条，14 天未用的孤立块自动清理），代码提交后也能回看。缓存、记忆和历史存在 `%APPDATA%\PushRight\ai-review\`，同一仓库的页签和关联工作树共用一份文件，工作区记忆和全局要点在里面按工作树分开。
  **History and storage**: every single-file and full run is kept in review history (last 30 per repository; orphaned blocks unused for 14 days are pruned) and stays readable after changes are committed. Cache, memory and history live under `%APPDATA%\PushRight\ai-review\`, one file per repository shared across tabs and worktrees, with working-tree memory and top points kept per worktree inside it.
- **复核标记与导出**：每块可标「已审核」或「需 AI 复核」并写一句批注；复核批注写出到 `.ai-review/current.md` 供外部 AI 编程工具回修，并通过 `info/exclude`（关联工作树写主仓库的）排除，不进 `git status`。
  **Marks and export**: each block can be marked **Reviewed** or **Needs AI re-check** with a one-line note; re-check marks write `.ai-review/current.md` for an AI coding tool to pick up, excluded from `git status` through `info/exclude` (the main repository's for linked worktrees).
- **错误容错**：单文件超时、遇到非鉴权 HTTP 错误（如 400 / 413）、请求中途断连或偶发 `agy` 错误时，该文件标为「出错」并继续处理其余文件；连续两个文件出错，或后端本身不可用（找不到 `agy`、无法启动、缺少 Key / 模型、401 / 403、连不上接口）时停止本轮。
  **Error handling**: a file that times out, hits a non-auth HTTP error (such as 400 / 413), drops mid-request or hits a one-off `agy` error is marked **Failed** and the run moves on; two consecutive file failures or an unusable backend (`agy` missing or unable to start, no key or model, 401 / 403, API unreachable) stops the run.
- **审查后端**：支持本机 `agy`（免 API Key，只读：禁用写入、命令、URL 和 MCP 权限并启用 plan 模式，每轮复用一个会话）或 OpenAI / Anthropic 兼容接口，API Key 存在 Windows 凭据管理器里。
  **Backends**: local `agy` (no API key; read-only with write, command, URL and MCP permissions denied plus plan mode, reusing one session per run) or OpenAI / Anthropic-compatible APIs with keys stored in Windows Credential Manager.

## Ignore patterns

- **设置与校验**：「AI 设置」新增「忽略文件（正则）」多行输入框，每行一条正则，对仓库相对路径（`/` 分隔）做子串匹配（例如 `^tests/`、`_test\.rs$`）。写错正则或整组超出大小上限时按行号报错并禁止保存；手动改坏配置文件里的规则时会跳过并在开关下显示错误条数。
  **Settings and validation**: **AI settings** adds an **Ignored files** multi-line field taking one regular expression per line, matched as a substring against repository-relative paths using `/` separators (for example `^tests/` or `_test\.rs$`). Invalid lines or oversized rule sets report the line number and reason and block saving; invalid patterns edited by hand in `settings.json` are skipped and counted beneath the switch.
- **开关与跳过范围**：文件树上方新增「忽略匹配文件」开关并显示命中数（分析进行中停用）。打开后，「全量分析」和「全部强制重审」跳过命中文件，全局要点和全量历史快照也不包含它们；范围里没有其他可分析文件时两个全量按钮停用并提示。
  **Switch and full-run skipping**: an **Ignore matching files** switch above the file tree shows the match count (disabled while a run is in progress). When turned on, **Analyze all** and **Re-analyze all** skip matching files and leave them out of top points and full-run snapshots; when no other analyzable files remain, both buttons are disabled with a tip.
- **文件树显示与单文件分析**：命中的文件仍留在文件树里并变灰——未分析的标「已忽略」，已分析过的照常显示风险或复核标记；diff 查看、单文件分析和已有缓存评注不受影响。
  **Tree state and single-file analysis**: matching files stay in the tree greyed out—unanalyzed ones show **Ignored**, while analyzed ones keep their risk or re-check mark; viewing their diff, running single-file analysis and reading cached notes all still work.

## Validation

- `cargo test --workspace`: all tests passed.
- The three scopes, settings, history, re-check marks, continuing past single-file errors, multi-worktree cache/memory isolation and ignore patterns were exercised in isolated desktop instances through simulated input (mostly with a fake `agy`, plus a real `agy` single-file analysis).
- The release build of the desktop app was launched before packaging; the installer was not test-installed. The exe imports no VCRUNTIME / MSVCP DLLs.
- Windows x64 only; the installer is unsigned.

## Downloads

- `PushRight-Setup-1.8.0.exe` — Windows x64 desktop installer.
- `PushRight-1.8.0-source.zip` — Source code from the release tag.
- `SHA256SUMS.txt` — SHA-256 checksums for both artifacts.

The VS Code / Cursor extension is unchanged; extension 1.3.0 stays available from VS Code Marketplace and the [1.6.2 release](https://github.com/ArthurLauCS/PushRight/releases/tag/v1.6.2).
