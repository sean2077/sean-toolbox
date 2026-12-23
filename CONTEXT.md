# 项目术语

中文文档和界面使用中文术语；代码、协议和标识符保留英文原名。下列中英文名称指同一概念。

## 核心概念

**宿主（host）**：
常驻进程 `toolbox-host`，二进制名 `sean-toolbox`。负责单实例、全局快捷键、托盘、配置事务、窗口 worker、Skills worker 与后台调度以及跨机协同 worker（`link`：鼠键共享 + 星型多端剪贴板）；不链接 Slint、SQLite 或项目索引模块。
_Equivalent (en)_: host
_Avoid_: 服务端、后台界面

**界面（UI）**：
按需启动的 Slint 前端 `toolbox-ui`，二进制名 `sean-toolbox-ui`。由宿主管理单实例和生命周期，自动收起后按配置的缓存时间释放，主动关闭后释放。
_Equivalent (en)_: UI, frontend
_Avoid_: 主程序（主程序指宿主）

**共享消息（shared message）**：
Rust 与 Slint 都使用的无参数文案，定义在 `.slint` 的 `ui.common.*` 上下文中；构建期同时生成 `messages::common_*`，同一概念只有一条 PO 译文。
_Equivalent (en)_: shared message, common message
_Avoid_: 公共标签（含义不够具体）

**应用窗口（application window）**：
由 `toolbox-windows` 控制的外部应用窗口，例如终端、编辑器或浏览器窗口。
_Equivalent (en)_: application window
_Avoid_: 窗口（单独使用时含义不清）

**窗口 worker（window worker）**：
宿主内执行 `WindowService` 的专门线程，收到请求后执行窗口操作。
_Equivalent (en)_: window worker

**KWin 后端（KWin backend）**：
Linux Wayland 会话下由宿主生成并加载的 KWin 脚本与窗口规则。脚本由合成器注册全局快捷键、切换应用窗口，并通过用户 systemd 模板单元请求宿主启动应用；窗口规则将最近项目面板排除在任务栏和窗口切换器之外；仅在 KDE Plasma 上可用。
_Equivalent (en)_: KWin backend
_Avoid_: Wayland 后端（非 KDE 的 Wayland 合成器不支持）

**启动候选（launch candidate）**：
应用配置中 `launch` 数组的一项，包含可执行文件、独立参数数组和工作目录。按顺序尝试；某个候选成功启动后，不再尝试后续候选。
_Equivalent (en)_: launch candidate

**最近项目（recent project）**：
从 VS Code Stable 标准用户目录读取的一条历史目标，包括本地文件夹、`.code-workspace` 或远程 URI。
_Equivalent (en)_: recent project

**修订版本（config revision）**：
配置保存使用的乐观并发版本号。保存必须携带宿主当前修订版本；过期或重复的保存会被拒绝，且不改动磁盘文件。
_Equivalent (en)_: config revision
_Avoid_: 版本号（版本号也指应用版本）

**循环位置（cycle position）**：
同一应用多个窗口之间的当前切换位置。切换到其他应用后保留，下一次按键继续选择后继窗口。
_Equivalent (en)_: cycle position

**连续循环（continuous cycle）**：
`cycle_continuous` 控制多个窗口切换到末尾后的行为：开启时回到第一个窗口，关闭时将全部窗口最小化。
_Equivalent (en)_: continuous cycle

**空闲释放（idle release）**：
界面自动收起后，等待配置的缓存时间再退出；`0` 表示立即释放。另一可见界面、草稿、对话框或进行中的操作会延后退出。主动关闭最后一个界面会跳过缓存时间。宿主继续运行。
_Equivalent (en)_: idle release

**工具箱（toolbox）**：
整个 Sean Toolbox 应用，包括宿主与按需界面。
_Equivalent (en)_: toolbox

**Skills 主副本（managed skill）**：
工具箱独立数据目录内管理的一份 Skill 副本，来源可以是 GitHub 仓库或本机复制导入。各应用启用时默认以符号链接指向主副本，也可切换为复制部署；主副本不放在会被多个应用自动读取的共享 Skills 目录。
_Equivalent (en)_: managed skill, master copy

**部署方式（deploy mode）**：
Skills 的全局设置，决定新启用的部署目标使用符号链接（默认）还是复制主副本。已有部署保持原方式；停用再启用后按当前方式部署。链接方式的本机导入不受此设置影响。
_Equivalent (en)_: deploy mode
_Avoid_: 同步方式、安装方式（安装方式也指仓库安装或本机导入）

**通用部署目标（shared .agents target）**：
Skills 的部署目标 `~/.agents/skills`，供支持该共享目录的工具读取。部署、更新、停用和冲突保护与其他应用目标相同；主副本仍保存在工具箱独立数据目录。
_Equivalent (en)_: shared .agents target
_Avoid_: 主副本目录（主副本不在此目录）

**链接技能（linked skill）**：
以本机目录为源、不保存主副本的 Skill。部署目标使用指向源目录的符号链接部署；源目录的修改立即生效，不参与远程更新，卸载只移除工具箱创建的链接并保留源目录。
_Equivalent (en)_: linked skill

**每日更新（daily update）**：
宿主运行期间，每次全量更新成功后间隔 24 小时更新已安装且有仓库来源的 Skills；失败后重试，下次启动补跑已过期任务。本机导入不自动更新，不自动安装发现页的新项。
_Equivalent (en)_: daily update

**贴图置顶（pin window）**：
由截图覆盖层生成的无边框置顶浮窗（标题前缀 `Sean Toolbox · Pin`），用于在屏幕最前对照参考截图，支持多窗口、缩放、透明度调节、拖拽与离线识别。
_Equivalent (en)_: pin window, pinned screenshot

**备忘快贴（memo quick-paste）**：
面向高频常用文本、代码片段和图片的轻量收藏与一键快贴模块（`toolbox-memos`）。通过单个全局快捷键唤出置顶浮动面板（标题前缀 `Sean Toolbox · `），支持剪贴板直录、多标签与中文拼音检索、Frecency 排序、动态模板变量、代码语法高亮、软删除回收站，以及复用本机 Git 的 GitHub 私有仓库程序化无冲突同步。
_Equivalent (en)_: memo quick-paste, memo panel

**开发工具箱（DevTools）**：
纯 Rust + Slint 实现的离线开发者高频工具集（`toolbox-devtools` + `DevToolsWindow`）。以独立可调整大小窗口（标题 `Sean Toolbox — DevTools` / `Sean Toolbox — 开发工具箱`）按需启动，关闭后参与空闲释放；涵盖 JSON/TOML、编解码与 URL 解析、哈希与 HMAC、JWT 解析、时间戳、正则测试、文本对比、UUID/随机生成、命名与文本处理、进制转换、IP/CIDR 子网计算、颜色与对比度、二维码生成 13 项工具，支持 4 分组侧栏、中英文/拼音搜索、剪贴板智能探测以及每项工具独立全局快捷键（按下直达该工具并自动粘贴与格式化剪贴板文本）。
_Equivalent (en)_: DevTools, developer tools

**跨机协同（Link）**：
统一的跨机鼠键共享（KVM）与星型多端剪贴板同步模块（`toolbox-link-net` + `toolbox-kvm` + `toolbox-clipboard` + 可选 Windows 提权服务 `toolbox-kvm-service`）。基于 Noise NNpsk0（`link.key`）与双独立 TCP 通道（默认 `24802` 剪贴板 / `24803` 鼠键，`24804/udp` 可选局域网自动发现），支持 Linux Wayland/X11、Windows（用户态零 UAC + 可选系统服务）与 macOS 全双向控制端（Hub）/被控端（Client）、5×5 二维屏幕拓扑网格、USB HID Usage 物理键码与修饰键重映射。
_Equivalent (en)_: link, cross-machine link
_Avoid_: 剪贴板同步（仅指子能力，不再作为顶层入口）

**总览（overview）**：
管理窗口默认首屏（`UiPage::Overview`，`Ctrl+1`），集中展示常驻宿主/跨机协同/Skills 实时状态卡片、常用功能快捷启动、全局快捷键速览与开发工具直达入口。
_Equivalent (en)_: overview, home hub

**命令面板（command palette）**：
管理窗口内通过 `Ctrl+K`（macOS `⌘K`）唤出的快捷跳转浮层，支持中英文、全拼与拼音首字母模糊检索全部页面、13 项开发工具及常用即时操作。
_Equivalent (en)_: command palette

**混合智能保存（hybrid smart save）**：
界面设置提交策略：单点外观与功能偏好（语言、主题、强调色、界面密度、开机自启、截图格式、OCR 模型、Emoji 输出/肤色/语义模型、开发工具自动探测等）在无未保存草稿时立即提交保存；多字段或会重启宿主 worker 的配置（应用配置、跨机协同网络与拓扑、热键编辑等）保留草稿并通过底部悬浮脏状态保存条（`Ctrl+S` / 放弃）统一提交。
_Equivalent (en)_: hybrid smart save
