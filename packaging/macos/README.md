# macOS 应用包

## 安装与启动

下载与处理器匹配的包：Apple 芯片使用 `aarch64`，Intel 使用 `x86_64`。
最低系统版本为 macOS 11。

解压后将完整的 `Sean Toolbox.app` 移到 `/Applications` 或 `~/Applications`，然后打开。
应用以菜单栏工具运行；启动后打开主界面的「总览」页（`⌘1`），按 `⌘K` 可快速检索跳转全部功能页与开发工具；默认全局快捷键包括 `Ctrl+Alt+Space`（最近项目）、`Ctrl+Alt+A`（截图与离线 OCR/贴图）和 `Ctrl+Alt+E`（Emoji 搜索），其余入口均可从菜单栏打开。

## 系统权限

按需在“系统设置 → 隐私与安全性”中授予相应权限，再到工具箱「运行状态」页重新检查：

- **辅助功能**：应用窗口切换、Quake 定位、Emoji/备忘自动粘贴及跨机 KVM 注入需要此权限。
- **屏幕录制**：交互式截图、窗口识别、离线 OCR 与贴图需要此权限。
- **输入监控**：作为跨机协同（Link KVM）控制端捕获全局键鼠时需要此权限。

当前包未做 Developer ID 签名及 Apple 公证。系统可能要求在“隐私与安全性”中确认后才能打开；
受管理的设备按组织策略运行应用。

## 更新

从菜单栏退出工具箱后，替换整个 `Sean Toolbox.app`。配置保存在
`~/Library/Application Support/SeanToolbox/config.json`。
更新或移动应用后，如辅助功能或屏幕录制权限失效，请在系统设置中重新勾选授权。
