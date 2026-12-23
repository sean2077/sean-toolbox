# Sean Toolbox · 个人工具箱

用快捷键切换应用窗口、唤出停靠面板，快速打开 VS Code 最近项目，并集中管理 AI 编程工具的 Skills。

Sean Toolbox 使用 Rust + Slint，支持 Windows、macOS 和 Linux，优先面向 Windows。

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

## 界面

![最近项目面板](docs/images/project-launcher-dark.png)

按快捷键打开项目面板，输入名称或路径即可搜索，`Alt+Enter` 查看完整路径。管理窗口将常用操作与高级配置分开，支持应用搜索、快捷键录制和窄窗口布局。

| 浅色主题 | 深色主题 |
| --- | --- |
| ![浅色设置](docs/images/settings-light.png) | ![深色设置](docs/images/settings-dark.png) |

更多截图：[项目管理](docs/images/projects.png) · [Quake 停靠](docs/images/quake-editor.png) · [Skills 管理（示例数据）](docs/images/skills-manager.png)。

截图使用示例数据展示主要界面，实际显示以所用版本和配置为准。

## 功能

- **应用快捷键**：启动应用、切回窗口或将窗口最小化；同一应用有多个窗口时依次切换。
- **下拉与停靠**：Windows 可用独立的 WezTerm 下拉终端，收起后任务继续运行；其他应用也可停靠到屏幕一侧。可设置宽高、对齐方式和显示器。
- **最近项目**：搜索 VS Code Stable 的文件夹、工作区和远程项目历史，用键盘或鼠标打开。
- **Skills 管理**：从 GitHub 仓库发现、安装和更新 Skills，导入本机目录，按符号链接（默认）或复制方式启用到 Claude Code、Codex、Gemini CLI、OpenCode、Grok Build 和通用 `.agents` 目录；可开启每日自动更新，保留本地修改并报告冲突。仓库操作需要 Git，详细行为见[使用指南](docs/USAGE.md#skills-管理)。
- **跨机协同（Link）**：Linux（Wayland/X11）、Windows（用户态零 UAC + 可选提权服务）与 macOS 全双向鼠键共享（KVM）及星型多端剪贴板同步，共用 Noise NNpsk0 加密密钥（`link.key`）与双独立 TCP 通道（默认 `24802` 剪贴板 / `24803` 鼠键，`24804/udp` 可选局域网自动发现），支持 5×5 二维屏幕拓扑、USB HID 物理键码直传与跨系统修饰键重映射（如 macOS Ctrl↔Cmd 互换）、按需文件中继。默认关闭，详见[使用指南](docs/USAGE.md#跨机协同)。
- **截图、离线识别与贴图**：多屏冻结抓屏与窗口/内容块智能吸附、像素放大镜与取色、矢量标注（矩形/椭圆/箭头/画笔/荧光笔/文字/马赛克/高斯模糊/序号，支持选中移动与撤销重做）、本地二维码解析与多模型离线 OCR（PP-OCRv6/v5 按需下载共存、可选方向纠偏、Windows/macOS 系统原生 OCR 及弹窗临时切模型重跑）、多窗口贴图置顶与快速保存；截完复制可直接经跨机剪贴板同步到另一台设备，详见[使用指南](docs/USAGE.md#截图离线识别与贴图)。
- **Emoji 智能搜索**：独立无边框彩色网格浮窗（默认快捷键 `Ctrl+Alt+E`），支持 Unicode 全量 Emoji 与精选符号/颜文字、中英文/拼音（全拼与简拼）/中文短句/口语别名/`:shortcode:`/Gitmoji 词法搜索，以及按需下载共存的纯 Rust 多模型离线多语言语义搜索（`Arctic Embed M v2.0` / `BGE-M3` / `multilingual-e5-small` + z-score 校准 RRF 混合重排）；支持系统原生彩色字体渲染、默认肤色、高频收藏与自定义别名，详见[使用指南](docs/USAGE.md#emoji-智能搜索)。
- **备忘快贴**：单个全局快捷键唤出浮动快贴面板，收藏高频文本、语法高亮代码片段与图片；支持剪贴板新内容直录提示、中文拼音/首字母检索、多标签与置顶/Frecency 排序、敏感打码与跨机剪贴板隐私避让、动态模板变量（`{{date}}` / `{{time}}` / `{{datetime}}` / `{{clipboard}}`）、跨平台一键自动粘贴（含 Wayland `RemoteDesktop` Portal 持久授权与优雅降级）、软删除回收站、ZIP/JSON 备份以及 GitHub 私有仓库程序化无冲突同步，详见[使用指南](docs/USAGE.md#备忘快贴)。
- **开发工具箱（DevTools）**：纯 Rust + Slint 离线高频开发工具独立窗口（支持全局快捷键、单项工具直达快捷键、托盘和 `sean-toolbox devtools [tool]` 唤出，关闭后自动释放），内置 13 项工具：JSON/TOML 格式化与转换、Base64/URL/Unicode/HTML/Hex/Gzip 编解码与 URL 查询解析、MD5/SHA/BLAKE2b/CRC32/HMAC、JWT 解析与过期判断、Unix/ISO/RFC 时间戳、正则测试与替换、行级文本 Diff、UUID v4/v7 与强密码/Token 生成、命名风格与行处理、多进制互转、IPv4/IPv6 CIDR 计算、颜色与 WCAG 对比度、二维码生成与 PNG 导出；支持拼音秒搜、剪贴板智能探测，以及按单项工具快捷键直接展开并自动粘贴格式化剪贴板内容，详见[使用指南](docs/USAGE.md#开发工具箱)。
- **界面与配置**：全套自研 Slint 设计系统，支持中文/英文界面、深炭暗色/霜白浅色/跟随系统主题、6 套强调色预设与舒适/紧凑双密度；默认进入「总览」首屏，内置 `Ctrl+K` 拼音命令面板、混合智能保存与透明圆角阴影浮窗；支持配置导入、导出和开机启动。

关闭界面后，界面进程默认退出；托盘和全局快捷键继续运行。再次唤起时会重新打开界面。

## 下载与开始使用

正式版下载：[最新版本](https://github.com/sean2077/sean-toolbox/releases/latest) · [0.5.0](https://github.com/sean2077/sean-toolbox/releases/tag/v0.5.0)。

按系统和处理器选择 Release 中的压缩包；开发构建仍可从 [Actions](https://github.com/sean2077/sean-toolbox/actions/workflows/ci.yml) 的成功运行记录中下载。

| 系统与处理器 | 归档标识 | 启动方式 |
| --- | --- | --- |
| Windows x64 | `windows-x86_64.zip` | 完整解压后运行 `sean-toolbox.exe` |
| macOS Apple 芯片 | `macos-aarch64.zip` | 将完整的 `Sean Toolbox.app` 放到固定位置后打开 |
| macOS Intel | `macos-x86_64.zip` | 同上 |
| Linux x64 | `linux-x86_64.tar.gz` | 运行 `bin/sean-toolbox`；桌面入口步骤见包内 `INSTALL.md` |

保留压缩包的目录结构，主程序和界面程序配套使用。包内附有安装说明，压缩包旁提供 `.sha256` 校验文件。当前构建尚未进行 Windows 代码签名或 macOS 签名与公证。

首次启动后：

1. 点击应用图标或左键点击托盘图标进入主界面「总览」页（`Ctrl+1`），可一键直达常用工具或按 `Ctrl+K` 搜索跳转；在「窗口切换」页（`Ctrl+3`）确认程序路径和快捷键。默认示例为 VS Code `F4`、Chrome `F5`；WezTerm 默认不绑定快捷键，由自带的 quake 下拉（Windows fork 或 Linux KWin 脚本）或托盘切换。
2. 按 `Ctrl+Alt+Space` 打开最近项目，输入关键词搜索，按 `Enter` 打开。
3. 在“设置”中选择主题、语言和开机启动。开机启动默认关闭。
4. 从托盘或管理窗口打开“Skills 管理”，添加来源仓库、安装所需 Skill，再按需开启每日自动更新。宿主运行时执行更新，退出期间错过的更新在下次启动补跑。

退出整个应用可使用托盘“退出工具箱”或 `sean-toolbox quit`。

## 平台支持

| 平台 | 应用窗口控制与全局快捷键 | 使用条件 |
| --- | --- | --- |
| Windows | 支持；Quake 可置顶、失焦收起 | 控制管理员权限的应用窗口需要相应权限 |
| macOS | 支持；Quake 可调整位置和尺寸 | 在系统设置中授予辅助功能权限 |
| Linux X11 | 支持；Quake 可置顶 | EWMH 窗口管理器；Quake 需要 XRandR 1.5 |
| Linux Wayland（KDE Plasma） | 支持；KWin 脚本负责全局快捷键和窗口切换 | 宿主通过会话 D-Bus 自动安装并加载脚本；最近项目面板的任务栏排除规则需要 `kreadconfig6` 和 `kwriteconfig6` |
| 其他 Linux Wayland 桌面 | 外部窗口控制与全局快捷键暂未实现 | 可使用项目搜索和设置；托盘需要 StatusNotifierItem 支持 |

macOS 和 Linux 的 Quake 窗口暂不支持失焦自动收起；最近项目面板支持失焦收起。Linux 文件导入、导出需要 XDG Desktop Portal 文件选择后端或 `zenity`。

最近项目读取 VS Code Stable 的标准用户目录。Insiders、便携版、自定义数据目录和自定义 profile 暂不支持自动发现。

## 文档

- [使用指南](docs/USAGE.md)：快捷键、窗口切换、Quake、配置、命令行和常见问题。
- [开发指南](https://github.com/sean2077/sean-toolbox/blob/main/docs/DEVELOPMENT.md)：构建、测试和模块结构。
- [打包说明](https://github.com/sean2077/sean-toolbox/blob/main/packaging/README.md)：各平台归档、图标和发布流程。
- [验证记录](https://github.com/sean2077/sean-toolbox/blob/main/docs/VALIDATION.md)：按日期记录的测试环境、结果和资源采样。

## 来源与许可

应用自有代码采用 [MIT](LICENSE)。项目历史读取和进程通信源自 [Recentry](https://github.com/sean2077/recentry)；窗口切换行为参考 [WinGuake](https://github.com/sean2077/winguake)；Quake 停靠交互参考 [Windows Terminal Quake](https://github.com/flyingpie/windows-terminal-quake)。

Slint 按 Royalty-free Desktop, Mobile, and Web Applications License 2.0 使用。来源、版本和许可文本见 [第三方说明](THIRD_PARTY_NOTICES.md)。
