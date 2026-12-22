# Sean Toolbox Agent 指南

## 项目与入口

Rust workspace + Slint 桌面工具箱，Windows 优先。[README](README.md) 介绍产品与下载，[使用指南](docs/USAGE.md) 说明当前行为和配置，[开发指南](docs/DEVELOPMENT.md) 说明构建、测试与模块结构。术语见 [CONTEXT.md](CONTEXT.md)。

常驻宿主 `toolbox-host`（`sean-toolbox`）负责单实例、快捷键、托盘、配置保存、窗口 worker、Skills 后台调度和剪贴板 worker；Slint、SQLite 与项目查询位于按需启动的 `toolbox-ui`（`sean-toolbox-ui`）中。两个程序配套分发。

## 开发与验证

仓库根目录的标准检查：

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

- 工具链由 `rust-toolchain.toml` 固定，验证使用 `--locked`。依赖变更时由 Cargo 更新锁文件；无关修改保持现有依赖。
- 上述三项是最低门禁。CI 的平台矩阵与依赖安装见 [.github/workflows/ci.yml](.github/workflows/ci.yml)。Windows 本地构建的 MSVC/GNU 选择见开发指南。
- X11 用例标为 ignored，由 `crates/toolbox-windows/tests/run-x11-smoke.sh` 运行。宿主与界面测试入口是 `scripts/smoke_host.py`、`scripts/smoke_appearance.py`，参数见开发指南。
- 桌面集成测试使用独立 Xvfb、Openbox、xterm 和临时用户目录。测试配置用绝对路径 `SEAN_TOOLBOX_CONFIG` 指定，保持用户现有配置和桌面状态。
- 窗口焦点、系统授权、缩放、多显示器和文件对话框在对应系统验收。VS Code fixture 测试覆盖历史数据和启动参数，报告中注明验证范围。
- 单元测试随模块放置，跨模块测试放 `crates/*/tests/`。按行为风险选择测试或桌面验收，项目未要求强制 TDD。
- `docs/VALIDATION.md` 保存带日期的历史结果；新结果追加，保留旧记录的环境、数据和结论。

## 源码与文档

- 手写代码位于 `crates/*/src/`、`crates/toolbox-ui/ui/*.slint` 和 `scripts/`。`target/`、`dist/`、许可汇总及 Slint 生成代码通过对应命令更新。
- `vendor/global-hotkey` 是 X11 解绑修复的补丁依赖，来源与改动记录在 `PATCH.md`。依赖许可补充文本按精确版本记录在 `licenses/dependencies/manifest.json`，升级时核对原文和哈希。
- 升级 Slint 时，所有 Slint 组件（`slint`、`slint-build`）、`slint-tr-extractor` 固定版本、许可证/归属和文档需同步更新。
- `.agents/**`、`.claude/**`、`.codex/**` 和 `CLAUDE.md` 由 agent-scaffold 管理，使用其 `upgrade`、`verify` 更新。项目指导写在本文件 managed block 之外。
- 根 README 面向新用户；操作、CLI 与配置由 `docs/USAGE.md` 维护；构建和架构由 `docs/DEVELOPMENT.md` 维护；模块细节放对应 crate README。打包与发布正文分别在 `packaging/README.md`、`packaging/RELEASE_NOTES.md`。
- 新增长期文档放 `docs/` 并从现有入口链接，一次性计划和设计讨论留在 issue、PR 或提交记录。规格文档标明当前状态。
- 根 README、`docs/` 和本文件使用简体中文；crate README、代码注释和提交信息使用英文。来源和许可记录在 `THIRD_PARTY_NOTICES.md` 与 `licenses/`。

## 新增功能规范

向 Sean Toolbox 新增用户可见的功能模块时，必须按以下规范一次性补齐全部入口与门禁，详细文件清单见 [开发指南 · 新增功能接入清单](docs/DEVELOPMENT.md#新增功能接入清单)：

- **独立 crate 与轻宿主**：核心业务逻辑放独立纯 Rust crate（`crates/toolbox-<name>`，零 UI 依赖，附英文 `README.md` 与单元测试）；`toolbox-host` 不得链接 Slint 或重型 UI 依赖。优先复用 `Cargo.lock` 已有纯 Rust 依赖，新增依赖须许可兼容并通过 `python scripts/collect_licenses.py`。
- **主界面左侧导航单源入口（硬性要求）**：无论功能是否有独立浮窗或独立窗口，都**必须**在主界面左侧语义分组侧栏增加一级导航项（配独立 SVG 图标，不与已有模块复用）及对应专属页（顶部快捷启动/打开按钮、当前热键状态、配置页签与简要用法说明）；全局热键同步接入「设置 → 全局快捷键总表」而不重复镜像整页模块表单；所有交互控件一律复用 `crates/toolbox-ui/ui/design/` 自研设计系统，不引入 Fluent 原生交互控件；主窗口在 `1120×780` 与 `800×580` 下均不得裁切或溢出。
- **跨平台入口与生命周期**：在 `toolbox-core` 新增向后兼容的 `#[serde(default, deny_unknown_fields)]` 配置块（默认热键避免与现有热键冲突）与 `UiPage` 变体，并做双向热键冲突校验；在 `toolbox-host` 同步接入全局热键、KDE Wayland KWin 脚本与 `desired_bindings`、托盘菜单、CLI 子命令及 `--help`；在 `toolbox-ui` 登记主题/语言切换与 `UnloadGuard` 空闲释放。瞬时浮窗使用标题前缀 `Sean Toolbox · `（KWin 隐藏任务栏）；需保留任务栏/窗口切换的独立工具窗使用 `Sean Toolbox — `。
- **翻译、渲染验收与文档**：所有 UI 文案走 `@tr`（Rust/Slint 共用无参数标签放 `common-messages.slint` 的 `ui.common.*`），运行 `python scripts/translations.py update` 补齐中文 PO 并通过 `check`；在 `render_ui.rs` / `scripts/render_ui.py` 增加预览场景并目检浅/深色中英文渲染图；同步更新 `CONTEXT.md`、`README.md`、`docs/USAGE.md`、`docs/DEVELOPMENT.md`。

## Git 与发布

- 默认分支为 `main`。提交信息使用英文，可用 `feat:`、`fix(scope):`、`docs:` 等前缀，不添加 `Co-Authored-By`。
- 迭代完成且格式、严格 Clippy、workspace 测试通过后，按用户约定直接合并到 `main`；若改动涉及可执行文件，再重建并重启本地应用。发布、tag 和版本号仍需单独授权。
- 版本以根 `Cargo.toml` 的 `[workspace.package].version` 为准，tag 为 `v<version>`；带 `-` 的版本由 CI 发布为 prerelease。
- 版本号、tag 或发布操作先读 `.agents/tools/release/README.md`。已发布 tag 保持不动，发布结果以远端 tag、CI release job 和资产状态为准。
- 当前发行包未进行 Windows Authenticode、macOS Developer ID 签名或 Apple 公证。

<!-- agent-scaffold:start (managed; edit outside) profile=default conventions=on release=on -->
## Agent Harness

`.agents/` owns harness sources; `.claude/` and `.codex/` hold generated projections. `CLAUDE.md` symlinks to this contract.

### Session and task context

Honor the user's session entry; prefer task-local implementation and review. Resolve the task checkout and revision; use its `AGENTS.md` chain, glossary, skills, and tool cwd. Pass peers its absolute path and revision. A shell `cd` does not reload host instructions or permissions; surface conflicts explicitly.

### Worktree-per-change (hard rule)

Never edit the primary worktree, including docs. Reuse an assigned linked worktree; otherwise, if the scaffold owns creation, run `python .agents/tools/worktree.py new <name>`.

Keep one lifecycle owner. `done --dir <abs-wt>` merges (`--no-ff`), ff-only pushes, and removes a scaffold-owned worktree only with explicit authorization; use `remove --dir <abs-wt>` for PR/MR-merged or discarded worktrees. Leave externally managed worktrees to their owner. Bypass the trunk guard only with explicit user approval. Release the owning shell's directory handle before removal; if exit `3` reports pending cleanup, release the handle and run `cleanup --dir <abs-wt>`.

### Authority documents (hard rules)

`AGENTS.md` is the canonical repository-level Agent contract; read the applicable nested chain before acting. Keep it lean and route detail to project docs. Repair durable guidance drift in the same change; follow higher-priority instructions and surface material disagreement instead of guessing.

### Project terminology (hard rule)

Use the declared glossary (else root `CONTEXT-MAP.md`, then `CONTEXT.md`); read only relevant contexts before using project terms. A canonical term and its language equivalents name one concept equally; reserve avoided names for history or compatibility and update the glossary in the same change when durable terms evolve.

### Convention guides

Before matching work, read the generic guide; project documentation and nested contracts win where more specific.

- Documentation & restructuring: `.agents/conventions/docs.md`
- Commands, tools & environment: `.agents/conventions/tools-and-env.md`
- Tests: `.agents/conventions/testing.md`
- Specifications & design records: `.agents/conventions/specs.md`
- Glossary changes: `.agents/conventions/terminology.md`
- Commits & delivery: `.agents/conventions/git.md`
- Version bumps, tags & publication: `.agents/tools/release/README.md`

### Sources and projections

- Edit project skills in `.agents/skills/`, then run `python .agents/tools/relink-skills.py`; commit source and symlinks.
- Edit subagents in `.agents/subagents/`, then run `python .agents/tools/generate-subagents.py`; commit source and projections.
- Do not hand-edit projections or scaffold runtime (`.agents/tools/**`, `.agents/conventions/**`); refresh via `agent-scaffold upgrade`, then `verify`.
- Third-party skills follow project-owned placement policy; preserve unrelated entries.

For Codex, confirm project trust, agent discovery, and `/hooks` approval (re-approve after `upgrade`). Restore symlink targets with Git, not Claude checkpoints.
<!-- agent-scaffold:end -->
