# Sean Toolbox 0.5.0

本次更新为跨机剪贴板加入远程控制自动暂停与手动暂停控制，大幅加固跨机剪贴板、Skills 管理、IPC 与各平台窗口后端的安全性与可靠性，改进 KDE Plasma Wayland 体验与界面交互，并将 Slint 升级至 `1.19.1`、`rusqlite` 升级至 `0.44.0`。

## 新增与加固：跨机剪贴板

- 新增远程桌面/远控会话（如 UU 远程）自动暂停功能，并支持通过托盘菜单或命令行（`sean-toolbox clipboard pause` / `resume`）手动暂停与恢复同步。
- 加固安全与传输可靠性：增强文件传输路径校验并防止符号链接绕过，增加分块完整性校验与大小写路径冲突检测，收紧 Unix 接收缓存的私有权限，强化 Noise 握手重放与慢连接防护。
- 修复 Windows 平台重启、休眠唤醒与通知槽卡死、图像编解码、监听端重启端口占用及 Win32 停止时序问题；修复 Linux Wayland 断连后的空转问题。
- 修复禁用跨机剪贴板后的界面状态残留，补充双语校验与错误提示。

## 改进：KDE Plasma Wayland 与宿主体验

- 在 KDE Plasma Wayland 下自动写入 KWin 窗口规则，将最近项目面板排除在任务栏与窗口切换器之外，避免与管理窗口同时出现为两个独立任务。
- 点击应用图标或直接运行 `sean-toolbox` 默认打开管理窗口的“窗口切换”页，最近项目面板继续通过快捷键、托盘或 `sean-toolbox show projects` 唤起。
- KWin 后端改用原生会话 D-Bus 与 KWin 和 KGlobalAccel 通信，不再依赖 `qdbus6`（最近项目面板的任务栏排除规则仍需 `kreadconfig6` 和 `kwriteconfig6`）。
- 修复 Qt6 `Tab`、`Enter`、`Escape` 快捷键映射，按先清除后重绑顺序同步 KGlobalAccel 快捷键以清理失效绑定，并修正“仅最大化新窗口”行为。
- 改进宿主 IPC 关停、瞬时错误重试、长冷启动超时与未运行宿主的快速探测，并修复关闭 `projects.enabled` 后未及时释放最近项目快捷键的问题。

## 修复：窗口切换与最近项目

- Windows：通过系统进程枚举隔离受保护或提权进程，避免无关高权限进程误阻应用启动；修复 UWP 应用窗口匹配、跨屏 DPI 下的 Quake 定位，以及隐藏窗口清理与最大化状态恢复。
- macOS：改进应用窗口切换激活并容忍冷启动瞬时辅助功能报错，改用线程安全的 CoreGraphics 屏幕与工作区计算，并限制缓存条目规模。
- Linux X11：补充 EWMH `_NET_ACTIVE_WINDOW` 回退以改善最小化与跨桌面窗口还原，修复半最大化 Quake 定位竞态，并在连接失效时自动重连。
- 最近项目：延长 VS Code SQLite 并发忙等待并增加重试与 `storage.json` 回退，支持 Windows UNC/WSL 路径与 `vscode-vfs://` 远程项目，改进多词检索排序与启动器子进程清理。

## 改进：Skills 管理、界面与升级

- Skills 管理：加固符号链接安装与卸载回滚以防误删，修复 Windows 只读文件清理与 OneDrive 重解析点处理，优化每日更新性能与并发状态保护。
- 依赖升级：Slint 升级至 `1.19.1` 并移除已合入上游的本地 `i-slint-backend-winit` 回移补丁，`rusqlite` 升级至 `0.44.0`，同步更新相关补丁依赖与第三方许可清单。
- 界面交互：改用非阻塞异步文件对话框并隔离后台 worker 通道，改进空闲释放与草稿保护、快捷键录制（含大写锁定、组合数字与 macOS Option）、列表原地更新及中英文双语翻译。
- 打包与文档：加固跨平台归档文件权限、macOS `Info.plist` 版本规范化与许可清单目标平台校验，并同步更新使用指南与相关文档。

## 下载与升级

| 系统与处理器 | 压缩包 |
| --- | --- |
| Windows x64 | `sean-toolbox-0.5.0-windows-x86_64.zip` |
| macOS Apple 芯片 | `sean-toolbox-0.5.0-macos-aarch64.zip` |
| macOS Intel | `sean-toolbox-0.5.0-macos-x86_64.zip` |
| Linux x64 | `sean-toolbox-0.5.0-linux-x86_64.tar.gz` |

每份归档附同名 `.sha256` 校验文件。升级前从托盘退出工具箱，再完整替换程序。Windows 保留两个 `.exe` 在同一目录，macOS 保持整个 `.app` 完整。

已有配置和 Skills 管理数据可继续使用，跨机剪贴板仍使用协议版本 v3，新增的 `clipboard.suspend` 配置项为可选字段并带默认值。如需保留回退至 0.4.0 的能力，升级前请备份配置文件，旧版会拒绝本版新保存的 `suspend` 配置字段。

当前 Windows 包未做 Authenticode 签名，macOS 包未做 Developer ID 签名及 Apple 公证。跨机剪贴板仍未提供 macOS 或 Linux X11 后端，macOS 和 Linux X11 的原有功能继续保留。

[使用指南](https://github.com/sean2077/sean-toolbox/blob/v0.5.0/docs/USAGE.md) · [验证记录](https://github.com/sean2077/sean-toolbox/blob/v0.5.0/docs/VALIDATION.md)
