# PushRight 1.10.0 — Soft-crafted UI redesign and layout fixes

全面重设计 PushRight 桌面版界面：全应用统一为 Maple Mono CN 常规与粗体字族、顶栏收口为两层并新增右上角设置弹层与 48px 图标导航轨、增强 Diff 顶栏与词级高亮、统一四处文件列表与 `+N −M` 行统计、提交历史改为常驻提交信息条、AI 审查卡片收口为单层，并彻底修复对话框/操作说明/提交搜索塌缩及窄窗布局问题。

Redesigns the PushRight desktop interface with a soft-crafted palette, unifies every UI and code role on bundled Maple Mono CN Regular and Bold, compacts the header into two tiers with a top-right Settings popover and collapsible 48 px icon rail, adds word-level inline diff highlights and `+N −M` file line counts, keeps commit info visible above files and diffs, simplifies AI review cards to a single layer, and fixes modal/dialog/search collapse and narrow-window layout bugs.

## Desktop UI redesign

- **全应用统一字族与旧字体清理**：桌面端 UI、标题、正文与代码全部统一为随应用打包的 **Maple Mono CN**（常规 + 真粗体），建立 12 / 13 / 14 / 15 / 20 px 五档字号与 1.35 / 1.6 行高，不再加载和打包思源宋体与霞鹜文楷；安装包覆盖升级时会自动清理安装目录中已停用的两个旧字体文件（约 50 MB）。
  **Unified font family and installer cleanup**: UI labels, headings, prose and code all use bundled **Maple Mono CN** (Regular and true Bold) with a five-step type scale (12 / 13 / 14 / 15 / 20 px) and 1.35 / 1.6 line heights. Noto Serif SC and LXGW WenKai are no longer bundled or loaded, and upgrading over an earlier install automatically deletes those two retired font files (~50 MB) from the install folder.
- **两层顶栏、设置弹层与 48px 极窄图标轨**：顶部三层收口为两层（仓库页签行 + 仓库动作与分支栏），语言、时区、主题、差异配色与自动刷新/获取统一收进右上角「设置」弹层；多页签排不下时一起缩窄，保证「+」始终可见。进入「本地更改」「AI 审查」时左侧默认收起为 48px 图标导航轨（带未提交改动角标，随时一键展开），进入「提交历史」默认展开分支栏。
  **Two-tier header, Settings popover and 48 px icon rail**: the three-row top chrome collapses into two rows (repository tabs plus repository actions and branch bar), moving Language, Time zone, Theme, Diff colors and Automatic refresh and fetch into a top-right **Settings** popover; crowded tabs shrink together so `+` never clips. Opening **Local changes** or **AI review** defaults the sidebar to a 48 px icon rail (with an uncommitted-change badge and one-click toggle), while **All commits** expands the branch list.
- **Diff 顶栏强化、词级高亮与平滑并排拖动**：Diff 顶栏左侧固定展示状态字母、淡色目录、粗体文件名与 `+N −M` 统计，窄窗下工具按钮自动换行；新增行内词级差异高亮；行号去除半透明保证对比度；AI 块联动改为 3px 左强调轨 + 块顶细条不遮挡代码；并排分隔条拖动只在内存中实时更新，松手后单次写盘且不重拉 Git diff。
  **Diff header, word-level highlights and smooth split resize**: the diff header shows the status letter, muted directory, bold file name and `+N −M` counts on the left and wraps toolbar buttons when narrow. Inline word-level diff highlights mark changed spans within modified lines, line numbers drop reduced opacity for contrast, AI review blocks use a 3 px left rail and top bar without covering code, and dragging the side-by-side divider updates in memory and persists once on release without re-running Git.
- **统一文件列表、常驻提交信息条与本地更改收口**：本地更改、提交详情、AI 审查与拉取请求四处文件树统一为 30px 行高、3px 左选中轨与右侧 `+N −M` 统计（引擎仅对存在已跟踪改动的侧计算行数）。提交历史底部新增常驻提交信息条（标题、作者、时间、一键复制提交号、展开完整正文），选文件不再遮挡提交说明；提交图多引用折成 `+N`。本地更改移除内部三条分隔条，合并为单一可滚动手风琴列表并固定底部提交撰写区。
  **Unified file rows, persistent commit strip and single-scroll Local changes**: file lists in Local changes, Commit detail, AI review and Pull / merge requests share a 30 px row with a 3 px selection rail and right-aligned `+N −M` counts (computed only for sides with tracked edits). Commit history keeps a persistent commit info strip (subject, author, date, copy hash, expandable body) above the files and diff, and folds extra graph ref badges into `+N`. Local changes replaces three inner splitters with one scrollable accordion list above a pinned commit composer.
- **AI 审查单层卡片与三栏基线对齐**：三栏顶栏统一齐平于 38px 水平基线；拆除多层嵌套卡片，单层柔和圆角块内以浅底区展示「改之前 / 改因」、可点亮代码行的「逐点拆解」和清晰风险提示条。
  **Single-layer AI review cards and aligned headers**: all three AI review panes align on a 38 px header baseline, and nested cards flatten into single-layer rounded blocks with tinted Before / Why sections, clickable Details and clear risk callouts.

## Modal, dialog and narrow-window fixes

- **修复对话框、操作说明与提交搜索塌缩**：根治可滚动内容区在自适应高度弹窗内塌缩为 0px 的问题，恢复仓库设置、新建分支、贮藏、AI 设置、修改背景、差异配色、自动同步等全部模态对话框、操作说明列表和提交搜索结果抽屉的完整显示与滚动。
  **Fixed 0 px collapse in dialogs, Git guide and commit search**: fixed scrollable bodies collapsing to zero height inside auto-sized modals and drawers, restoring all confirmation and settings dialogs, the Git guide list and commit search results.
- **仓库设置分节重排与即时读取**：仓库设置将仓库路径移至副标题，按「撤销提交 / 提交 / 外部工具 / 拉取·合并请求」四组分节，并在打开前后台重读外部工具配置。
  **Sectioned Repository settings**: moved the repository path to a subtitle, grouped fields under Revert, Commit, External tools and Pull / merge requests, and refreshed external tool settings before opening.
- **窄窗、多语言与对比度收口**：修复设置弹层中时区提示遮挡下拉搜索框的问题，中文界面同步切换底层组件语言（搜索框显示「搜索...」）；修复中文侧栏导航硬截断、本地更改底栏 3 行挤压与左右顶栏错位、1024×640 窄窗下 AI 审查中栏裁掉禅模式按钮、版本选择器下拉折行、仓库工具窄窗折成 4 行、欢迎页缺少滚动条及多处文字对比度问题；危险确认弹窗输入框内按回车不再直接确认。
  **Narrow-window, locale and contrast polish**: moved the time-zone tooltip off the dropdown search box, synced gpui-component's locale so built-in inputs localize in Simplified Chinese, fixed sidebar nav clipping, Local changes composer wrapping and header alignment, AI review diff toolbar clipping at 1024×640, RevisionPicker line wrapping, Repository tools tab wrapping, welcome-page scrolling, semantic text contrast across views, and Enter-key guard on danger dialogs.

## Upgrade notes

- **并排 diff 左右比例重置**：升级到此版本后，并排 diff 的左右栏比例会一次性回到 50%，之后照常记住你的调整。
  **Side-by-side diff split reset**: upgrading to 1.10.0 resets the side-by-side diff split ratio once to 50%, then remembers adjustments as before.
- **自动清理旧字体**：覆盖安装会自动删除安装目录里不再使用的 `NotoSerifSC-VF.ttf` 与 `LXGWWenKai-Regular.ttf`。
  **Retired font cleanup**: upgrading removes the retired `NotoSerifSC-VF.ttf` and `LXGWWenKai-Regular.ttf` files from the installation directory.

## Validation

- `cargo test --workspace`: all engine and desktop app tests passed.
- Verified in isolated desktop runs across dark and light themes at 1440×860 and 1024×640: Repository settings, Git guide, New branch, Diff colors, Automatic refresh and fetch, AI settings, Commit search, Settings popover and time-zone search, Local changes, AI review, Repository tools, Revision picker, Worktree overview and Welcome page.
- Completed a multi-dimensional review pass (bug, style and performance) on the UI redesign and fixed all confirmed findings.
- The release executable imports no VCRUNTIME / MSVCP DLLs; the Windows installer was verified with a silent in-place upgrade removing the retired fonts.
- Windows x64 only; the installer is unsigned.

## Downloads

- `PushRight-Setup-1.10.0.exe` — Windows x64 desktop installer.
- `PushRight-1.10.0-source.zip` — Source code from the release tag.
- `SHA256SUMS.txt` — SHA-256 checksums for both artifacts.

The VS Code / Cursor extension is unchanged; extension 1.3.0 stays available from VS Code Marketplace and the [1.6.2 release](https://github.com/ArthurLauCS/PushRight/releases/tag/v1.6.2).
