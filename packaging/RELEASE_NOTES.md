# Sean Toolbox 0.6.0

本次更新带来五大核心能力：**跨机协同（统一键鼠 KVM + 星型多设备剪贴板）**、**离线开发工具箱（DevTools）**、**备忘快贴（Memos）**、**智能 Emoji 选择器**以及**截图、矢量标注与离线 OCR/二维码**，覆盖 Linux（KDE Plasma Wayland / X11）、Windows 与 macOS。

## 新增：跨机协同（键鼠 KVM + 星型多设备剪贴板）

- **跨机键鼠共享（KVM）**：支持 Linux Wayland（原生 `zbus` + `reis` `InputCapture` / `RemoteDesktop` Portal 与 `restore_token` 持久化）、Linux X11、Windows（默认零 UAC 用户态，并附可选 `sean-toolbox-kvm-service.exe` LocalSystem Session 1 提权服务以覆盖管理员窗口、UAC 安全桌面与锁屏）以及 macOS（`CGEventTap`）。
- **5×5 二维屏幕拓扑与控制**：支持任意多设备 2D 网格排布、边缘比例映射与单显示器过滤、拐角死区/延迟/双击防误触、每设备修饰键重映射（如 macOS Ctrl/Cmd 互换）、`ScrollLock` 锁屏与 `Ctrl+Alt+Shift+Escape` 应急释放。
- **星型多设备剪贴板与统一通道**：将跨机剪贴板升级为 Hub 扇出星型架构，与 KVM 共用同一份 `link.key`（自动兼容迁移旧 `clipboard.key`）、Noise NNpsk0 加密与局域网广播发现（`24802/tcp` 剪贴板、`24803/tcp` KVM、`24804/udp` 发现）。
- **低延迟优化**：热路径二进制编码、栈缓冲零拷贝加解密、双单向二进制命名管道、HiDPI 平衡缩放与硬件光标平面同步提交，消除卡顿与加速度畸变。

## 新增：开发工具箱（DevTools）

- 新增原生 Rust + Slint 独立可调尺寸开发工具箱窗口与主界面侧栏工作区入口（支持拼音检索与剪贴板内容智能识别）。
- 内置 JSON/TOML/YAML 格式化与转换、Base64/URL/HTML 编解码、Hash/HMAC/JWT 解析、时间戳换算、正则表达式、文本 Diff、UUID/密码生成、进制与 CIDR 计算、颜色转换及二维码生成等离线开发工具。

## 新增：备忘快贴（Memos）

- 新增可调尺寸备忘快贴面板与侧栏管理页，支持文本、代码片段与图片的拼音检索、点击复制与一键自动粘贴，以及基于 GitHub 仓库的双向同步与回收站。

## 新增：智能 Emoji 选择器

- 新增离线两级智能 Emoji 检索面板与侧栏页，支持拼音、`:shortcode:`、口语别名、可选本地语义检索、肤色偏好与使用历史。

## 新增：截图、矢量标注与离线 OCR / 二维码

- 新增实时透明全屏截图覆盖层、矢量标注工具栏（箭头/矩形/椭圆/画笔/马赛克/文字/序号）、独立置顶贴图窗口与侧栏管理页。
- 内置离线二维码识别与多模型离线 OCR（支持 PP-OCRv6/v5、方向分类器与系统原生 OCR），完善多显示器窗口检测与 HiDPI 逻辑像素缩放。

## 其他修复与改进

- 修复 Linux Wayland 残留旧 KWin 快捷键清理、Skills 本地导入简化与 Python `__pycache__` 缓存忽略问题。
- 侧栏工作区改用可滚动容器，适配更多顶层功能页；补齐所有新增界面的中英文双语翻译与第三方依赖许可清单。

## 下载与升级

| 系统与处理器 | 压缩包 |
| --- | --- |
| Windows x64 | `sean-toolbox-0.6.0-windows-x86_64.zip` |
| macOS Apple 芯片 | `sean-toolbox-0.6.0-macos-aarch64.zip` |
| macOS Intel | `sean-toolbox-0.6.0-macos-x86_64.zip` |
| Linux x64 | `sean-toolbox-0.6.0-linux-x86_64.tar.gz` |

每份归档附同名 `.sha256` 校验文件。升级前从托盘退出工具箱（Windows 若安装了 `SeanToolboxKvm` 提权服务需先停止服务），再完整替换程序。Windows 保留 `sean-toolbox.exe`、`sean-toolbox-ui.exe` 与 `sean-toolbox-kvm-service.exe` 在同一目录，macOS 保持整个 `.app` 完整。

已有 0.5.0 配置可自动迁移至统一 `link` 段（保留现有 `clipboard.key` 并兼容升级为 `link.key`）。如需保留回退至 0.5.0 的能力，升级前请备份配置文件。

当前 Windows 包未做 Authenticode 签名，macOS 包未做 Developer ID 签名及 Apple 公证。

[使用指南](https://github.com/sean2077/sean-toolbox/blob/v0.6.0/docs/USAGE.md) · [验证记录](https://github.com/sean2077/sean-toolbox/blob/v0.6.0/docs/VALIDATION.md)
