# Sean Toolbox · 个人工具箱

面向开发者的原生跨平台桌面效率工具箱：集应用窗口切换与 Quake 停靠、VS Code 最近项目快搜、跨机鼠键共享（KVM）与星型多端剪贴板、无冻结截图与离线 OCR/贴图、备忘快贴、Emoji 离线语义检索、13 合 1 离线开发工具箱及 AI Skills 集中管理于一身。

Sean Toolbox 使用 Rust + Slint 构建，采用常驻轻宿主（`sean-toolbox`）与按需释放界面（`sean-toolbox-ui`）分离架构，支持 Windows、macOS 和 Linux，优先面向 Windows。

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

## 界面预览

![总览首屏（深炭暗色主题）](docs/images/overview-dark.png)

全新自研 Slint 设计系统提供 **深炭暗色（Obsidian Dark）** 与 **霜白浅色（Alabaster Light）** 双主题、6 套强调色预设与舒适/紧凑双界面密度；默认进入「总览」首屏，通过语义分组侧栏与 `Ctrl+K`（macOS `⌘K`）双语拼音命令面板直达全部页面与工具。

| 霜白浅色主题（设置） | 深炭暗色主题（设置） |
| --- | --- |
| ![浅色设置](docs/images/settings-light.png) | ![深色设置](docs/images/settings-dark.png) |

| 跨机协同（5×5 屏幕拓扑与星型剪贴板） | 开发工具箱（语法高亮、代码折叠与剪贴板识别） |
| --- | --- |
| ![跨机协同](docs/images/link-kvm.png) | ![开发工具箱](docs/images/devtools.png) |

| 备忘快贴（拼音检索与代码高亮） | Emoji 智能搜索（彩色字体与离线语义检索） |
| --- | --- |
| ![备忘快贴](docs/images/memo-panel.png) | ![Emoji 智能搜索](docs/images/emoji-picker.png) |

更多界面示意：[命令面板（Ctrl+K）](docs/images/command-palette.png) · [最近项目浮窗](docs/images/project-launcher-dark.png) · [截图与矢量标注](docs/images/screenshot-overlay.png) · [Skills 管理](docs/images/skills-manager.png) · [Quake 停靠配置](docs/images/quake-editor.png)。

> 以上截图由生产 Slint 组件配合示例数据直接渲染，实际界面以所用版本、系统字体和个人配置为准。

## 核心功能

- **应用快捷键与窗口切换**：一键启动应用、切回前台或最小化；同一应用存在多窗口时按稳定顺序循环切换，支持连续循环或末尾全部最小化。
- **下拉终端与 Quake 停靠**：Windows 支持独立的 WezTerm 下拉终端（收起后会话持续运行）；其他应用亦可按自定义宽高、对齐与显示器停靠到屏幕任意一侧。
- **最近项目面板**：全局快捷键（默认 `Ctrl+Alt+Space`）唤出无边框浮窗，即时模糊搜索 VS Code Stable 的本地文件夹、`.code-workspace` 与远程 SSH/WSL 项目，`Alt+Enter` 展开完整路径。
- **跨机协同（Link：KVM + 星型剪贴板）**：Linux（Wayland `InputCapture` Portal+EIS / X11）、Windows（默认纯用户态零 UAC + 可选 `sean-toolbox-kvm-service.exe` 提权服务）与 macOS 全双向鼠键共享及多设备星型剪贴板同步；共用 Noise NNpsk0 加密密钥（`link.key`）与双独立 TCP 通道（默认 `24802` 剪贴板 / `24803` KVM，`24804/udp` 可选局域网自动发现），支持 5×5 二维屏幕拓扑、USB HID 物理键码直传、修饰键重映射（如 macOS `Ctrl ↔ Cmd` 互换）与按需文件中继。默认关闭，详见[使用指南](docs/USAGE.md#跨机协同)。
- **截图、矢量标注、离线 OCR 与贴图**：全局快捷键（默认 `Ctrl+Alt+A`）叠加实时透明选区层（**不冻结屏幕**），支持窗口智能吸附、逐像素微调、实时取色、暗色毛玻璃矢量标注工具栏（矩形/椭圆/箭头/画笔/荧光笔/文字/马赛克/高斯模糊/序号，画布内零延迟提示与撤销重做）、本地二维码解析与多模型离线 OCR（PP-OCRv6/v5 按需共存、可选方向纠偏、Windows/macOS 系统原生 OCR 及结果弹窗临时切模型重跑）、多窗口置顶贴图与快速保存；复制结果可经跨机剪贴板自动同步，详见[使用指南](docs/USAGE.md#截图离线识别与贴图)。
- **备忘快贴（Memos）**：单个全局快捷键唤出透明圆角快贴浮窗，收藏高频文本、语法高亮代码片段与图片；支持剪贴板新内容直录提示、中文拼音/首字母检索、多标签与置顶/Frecency 排序、敏感打码与跨机隐私避让、动态模板变量（`{{date}}` / `{{time}}` / `{{datetime}}` / `{{clipboard}}`）、跨平台一键自动粘贴（含 Wayland `RemoteDesktop` Portal 持久授权）、软删除回收站、ZIP/JSON 备份与 GitHub 私有仓库无冲突同步，详见[使用指南](docs/USAGE.md#备忘快贴)。
- **Emoji 智能搜索**：无边框彩色网格浮窗（默认 `Ctrl+Alt+E`），支持 Unicode 16.0 全量 Emoji 与精选符号/颜文字、中英文/全拼与简拼/口语梗别名/`:shortcode:`/Gitmoji 零延迟词法搜索，以及按需共存的纯 Rust 多模型离线语义检索（`Arctic Embed M v2.0` / `BGE-M3` / `Multilingual E5 Small` + z-score 校准 RRF 混合重排）；采用系统原生彩色 Emoji 字体光栅化，支持默认肤色、收藏与自定义别名，详见[使用指南](docs/USAGE.md#emoji-智能搜索)。
- **开发工具箱（DevTools）**：独立可调尺寸的离线开发者工具窗口，内置 13 项高频工具：JSON/TOML 实时格式化/语法高亮/逐级交互折叠与互转、Base64/URL/Unicode/HTML/Hex/Gzip 编解码与 URL 拆解、MD5/SHA/BLAKE2b/CRC32/HMAC、JWT 解析与过期计算、时间戳换算、正则测试与替换、行级文本 Diff、UUID v4/v7 与强密码/Token 生成、9 种命名风格与行处理、多进制转换、IPv4/IPv6 CIDR 子网计算、颜色与 WCAG 对比度、二维码生成与 PNG 导出；支持 4 分组侧栏、拼音检索、剪贴板智能探测，以及为单项工具绑定独立全局快捷键实现按下直达并自动粘贴格式化，详见[使用指南](docs/USAGE.md#开发工具箱)。
- **Skills 管理**：从 GitHub 仓库发现、安装并更新 AI 编程工具 Skills（内置卡死检测与网络抖动重试），支持本机目录复制或链接导入，按符号链接（默认）或复制方式部署至 Claude Code、Codex、Gemini CLI、OpenCode、Grok Build 和通用 `~/.agents/skills` 目录；支持宿主后台每日自动更新与本地修改冲突保护，详见[使用指南](docs/USAGE.md#skills-管理)。
- **轻宿主与按需界面**：关闭最后一个窗口后界面进程默认立即退出以释放内存，常驻宿主继续接管托盘、全局快捷键与后台 worker；支持混合智能保存、配置 JSON 备份导入导出与开机启动。

## 下载与开始使用

正式版下载：[最新版本](https://github.com/sean2077/sean-toolbox/releases/latest) · [v0.7.0](https://github.com/sean2077/sean-toolbox/releases/tag/v0.7.0)。

按系统和处理器选择 Release 中的压缩包；每次推送的开发构建亦可从 [GitHub Actions](https://github.com/sean2077/sean-toolbox/actions/workflows/ci.yml) 下载。

| 系统与处理器 | 归档标识 | 启动与配套说明 |
| --- | --- | --- |
| Windows x64 | `windows-x86_64.zip` | 完整解压后运行 `sean-toolbox.exe`；将 `sean-toolbox.exe`、`sean-toolbox-ui.exe` 与可选提权服务 `sean-toolbox-kvm-service.exe` 保留在同一目录 |
| macOS Apple 芯片 | `macos-aarch64.zip` | 将完整的 `Sean Toolbox.app` 移至 `/Applications` 或 `~/Applications` 后打开 |
| macOS Intel | `macos-x86_64.zip` | 同上 |
| Linux x64 | `linux-x86_64.tar.gz` | 运行 `bin/sean-toolbox`（保留同目录 `bin/sean-toolbox-ui`）；桌面入口与图标安装见包内 `INSTALL.md` |

压缩包附带安装说明与同名 `.sha256` 校验文件。当前构建未做 Windows Authenticode 签名或 macOS Developer ID 签名与 Apple 公证。

首次启动建议：

1. 点击应用图标或左键点击托盘图标进入主界面「总览」页（`Ctrl+1`），按 `Ctrl+K`（macOS `⌘K`）可随时搜索跳转任意页面、13 项开发工具及常用动作。
2. 体验内置全局快捷键：`Ctrl+Alt+Space` 打开最近项目、`Ctrl+Alt+A` 启动截图标注与 OCR、`Ctrl+Alt+E` 打开 Emoji 搜索；在「设置 → 全局快捷键总表」中可集中管理与录制所有模块热键（含备忘快贴与开发工具箱）。
3. 在「窗口切换」页（`Ctrl+3`）核对程序路径和快捷键（默认示例为 VS Code `F4`、Chrome `F5`；WezTerm 默认不绑定热键，按需开启独立下拉或绑定）。
4. 在「设置 → 常规与外观」选择语言、主题、强调色、界面密度与开机启动；需要多机鼠键/剪贴板共享时前往「跨机协同」页（`Ctrl+9`）生成 `link.key` 并配置 5×5 拓扑；需要管理 AI 技能时前往「技能管理」页（`Ctrl+8`）。

退出整个应用可使用托盘菜单“退出工具箱”或运行 `sean-toolbox quit`。

## 平台支持

| 平台 | 应用窗口控制与全局快捷键 | 跨机协同（KVM / 剪贴板） | 截图、离线 OCR 与贴图 | 备忘快贴 / Emoji 自动粘贴 |
| --- | --- | --- | --- | --- |
| **Windows x64** | 支持；Quake 支持置顶与失焦自动收起 | 双向 Hub/Client；默认零 UAC 用户态，可选 `SeanToolboxKvm` 提权服务覆盖管理员窗口与 UAC/锁屏 | 支持全虚拟桌面覆盖层、矢量标注、贴图、PP-OCR 与系统原生 WinRT OCR | 支持（`SendInput` 自动上屏/粘贴） |
| **macOS（ARM64 / x64）** | 支持（需辅助功能权限）；Quake 支持位置与尺寸调整 | 双向 Hub/Client（需辅助功能与输入监控权限；剪贴板后端持续演进） | 支持覆盖层、贴图、PP-OCR 与系统原生 Vision OCR（需屏幕录制权限） | 支持（已授辅助功能时 `Cmd+V` 自动粘贴） |
| **Linux Wayland（KDE Plasma）** | 支持；宿主自动通过会话 D-Bus 加载 KWin 脚本与窗口规则（任务栏排除需 `kreadconfig6`/`kwriteconfig6`） | 双向 Hub/Client（`InputCapture` / `RemoteDesktop` Portal + EIS 与 `ext_data_control_manager_v1`） | 支持（`KWin.ScreenShot2` 或 `spectacle` 回退）+ 贴图 + PP-OCR | 备忘通过 `RemoteDesktop` Portal 自动粘贴（未授权降级复制）；Emoji 写入剪贴板 |
| **Linux X11** | 支持；Quake 支持置顶（需 EWMH WM 与 XRandR 1.5） | 双向 KVM（X11 捕获与注入）；剪贴板同步需 Wayland 数据控制协议 | 支持 + 贴图 + PP-OCR | 备忘支持 `XTest` 自动粘贴；Emoji 写入剪贴板 |
| **其他 Linux Wayland 桌面** | 外部窗口控制与全局快捷键暂未支持 | 视合成器 Portal / `ext_data_control_manager_v1` 支持情况 | 视截屏后端支持情况 | 优雅降级为复制到剪贴板 |

- macOS 与 Linux 的 Quake 窗口暂不支持失焦自动收起；最近项目与 Emoji 浮窗均支持失焦收起。
- Linux 文件导入/导出依赖 XDG Desktop Portal 文件选择后端或 `zenity`；托盘需要桌面提供 StatusNotifierItem 支持。
- 最近项目读取 VS Code Stable 标准用户目录，暂不自动发现 Insiders、便携版或自定义数据目录/profile。

## 文档导航

- [使用指南](docs/USAGE.md)：全部功能详解、快捷键、跨机协同、配置文件结构、命令行与常见问题。
- [开发指南](https://github.com/sean2077/sean-toolbox/blob/main/docs/DEVELOPMENT.md)：构建环境、测试与预览工具、模块架构、翻译维护及新增功能接入清单。
- [打包与发布说明](https://github.com/sean2077/sean-toolbox/blob/main/packaging/README.md)：各平台归档结构、第三方许可收集、图标导出与自动发布流程。
- [项目术语](https://github.com/sean2077/sean-toolbox/blob/main/CONTEXT.md)：中英文规范术语与概念边界。
- [验证记录](https://github.com/sean2077/sean-toolbox/blob/main/docs/VALIDATION.md)：按日期留存的测试环境、回归结果与实机验收记录。

## 来源与许可

应用自有代码采用 [MIT](LICENSE)。项目历史读取和进程通信源自 [Recentry](https://github.com/sean2077/recentry)；窗口切换行为参考 [WinGuake](https://github.com/sean2077/winguake)；Quake 停靠交互参考 [Windows Terminal Quake](https://github.com/flyingpie/windows-terminal-quake)。

Slint 按 Royalty-free Desktop, Mobile, and Web Applications License 2.0 使用。所有第三方依赖的来源、版本与许可文本见 [第三方说明](THIRD_PARTY_NOTICES.md)。
