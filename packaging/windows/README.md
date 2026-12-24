# Windows 便携包

## 启动

完整解压后运行 `sean-toolbox.exe`，将 `sean-toolbox.exe`、`sean-toolbox-ui.exe` 与可选提权服务 `sean-toolbox-kvm-service.exe` 保留在同一目录。

运行后打开主界面的「总览」页（`Ctrl+1`），按 `Ctrl+K` 可快速检索跳转全部功能页与 13 项离线开发工具；默认全局快捷键包括 `Ctrl+Alt+Space`（最近项目）、`Ctrl+Alt+A`（截图与离线 OCR/贴图）和 `Ctrl+Alt+E`（Emoji 智能搜索），应用配置、备忘快贴、跨机协同与设置均可从托盘菜单或主界面进入。

如需在跨机协同（Link KVM）被控端操作管理员权限窗口、UAC 安全桌面或锁屏界面，可在主界面「跨机协同」页启用“Windows 提权服务模式”，并在管理员终端运行 `sean-toolbox.exe link service install` 注册 `SeanToolboxKvm` 系统服务；普通场景默认零 UAC 用户态即可使用。

当前包未做 Authenticode 签名，Windows 可能显示未知发布者或 SmartScreen 提示。
下载时核对来源，并使用归档旁的 `.sha256` 文件校验。

## 更新

1. 从托盘菜单选择“退出工具箱”（或运行 `sean-toolbox.exe quit`）。
2. 若此前安装了可选的 `SeanToolboxKvm` 提权服务，先在管理员终端停止该服务（`sc stop SeanToolboxKvm` 或 `sean-toolbox.exe link service uninstall`）。
3. 用新版本完整替换全部 `.exe` 文件，再重新启动工具箱（以及按需重新启动提权服务）。

配置保存在 `%LOCALAPPDATA%\SeanToolbox\config.json`（跨机密钥 `link.key`、Skills、备忘与模型缓存均在配置/缓存目录内独立存放），更换程序后继续沿用。
