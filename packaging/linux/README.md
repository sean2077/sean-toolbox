# Linux 便携包

## 运行环境

发布工作流在 Ubuntu 22.04 上构建，面向 glibc 2.35 或更新的桌面系统。

- 系统运行库：X11/Wayland、xkbcommon、Fontconfig 等。
- 托盘：桌面环境需要支持 StatusNotifierItem。
- 文件导入和导出：需要 `xdg-desktop-portal` 及适合当前桌面的文件选择后端，或 `zenity`。
- KDE Plasma Wayland 窗口切换与全局快捷键：通过会话 D-Bus 与 KWin 通信，浮窗（最近项目、Emoji、备忘、贴图）的任务栏排除与置顶规则需要 `kreadconfig6` 和 `kwriteconfig6`。
- 跨机协同（Link）：Wayland 剪贴板同步需要合成器提供 `ext_data_control_manager_v1`；Wayland 鼠键共享（KVM）需要 `xdg-desktop-portal` 的 `InputCapture` / `RemoteDesktop` 与 EIS 支持。
- 截图与备忘自动粘贴（Wayland）：KDE Plasma 下优先使用 `org.kde.KWin.ScreenShot2`（需安装桌面入口，否则回退 `spectacle -f -b -n`）；备忘快贴自动粘贴通过 `RemoteDesktop` Portal 持久授权实现，未授权时优雅降级为仅复制。

X11 与 KDE Plasma Wayland 下均支持应用窗口控制和全局快捷键（KDE Plasma Wayland 通过宿主自动安装并加载的 KWin 后端实现）。其他 Wayland 桌面可使用总览、最近项目、开发工具箱、Emoji、备忘、Skills 管理与设置；外部应用窗口控制与全局快捷键暂未支持。

## 启动

在图形会话中运行 `./bin/sean-toolbox`，将 `sean-toolbox-ui` 保留在同一目录。
运行后打开主界面的「总览」页（`Ctrl+1`），按 `Ctrl+K` 可搜索跳转全部页面与 13 项开发工具；X11 与 KDE Plasma Wayland 下默认支持 `Ctrl+Alt+Space`（最近项目）、`Ctrl+Alt+A`（截图）、`Ctrl+Alt+E`（Emoji），也可从托盘菜单或命令行打开各页面。

## 加入应用菜单

在解压后的目录执行以下命令。这会复制两个程序及桌面入口到当前用户目录：

```sh
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" \
  "$HOME/.local/share/icons/hicolor/scalable/apps" "$HOME/.local/share/icons/hicolor/256x256/apps"
cp bin/sean-toolbox bin/sean-toolbox-ui "$HOME/.local/bin/"
chmod +x "$HOME/.local/bin/sean-toolbox" "$HOME/.local/bin/sean-toolbox-ui"
cp share/applications/sean-toolbox.desktop "$HOME/.local/share/applications/"
cp share/icons/hicolor/scalable/apps/sean-toolbox.svg "$HOME/.local/share/icons/hicolor/scalable/apps/"
cp share/icons/hicolor/256x256/apps/sean-toolbox.png "$HOME/.local/share/icons/hicolor/256x256/apps/"
```

桌面会话的 PATH 需要包含 `~/.local/bin`。若未包含，请将安装后 `.desktop` 文件的
`Exec=` 改为程序的绝对路径，路径有空格时用双引号包围。

## 更新

从托盘退出工具箱，或运行 `./bin/sean-toolbox quit`，再替换两个程序。
配置保存在 `$XDG_CONFIG_HOME/sean-toolbox/config.json`；未设置该变量时为
`~/.config/sean-toolbox/config.json`。
