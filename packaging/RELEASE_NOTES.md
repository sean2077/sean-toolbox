# Sean Toolbox 0.7.0

本次更新完成**全栈 UI/UX 深度重塑**（自研 Slint 设计系统、全新「总览」首屏、`Ctrl+K` 命令面板与统一浮窗体系），为**开发工具箱（DevTools）**加入单项工具全局快捷键、实时格式化、语法高亮与交互式代码折叠，大幅升级 **Emoji 离线语义检索**模型与排序，并集中修复**跨机协同（KVM）**光标隐身/原生键鼠手感与 **Skills** 仓库拉取稳定性问题。

## UI/UX 深度重塑（M1–M4）

- **自研 Slint 设计系统**：推出 `Obsidian Dark` / `Alabaster Light` 双主题、6 套强调色预设与舒适/紧凑双界面密度；主界面、Skills、DevTools 等全部工作区完成迁移，彻底消除 Fluent 原生交互控件残留。
- **全新总览首屏与信息架构**：默认进入「总览」页（`Ctrl+1`）集中展示宿主、跨机协同与 Skills 实时状态与快捷入口；左侧语义分组侧栏支持 `Ctrl+1..9`、`Ctrl+,`、`Ctrl+0` 顺排跳转；新增支持中英文、全拼与拼音首字母的 `Ctrl+K`（macOS `⌘K`）命令面板。
- **精简设置与混合智能保存**：设置页收敛为「常规与外观 / 全局快捷键 / 配置与备份」3 页签，单点外观与偏好即时保存，多字段或会重启宿主 worker 的修改通过底部悬浮保存条统一提交；打通 KDE Wayland 下备忘快贴与开发工具箱的快捷键原地录制。
- **浮窗家族与截图体验**：最近项目、Emoji、备忘快贴与 OCR 结果浮窗统一接入圆角阴影 `FloatingShell`（无合成器 X11 自动回退）；截图全屏置顶层工具栏改为画布内零延迟自绘气泡提示；贴图窗口升级暗色毛玻璃右键菜单与透明度分段控制。

## 开发工具箱（DevTools）增强

- **单项工具全局快捷键与自动粘贴**：可为 13 项工具中的任意一项单独绑定全局热键（双向冲突校验），按下直达该工具并默认自动粘贴与格式化剪贴板内容；CLI 新增 `sean-toolbox devtools [tool] [--paste|--no-paste]` 与 `show devtools-<tool>`。
- **实时格式化、语法高亮与代码折叠**：JSON 输入实时格式化，输出区支持语法高亮与行号；JSON、TOML 与 JWT 输出支持对象/数组/节的逐级交互折叠与一键折叠/展开（点击折叠行可直接复制整块子树），并可一键切换纯文本框选。
- **界面重构**：升级为 4 大语义分组图标侧栏、`CodePanel` 等宽代码容器与 `···` 溢出转换菜单。

## Emoji 离线语义检索升级

- **多模型离线向量检索**：Tier 2 离线语义检索升级支持可选 int8 多语言模型：`Snowflake Arctic Embed M v2.0`（默认均衡）、`BGE-M3`（高精度）与 `Multilingual E5 Small`（轻量）。
- **分词与混合排序优化**：新增全角 NFKC 归一、并行 `seq=64` 语料索引构建、`seq=32` 快速查询推理、z-score 置信度校准与 RRF 混合重排。
- **Wayland 与生命周期修复**：修复 Linux Wayland 下 Emoji / DevTools 剪贴板写入持久化、宿主自动粘贴与 UI 空闲卸载保护。

## 跨机协同（KVM）稳定性与原生手感

- **根治 Windows 11 光标隐身与断连黑洞**：引入 `GetCursorInfo()` 闭环唤醒（非零相对位移 `SendInput` 解除 `SPI_GETMOUSEVANISH` / `CURSOR_SUPPRESSED`）、提权管道断线自动重连与注入失败 `SetThreadDesktop` 强制重挂；改用绝对虚拟桌面 `SendInput` 修复 Windows 11 XAML 任务栏托盘图标拖拽。
- **Wayland 捕获与路由状态机自愈**：移除 `InputCapture` 10ms 轮询改为单通道事件阻塞循环，增加端到端 `capture_id` 关联、EIS 断连自动 `restore_token` 重建、DPI 缩放落点内缩与 120ms 防反弹、2s 心跳及存活探测。
- **键鼠原生手感**：新增被控端长按按键自动连发（Client key auto-repeat）、拖拽期间边缘锁定防误切屏、滚轮去重与键码保真度修复；修复 macOS KVM 编译问题。

## Skills 与其他修复

- **Skills Git 克隆抗抖动**：为 Git 仓库拉取与更新增加停滞超时检测及瞬时网络错误自动重试。
- **界面与组件修复**：修复 DevTools / Emoji 独立窗口打开主管理设置页、总览状态卡片主题色对齐、图标居中、`ToastBanner` 高度拉伸及 `SelectBox` 下拉弹出层键盘导航问题。
- **配置清理**：正式移除早期废弃的 WinGuake INI 导入器与 schema v1 扁平配置迁移路径。

## 下载与升级

| 系统与处理器 | 压缩包 |
| --- | --- |
| Windows x64 | `sean-toolbox-0.7.0-windows-x86_64.zip` |
| macOS Apple 芯片 | `sean-toolbox-0.7.0-macos-aarch64.zip` |
| macOS Intel | `sean-toolbox-0.7.0-macos-x86_64.zip` |
| Linux x64 | `sean-toolbox-0.7.0-linux-x86_64.tar.gz` |

每份归档附同名 `.sha256` 校验文件。升级前从托盘退出工具箱（Windows 若安装了 `SeanToolboxKvm` 提权服务需先停止服务），再完整替换程序。Windows 保留 `sean-toolbox.exe`、`sean-toolbox-ui.exe` 与 `sean-toolbox-kvm-service.exe` 在同一目录，macOS 保持整个 `.app` 完整。

已有 0.6.0（schema v2）配置可无缝延续，新增的外观强调色/密度、Emoji 语义模型与 DevTools 单项工具快捷键字段均带向后兼容默认值。如需保留回退至 0.6.0 的能力，升级前请先备份配置文件（旧版会拒绝本版新保存的配置字段）。

当前 Windows 包未做 Authenticode 签名，macOS 包未做 Developer ID 签名及 Apple 公证。

[使用指南](https://github.com/sean2077/sean-toolbox/blob/v0.7.0/docs/USAGE.md) · [验证记录](https://github.com/sean2077/sean-toolbox/blob/v0.7.0/docs/VALIDATION.md)
