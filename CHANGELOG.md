# Changelog

Each version has one section headed `## <version>`. The release workflow
publishes that section, unchanged, as the GitHub Release notes and refuses to
publish a version without one, so write it before pushing the tag. Write for
users: what changed for them and what they need; leave maintainer reminders
out. Versions before 0.2.0 are described on their GitHub Releases.

## 0.2.1

### 更新内容

- **仓库地址显示为可读的文字**：Subversion 面板里修订号旁的仓库地址，中文等非 ASCII 目录名不再显示成 `%E4%B8%AD` 这样的编码，`%2F` 也显示为 `/`。目录名里的 `#` 和 `?` 仍显示为 `%23` 和 `%3F`。

需要自行安装 Subversion 1.8 或更新版本（`svn` 在 PATH 中可用）。

---

### Changes

- **Readable repository address**: in the Subversion panel, the address beside the revision number now shows Chinese and other non-ASCII directory names as text instead of escapes such as `%E4%B8%AD`, and `%2F` as `/`. A `#` or `?` in a directory name still shows as `%23` or `%3F`.

Requires Subversion 1.8 or newer, installed by the user (`svn` on PATH).

## 0.2.0

Lithe 桌面端的 Subversion 版本控制插件，支持 macOS（Apple Silicon 与 Intel）和 Windows（x64 与 ARM64），插件契约 v0（`requires: { "vcsProviders": 0 }`），日志接入统一的插件诊断（`litheLogging: 0`）。

### 更新内容

- **新增 Windows 支持**：提供 x64 和 ARM64 两个安装包。
  - 状态、Diff、历史和注解里的文件路径都能正确显示。
  - 中文等非 ASCII 文件名在提交、回滚、添加、删除时不会乱码。
  - 提交信息不再带 Windows 换行符，历史和注解里显示正常。
  - 一次选中大量文件提交或回滚时，不会超出 Windows 命令行长度限制。
- **不再需要 Node.js**：后端改为用官方 Rust 插件 SDK 编译的原生程序，Lithe 直接从插件包启动。0.1.x 要求另装 Node.js 20.3+ 并在工具链里识别到它，现在都不需要了。
- **功能全部保留**：文件状态、与基线版本对比（Diff）、提交历史和单个文件的历史、逐行注解、提交、回滚、更新、添加/删除/移动文件、解决冲突、清理（cleanup）。
- macOS 安装包改为通用程序，Apple Silicon 和 Intel 共用一个包。
- 每个安装包附带第三方许可证清单 `THIRD_PARTY_LICENSES.txt`。
- 插件市场图标改为纯填充样式，在 Lithe 插件市场中显示正常。

需要自行安装 Subversion 1.8 或更新版本（`svn` 在 PATH 中可用）。

---

Subversion provider for Lithe Desktop on macOS (Apple Silicon and Intel) and Windows (x64 and ARM64), plugin contract v0 (`requires: { "vcsProviders": 0 }`), with structured plugin diagnostics (`litheLogging: 0`).

### Changes

- **Windows support**: packages for x64 and ARM64.
  - File paths show correctly in status, diffs, history, and annotations.
  - Non-ASCII file names (for example Chinese) stay intact when committing, rolling back, adding, or deleting.
  - Commit messages no longer carry Windows line endings, so history and annotations show them cleanly.
  - Committing or rolling back a large selection no longer runs past the Windows command-line length limit.
- **Node.js is no longer required**: the backend is now a native program built with the official Rust plugin SDK, and Lithe starts it straight from the package. 0.1.x needed Node.js 20.3+ installed and detected as a toolchain; that is gone.
- **All features kept**: file status, diff against the base revision, repository and file history, line annotations, commit, rollback, update, add/delete/move, conflict resolution, and cleanup.
- The macOS package is now a universal program shared by Apple Silicon and Intel.
- Each package includes `THIRD_PARTY_LICENSES.txt` for its third-party dependencies.
- The marketplace icon is now fill-only and renders correctly in the Lithe plugin marketplace.

Requires Subversion 1.8 or newer, installed by the user (`svn` on PATH).
