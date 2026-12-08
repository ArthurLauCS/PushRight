# PushRight 1.9.0 — Cross-file global review and diff framing

升级「AI 审查」页：新增面向整个范围的 5 维度跨文件全局深度审查、单文件全文修改概览，以及重做的右栏卡片与 Diff 黄色高亮框选，让全局问题、单块改动和具体代码行一眼对应。

Upgrades the **AI review** page with a five-dimension cross-file **Global review**, whole-file summaries, a redesigned notes panel and yellow diff framing that links review cards and detail items straight to the changed lines.

## Global review

- **跨文件 5 维度深度审查**：「全量分析」完成后，针对范围内所有已分析的改动块（开启「忽略匹配文件」时跳过命中文件）执行跨文件审查，覆盖 5 个维度：跨文件逻辑与数据流；接口、契约与持久化兼容；异常、边界与并发；架构职责与仓库规范；测试与验证缺口。结果给出 1 句提交结论、2–3 句跨文件总览，以及按风险等级和维度组织的发现（含标题、运行时影响、建议处理和可点击的改动块位置）；整体风险等级取最重的发现，没有真问题的维度留空不凑数。使用本机 `agy` 时，可额外查阅直接调用方或测试文件（最多查 3 次）。
  **Cross-file five-dimension review**: after **Analyze all** finishes, PushRight runs a cross-file review across all analyzed blocks in scope (skipping ignored files when **Ignore matching files** is enabled) along five dimensions: cross-file logic and data flow; interfaces, contracts and persistence compatibility; edge cases, error handling and concurrency; architecture and repository conventions; and test and verification gaps. The result includes a one-line commit verdict, a two-to-three-sentence overview and structured findings (severity, dimension, title, runtime impact, suggested fix and clickable block locations); overall severity follows the highest finding, and dimensions with no real issue stay empty. When running on local `agy`, it may inspect direct callers or tests up to three times.
- **仅重跑全局审查**：新增「仅重跑全局审查」按钮，直接复用已分析的改动块重新生成全局深度审查并记入全量历史，无需重审每个文件。如果本轮没有新分析任何文件且未产出结果，不会写入空白历史，继续保留上一次的审查结果。
  **Re-run global review**: a **Re-run global review** button regenerates the cross-file review from already analyzed blocks and records a full-run history entry without re-analyzing every file. If nothing new was analyzed and no result is returned, no history entry is recorded and the previous review stays visible.
- **全局深度审查页签与旧数据兼容**：右栏第二个页签升级为「全局深度审查 N 项」（英文界面为 `Global review · N`），展示顶部结论横幅、5 维度筛选条，以及按维度分组的发现卡片（带绿色「建议处理：」条和可跳转的多文件位置芯片）。1.8.0 留下的旧版扁平「全局要点」仍可照常显示。
  **Global review tab and legacy compatibility**: the second right-panel tab becomes **Global review · N**, showing a verdict banner, five-dimension filter chips and findings grouped by dimension with a green **Fix:** bar and clickable multi-file location chips. Flat top points saved by 1.8.0 continue to display normally.
- **复核文件导出联动**：存在全局深度审查结果时，导出 `.ai-review/current.md` 会在顶部一并附上高、中、契约三级的跨文件发现（含建议处理和涉及位置），方便外部 AI 编程工具连同单块批注一起处理。
  **Export with cross-file findings**: when a global review is available, exporting `.ai-review/current.md` prepends high, medium and contract cross-file findings—with their suggested fixes and block locations—above the per-block re-check marks.

## Notes panel and diff framing

- **单文件全文修改概览**：单文件分析额外产出 1–2 句「整个文件这次改了什么」的全文概览，覆盖本次新分析与缓存复用的全部改动块，并按文件所有块的指纹集合缓存，换范围或跨工作树均可复用；文件内容变化后自动失效，直到重新分析。1.8.0 缓存下来的文件没有该字段时，概览框自动降级为列出各块标题，不额外发请求。
  **Whole-file summary**: single-file analysis now adds a one-to-two-sentence overview covering both newly analyzed and cached blocks, stored under the fingerprint set of all blocks in the file so it reuses across scopes and worktrees and clears automatically when the file's blocks change. Files cached by 1.8.0 without a summary fall back to listing their block titles without making extra requests.
- **当前文件右栏改版**：「当前文件 N 块」页签（英文界面为 `This file · N`）顶部新增蓝色「全文修改概览」框，集中显示摘要、块数与风险计数、块跳转芯片和缓存复用信息。下方改动卡片左侧带风险色条，选中时切为黄色边框并标「Diff 已框选」；卡片内部依次呈现「改之前 → 为什么改」、可点击的「逐点拆解」（英文界面为 `Details`，带行号芯片和依据标签）以及「可能的新问题」框（有风险时按等级着色，无风险时收成一行绿条）。
  **Redesigned This file tab**: **This file · N** opens with a blue **Whole-file summary** box holding the overview, block and risk counts, quick-jump chips and cache reuse info. Each block card below carries a left severity stripe, switches to a yellow border with a **Framed in diff** badge when selected, and lays out **Before** / **Why**, clickable **Details** (with line chips and reason badges) and **Possible new issues** (tinted by severity, or collapsed into a compact green bar when clear).
- **Diff 黄色框选与行级点亮**：点击改动卡片、概览跳转芯片或全局位置芯片，diff 视图会围绕该块绘制黄色外框，并在第一行右上角显示「块 N · Lx–Ly · 风险等级」标签，统一视图、并排视图和整文件视图均适用。点击「逐点拆解」中的细项时，框内对应行以 `▸` 标记、加粗行号和加深底色点亮。点跳转芯片或位置芯片会自动切到目标文件并把对应卡片滚到右栏顶部；diff 尚未读完时点击会等加载完成后再框选，切换整文件、上下文行数、忽略空白或并排视图后会自动将框滚回视野，正在查看的文件重新分析完成后框标签与点亮行同步刷新。
  **Yellow diff framing and line highlighting**: clicking a block card, summary jump chip or global location chip draws a yellow frame around the hunk in unified, side-by-side and full-file diff views, labeled `Block N · Lx–Ly · severity` at the top right. Clicking a row in **Details** highlights the referenced lines inside the frame with `▸`, bold line numbers and a deeper tint. Jump and location chips switch files and scroll the card to the top of the right panel; clicks made while a diff is still loading frame the block once loaded, toggling full file, context lines, ignore whitespace or side-by-side scrolls the frame back into view, and re-analyzing the current file updates the frame label and highlighted lines.
- **评注文字行内样式**：评注正文支持反引号行内代码样式，每句可用 `**重点**` 标出 1–2 个关键词并按所在区域语义着色；旧缓存里没有这些记号的纯文本照常显示。
  **Inline note formatting**: review prose renders backtick code snippets as monospace chips and allows one or two `**bold**` keywords per sentence tinted by section semantics, while plain text from earlier caches renders unchanged.

## Validation

- `cargo test --workspace`: all tests passed.
- Verified in isolated desktop runs across dark and light themes, short continuous-diff files, the 1024×640 minimum window size, zen mode, English UI, side-by-side and full-file views, read-only history details, and display-preference toggles keeping the diff scroll position after framing.
- Completed a multi-dimensional review pass (bug, style and performance) before release and fixed all confirmed findings.
- The release executable imports no VCRUNTIME / MSVCP DLLs; an installer built from the same code was verified with a silent in-place install (installed executable hash matches the build output).
- Windows x64 only; the installer is unsigned.

## Downloads

- `PushRight-Setup-1.9.0.exe` — Windows x64 desktop installer.
- `PushRight-1.9.0-source.zip` — Source code from the release tag.
- `SHA256SUMS.txt` — SHA-256 checksums for both artifacts.

The VS Code / Cursor extension is unchanged; extension 1.3.0 stays available from VS Code Marketplace and the [1.6.2 release](https://github.com/ArthurLauCS/PushRight/releases/tag/v1.6.2).
