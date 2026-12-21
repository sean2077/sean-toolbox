# 使用指南

[返回首页](../README.md)

## 打开工具箱

点击应用图标或左键点击托盘图标，会打开主界面（管理窗口）的“窗口切换”页，侧栏可进入最近项目、Skills、跨机剪贴板、截图、Emoji、备忘快贴、开发工具箱、设置和运行状态。宿主已在后台运行时，再次点击图标会唤起主界面。

`Ctrl+Alt+Space`、托盘菜单的“最近项目”和 `sean-toolbox show projects` 用于打开独立的最近项目面板。开机启动或 `--background` 仍只启动常驻宿主。

## 最近项目

按 `Ctrl+Alt+Space` 唤出项目面板。每次打开都会刷新历史、清空搜索并聚焦输入框；空搜索按最近访问顺序显示，输入后按项目名和路径模糊匹配。在 KDE Plasma Wayland 下，宿主会安装 KWin 窗口规则（需要 `kreadconfig6` 和 `kwriteconfig6`）将面板排除在任务栏和窗口切换器之外，不会与主窗口一起显示为两个独立任务。

| 操作 | 快捷键或鼠标动作 |
| --- | --- |
| 选择项目 | `↑` / `↓`，或单击；到首尾时停止 |
| 按页移动 | `Page Up` / `Page Down` |
| 打开项目 | `Enter` 或双击 |
| 展开或收起完整路径 | `Alt+Enter` 或底部信息按钮；展开后可选中并复制路径 |
| 聚焦并全选搜索 | `Ctrl+K` / `Ctrl+F` |
| 刷新历史 | `Ctrl+R` |
| 打开管理窗口 | `Ctrl+,` 或右上角设置按钮 |
| 收起面板 | `Esc` 或切换到其他窗口 |

面板内的 `Ctrl` 组合键在 macOS 上也支持对应的 `⌘` 组合键。列表会缩短较长路径的中间部分，保留开头和末尾；悬停或展开详情可查看完整路径，远程项目另有标记。详情展开时，第一次 `Esc` 收起详情，再次按下才收起面板。打开成功后面板收起；失败时保留搜索结果并显示错误。

项目列表来自 VS Code Stable 标准用户目录的历史记录，包括本地文件夹、`.code-workspace` 文件和远程 URI。数据库以只读方式打开，普通最近文件不列入项目列表。可在设置中指定 VS Code 可执行文件；Insiders、便携版、自定义数据目录和自定义 profile 暂不支持自动发现。

## 应用快捷键

在管理窗口的“窗口切换”页搜索或选择已有应用，也可以添加新应用。基本编辑区集中显示程序、显示名称、快捷键和窗口行为；选择程序后，新配置会建议名称和匹配规则，仍可修改。

点击快捷键旁的“录制”，等待“准备录制”结束、显示录制提示后，再按所需组合键，也可以直接输入快捷键文字。`Esc` 取消录制并保留原值，`Backspace` 或 `Delete` 清空当前快捷键。录制期间，本工具已注册的快捷键会交给录制框，退出录制后恢复原有功能。语法错误或与其他配置重复时，在字段旁提示；其他软件占用等系统注册问题在保存时报告，草稿会保留。

匹配标识、配置 ID、目标系统、启动参数和其他启动候选在“高级选项”中。匹配标识因平台而异：

| 平台 | 匹配标识示例 |
| --- | --- |
| Windows | 进程文件名，如 `Code.exe`；也支持 `class:<窗口类名>` 精确匹配窗口类 |
| macOS | bundle ID、应用名或可执行文件名，如 `com.microsoft.VSCode` |
| Linux X11 | WM_CLASS 或进程文件名，如 `org.wezfurlong.wezterm` |
| Linux Wayland（KWin） | 应用 ID（`resourceClass`），如 `org.wezfurlong.wezterm` |

普通切换模式的行为：

- **没有窗口**：按顺序尝试启动候选。一个候选启动成功后等待窗口出现。
- **一个窗口**：窗口在前台时最小化，否则切回该窗口。
- **多个窗口**：按稳定顺序依次切换。开启连续循环时，末尾回到第一个窗口；关闭时，末尾将全部窗口最小化，再次按键从头开始。

切换到其他应用后，再按快捷键会接着上次的位置选择下一个窗口。“仅最大化新窗口”用于启动时的窗口大小；已有窗口保留原尺寸。应用启动期间主动切换到其他窗口，会停止自动聚焦。

默认配置包含 VS Code `F4` 和 Chrome `F5`；WezTerm 默认不绑定快捷键，由 WezTerm 自带的 quake 下拉（Windows fork 或 Linux KWin 脚本）或托盘切换。Windows 会尝试常用安装目录，macOS 使用 `/Applications`，Linux 使用 `PATH`；安装位置不同时，在编辑区修改启动程序。

Linux Wayland（KDE Plasma）由合成器通过 KWin 后端负责全局快捷键和窗口切换：宿主把当前配置渲染成 KWin 脚本，写入 `~/.local/share/sean-toolbox/kwin/sean-toolbox-wayland.js` 并直接通过会话 D-Bus 调用 KWin 的脚本接口加载，同时写入 KWin 窗口规则（`kreadconfig6` / `kwriteconfig6`）将最近项目面板排除在任务栏之外。脚本按快捷键切换应用窗口；应用没有窗口时，脚本启动 `sean-toolbox-launch@<id>.service`，由宿主执行启动命令。宿主退出时卸载脚本。

- 保存配置后，脚本会重写并重载，宿主同时把新快捷键写入 KGlobalAccel（KWin 不会更新已注册动作的绑定）；`sean-toolbox toggle <id>` 和托盘切换通过 KGlobalAccel 触发同一个脚本动作，与物理快捷键行为一致。
- WezTerm 的 `F3` 由 quake 的 KWin 脚本持有，默认配置已不绑定该键；手动设置 `F3` 会让两个动作争用同一键。
- 非 KDE 的 Wayland 合成器仍只支持项目搜索和设置，窗口切换与全局快捷键不可用。

“保存应用”成功后留在当前编辑区，继续调整无需重新选中。“测试已保存配置”使用最近一次成功保存的内容，编辑中的草稿仍会保留。只有当前系统支持、已启用且已有保存版本的应用才能测试；通用设置中关闭应用快捷键时也不可测试。列表搜索不会改变配置身份，删除与切换应用时的放弃修改确认会明确说明具体操作。

### WezTerm 下拉终端（Windows）

Windows 新配置会启用独立的 WezTerm 下拉窗口，但默认不绑定快捷键。如有需要，在应用编辑区为它设置一个快捷键，或从托盘切换；窗口显示在鼠标所在显示器的顶部，占工作区全部宽度和一半高度。终端在前台时再按该快捷键隐藏，再次唤出时继续同一个 shell；隐藏期间，命令和终端任务继续运行。

已有配置在应用编辑区选择 WezTerm，勾选“启用 WezTerm 独立下拉”，保存即可。快捷键、启动参数和工作目录沿用已保存的内容；安装位置不同时，选择本机的 `wezterm-gui.exe`。

下拉终端与普通 WezTerm 窗口分开管理，窗口身份由工具箱自动设置。字体、配色、默认 shell（`default_prog`）继续读取你的 WezTerm 配置。下拉窗口去掉标题栏、保留可调整大小的边框；改变字号时保持外框尺寸。

收起使用 Windows 窗口隐藏。退出工具箱，或停用、移除该应用配置后，工具箱会把它隐藏的窗口恢复为可见，终端会话继续保留。只关闭工具箱的管理界面时，快捷键仍可使用。

### Quake 停靠

在应用编辑区的“下拉与停靠”中开启停靠，将一个应用窗口放在屏幕边缘。同一快捷键始终唤回这个窗口；窗口在前台时再按一次收起。Windows 使用隐藏，macOS 和 Linux X11 使用最小化。

- 停靠方向：上、下、左、右。
- 尺寸：显示器可用工作区的 10–100%，宽高分别设置。
- 对齐：起始、居中、末端。
- 显示器：鼠标所在显示器、前台窗口所在显示器、主显示器。
- 预设：顶部半屏、右侧边栏、铺满工作区。编辑区可预览布局，保存后下次唤起应用。

定位使用显示器工作区，避开任务栏或 Dock；最终尺寸还受目标应用最小尺寸和终端字符网格影响。

| 选项 | 支持平台 |
| --- | --- |
| 显示时置顶 | Windows、Linux X11；收起或退出工具箱后恢复原置顶状态 |
| 失去焦点时自动收起 | Windows；所属对话框获得焦点时保持显示 |

macOS 的窗口定位需要辅助功能权限；Linux 需要 X11、EWMH 窗口管理器和 XRandR 1.5。Quake 模式使用自己的窗口和尺寸设置，普通模式的连续循环、启动最大化选项在关闭 Quake 后使用。

## Skills 管理

从托盘或管理窗口打开“Skills 管理”，也可以运行 `sean-toolbox show skills`。此功能参考 CC Switch 的集中管理方式，主副本保存在工具箱配置目录下的 `skills/`，再按所选应用部署。默认使用符号链接；可在“仓库”页的“默认部署方式”中切换为复制，列表底部的“部署设置”也可进入此处。

### 添加、发现与安装

1. 在“仓库”页的来源区域填写 `owner/repo` 或 `https://github.com/owner/repo`，例如 `sean2077/skills`。分支留空时跟随仓库默认分支，也可填写指定分支。添加成功后自动进入“发现”并读取来源。首次使用会预置官方 `anthropics/skills` 来源，也可以移除后添加其他来源。
2. 在“发现”中搜索名称、描述或来源，点击条目进入详情，选择需要启用的应用，然后安装。只读取 `SKILL.md` 开头的元数据，正文较长不影响发现；格式无法识别的条目会被跳过，并显示提示，不影响其他技能。重新发现会按当前仓库重新生成跳过提示，移除仓库时也会清除其提示。
3. 在“已安装”中通过每行的部署目标按钮调整部署状态；窄窗口可进入详情调整。也可按状态和来源筛选，勾选多个技能后，点击批量栏中的部署目标图标为所选技能统一启用或停用：图标带勾表示所选技能都已部署，点击会全部停用；带“−”表示部分部署，与未部署时一样，点击会全部启用。悬停图标可查看部署数量和点击效果。切换筛选保留选择，批量栏会同时显示已选数量和当前筛选隐藏的数量；“清除选择”清除全部选择。来源筛选按仓库记忆，移除该仓库后回到“全部”。在详情中操作使技能离开当前筛选时，详情仍停留在该技能上。
4. 点击技能查看详情，包括完整描述、源路径、主副本或链接方式、版本、各部署目标目录和具体错误。每行右侧的“···”提供单独更新（仅仓库来源）或卸载（需确认）。“操作状态”集中查看更新计划、操作状态和真实条目错误。
5. 已安装列表中，技能名称右侧依次显示来源标签和启用状态（“已启用”高亮，“未启用”为灰色）。来源标签显示为 `owner/repo@提交`，例如 `sean2077/skills@1447723`，用于和上游最新提交对比；点击标签（或在详情中点击“打开来源”）在浏览器中打开该提交下的技能目录，链接技能打开其源目录，本机复制的技能打开主副本目录。

仓库下载需要 Git 可执行文件位于 `PATH`。程序不弹出交互式登录；私有仓库需要提前配置可用的 Git 凭据。网络错误或没有访问权限会显示在仓库和操作结果中，保留已安装版本。

| 部署目标 | 默认部署目录 |
| --- | --- |
| Claude Code | `~/.claude/skills` |
| Codex | `~/.codex/skills` |
| Gemini CLI | `~/.gemini/skills` |
| OpenCode | `~/.config/opencode/skills` |
| Grok Build | `~/.grok/skills` |
| 通用 (.agents) | `~/.agents/skills` |

这里的 `~` 为当前用户主目录，目前使用这些默认路径，不读取 CC Switch 的自定义路径设置。Codex 使用自定义 `CODEX_HOME` 时，需要自行将目标保持在实际读取的位置；本版没有应用路径覆盖设置。

“通用 (.agents)”将技能部署到 `~/.agents/skills`，供支持该目录的工具读取。已有技能不会自动启用新增目标。安装、本机导入、已安装详情和批量操作均可选择此目标，支持与其他应用相同的符号链接或复制部署。

开关控制工具箱在对应目录中的部署。通用目录也不作为主副本目录，主副本仍保存在工具箱独立数据目录中。OpenCode、Grok Build 还可能读取 `~/.claude/skills`，各工具也可能读取通用目录、项目目录或其他兼容目录，因此关闭某个部署开关不保证应用从所有来源停用该 Skill；必要时同时整理兼容目录，或使用对应应用的原生禁用设置。

### 部署方式

“仓库”页的“默认部署方式”对仓库安装和“复制导入”的受管技能生效，默认“符号链接”，也可以切换为“复制”，选择后立即保存。各技能详情页会提示当前默认方式，并提供跳转到“部署设置”的入口。切换只改变之后启用的部署目标；已有部署保持原方式，关闭再打开该技能对应的部署开关，即可按当前方式重新部署。链接方式的本机导入始终使用符号链接，不受此设置影响。

- **符号链接**：部署目录是指向主副本的符号链接。更新主副本后，所有已启用目录立即读取新内容，不额外占用空间。Windows 需要开发者模式或符号链接权限；创建失败时操作会报错，可切换为复制后重试。
- **复制**：每个部署目录保存独立副本，不需要额外系统权限。更新、停用和卸载会校验副本指纹，检测到本地修改时停止操作。

也可以运行 `sean-toolbox skills deploy symlink` 或 `sean-toolbox skills deploy copy` 切换。部署方式与每日更新保存在 `skills/state.json`，不写入配置文件 `config.json`。

### 本机导入与移除

可以扫描上述全部部署目录（包括通用目录 `~/.agents/skills`），以及 CC Switch 的默认主副本目录 `~/.cc-switch/skills`，或者选择一个包含 `SKILL.md` 的本机文件夹。工具箱已经管理的部署不会重复列为待导入项。两种入口都会先显示导入确认，核对源目录并勾选部署目标，再直接选择底部的导入方式：

- **复制导入**：保存独立主副本，再按当前默认部署方式链接或复制到所选部署目标；符号链接方式在 Windows 需要开发者模式或符号链接权限。
- **链接导入**：保留原目录，并在所选部署目标创建指向它的符号链接；源目录的修改立即生效，不参与远程更新。Windows 需要开发者模式或符号链接权限。

部署目录中的符号链接或 Windows junction 会在“本机技能”中列为链接条目并显示目标。选择“链接”导入可接管已经指向同一来源的链接；选择“复制”则读取真实目标并复制。指向其他位置的已有目录不会被覆盖。扫描到或选择的文件夹与已管理技能同名（不区分大小写）时，确认页改为提供“查看已安装技能”，不会重复导入。

启用前会检查目标目录：受管技能不会覆盖已存在且不由工具箱管理的同名目录或链接，即使内容相同；链接方式的本机导入只接管指向同一来源的链接。导入原部署目录后，如果希望由工具箱管理该位置，请先将原目录移出，再启用对应部署。停用和卸载只操作工具箱登记的副本或链接，链接的源目录始终保留；检测到主副本、部署目录或应用链接有本地修改或替换时，操作会停止并显示冲突。请先自行保留、整理冲突目录，再重试；不会静默丢弃修改。

### 每日自动更新

“每日自动更新”默认关闭，可在 Skills 页面直接开启。开启后立即检查，之后每次全量更新成功间隔 **24 小时**再更新；部分失败后 **1 小时**重试。仅更新已经安装且有仓库来源的 Skills，不自动安装新发现的 Skills，也不更新无来源的本机导入项。

调度由宿主管理：关闭管理界面后继续执行；退出整个工具箱或关机期间不运行，下一次启动时补跑已到期任务。希望登录后自动开始，可在通用设置中同时开启“开机启动”。界面显示上次尝试、上次成功、下次更新和错误；手动更新与自动更新串行执行。

更新前检查主副本及各启用目录的内容指纹，遇到本地修改会跳过该项并保留原文件；其他无冲突项仍可继续更新。符号链接部署直接跟随主副本更新；复制部署会替换各应用副本。每项先准备完整目录，再替换文件与状态，失败时回滚。仓库下载不会执行 Skill 内的脚本。

Skills 的独立状态（包括部署方式和每日更新）与主副本保存在配置目录的 `skills/`，不包含在“设置”页的应用配置 JSON 导出中。链接技能只在状态中记录源目录，源目录本身不在工具箱数据目录内，备份时需单独保留。备份时先退出工具箱，再保留该目录、相关部署目录和链接技能的源目录。当前版本支持仓库和本机目录管理；未提供 CC Switch 的 skills.sh 市场搜索、ZIP 导入及备份恢复界面。

## 设置与界面关闭

设置中可切换中文或英文、选择跟随系统或固定明暗主题，分别启停最近项目和应用快捷键，并设置开机启动。Linux 下开机启动写入 XDG autostart，并为 systemd 生成的单元添加 `Restart=on-failure`（3 秒），宿主异常退出会自动重启；从托盘或命令行主动退出不会重启。语言和主题都会即时预览，保存后保留，撤销时恢复。语言预览同步更新管理窗口、最近项目面板及其操作提示和摘要；托盘菜单在保存语言设置后更新。

应用与通用设置分别保留草稿，导航会标记尚未保存的修改。窗口较窄时，导航自动折叠为带提示的图标，主内容继续可滚动使用。设置页按功能分为“通用”“最近项目”“窗口切换”“技能管理”“跨机剪贴板”“配置文件”“截图”“Emoji”八类，左侧切换；搜索时跨类显示匹配项。保存失败时自动切到出错字段所在的分类。保存与撤销操作固定在底部，对所有分类生效。Skills 操作直接提交到宿主，不依赖通用设置的保存按钮。

| 管理窗口操作 | 快捷键 |
| --- | --- |
| 搜索当前页面 | `Ctrl+F`；在状态页聚焦诊断详情 |
| 返回并搜索最近项目 | `Ctrl+K` |
| 新增应用（应用页） | `Ctrl+N` |
| 保存当前编辑页 | `Ctrl+S` |
| 最近项目 / 窗口切换 | `Ctrl+1` / `Ctrl+2` |
| 设置 / 运行状态 | `Ctrl+3` / `Ctrl+4` |
| Skills / 跨机剪贴板 / 截图 / Emoji | `Ctrl+5` / `Ctrl+6` / `Ctrl+7` / `Ctrl+8` |

macOS 也支持上述快捷键对应的 `⌘` 组合键；悬停导航项可查看对应快捷键。确认框和 Skills 详情优先接收 `Esc`，先退出当前确认或详情，再处理窗口关闭。

“自动收起后缓存”控制最近项目面板在失焦或打开项目后收起时，界面进程保留多久。默认 `0` 秒，可设为 `1–3600` 秒以加快再次唤起。已有配置沿用保存的数值。

主动点击关闭按钮、选择“关闭界面”或按 `Esc` 关闭最后一个界面时，进程立即退出。另一界面仍可见、存在草稿、文件对话框或操作尚未完成时，会继续保留界面进程。关闭有修改的管理窗口时，会询问是否放弃修改。托盘和全局快捷键由常驻宿主继续处理。

## 跨机剪贴板

工具箱内置 Windows 与 Linux Wayland 两台设备之间的剪贴板同步，面向固定配对的两台电脑，不做自动发现、云端或历史记录。

### 角色与密钥

- 监听端（例如 Linux）：`role=listen`，监听 `0.0.0.0:24802`。
- 连接端（例如 Windows）：`role=connect`，`peer` 填监听端的局域网地址或主机名加 `:24802`（例如 `192.168.1.10:24802`）。
- 协议使用 Noise NNpsk0；两端必须有相同的 32 字节预共享密钥。没有密钥或密钥不一致时只报告认证失败。

生成密钥：

```text
sean-toolbox clipboard keygen
```

- Linux：`~/.config/sean-toolbox/clipboard.key`（0600）
- Windows：`%LOCALAPPDATA%\SeanToolbox\clipboard.key`
- 密钥不进 `config.json`，也不要出现在命令行参数里；拷贝时用 scp 传文件。

### 行为

- **文字、HTML、图片**：复制后立即发到另一台电脑并写入它的剪贴板，粘贴不用等，对方离线也能粘。
- **文件和文件夹**：复制时只发送文件清单；在另一台电脑真正粘贴时才开始传。小文件（不到一秒能传完）直接粘出来。大文件这次粘贴先落空，桌面通知显示"正在接收"，传完再通知"文件已就绪"，再粘贴一次就从本机缓存直接粘出。Dolphin 等 Qt 程序读剪贴板最多只等 1 秒，所以大文件无法一次粘贴到位。
- 任一边重新复制，都会替换掉对方剪贴板上还没传的文件，并取消正在进行的传输。复制之后又被改动过的文件不会发送。
- 文字/HTML 单项上限 16 MiB，图片 64 MiB，超出的部分不同步并弹通知；文件总量上限由 `max_transfer_bytes` 决定（最大 1 GiB）。密码管理器标记的敏感内容不同步。本机历史继续用 Klipper / Win+V。

### 远程控制时让位

UU 远程、ToDesk、AnyDesk、RustDesk、VNC 等远控软件自带剪贴板同步。它们和本工具箱同时运行时，双方都会把对方的写入当成"本机复制"再转发，导致远程端粘贴到的内容被另一台电脑的剪贴板覆盖。工具箱因此提供自动让位：

- 检测到名单中的远控进程时，暂停双向剪贴板同步：不读本机 selection，不把对端内容写进本机；连接和心跳保持。
- UU 远程的主机进程常年驻留，只有连接了 viewer 时才会启动 `ffmpeg` 编码子进程，所以 `uuremote-server` 只在存在 `ffmpeg` 子进程时才算活跃。其他远控进程按进程名判断。名单只包含被控端进程；`GameViewer.exe`、`uuremote-viewer` 这类控制端/viewer 进程不参与自动暂停，因为机器作为控制端时仍然需要本工具箱。
- 远控会话消失后默认再等 3 秒恢复，避免编码器重启造成短暂恢复。暂停期间发生的复制全部丢弃，恢复时不补发，防止把旧剪贴板灌回本机。
- 剪贴板页显示"同步状态"，可手动"暂停同步 / 恢复同步"；手动暂停不写入配置，重启后回到自动判断。自动暂停会持续到远控会话结束，界面上的"恢复同步"只撤销手动暂停；要覆盖自动判断，需关闭设置里的"远程控制时暂停"并保存（宿主会重启剪贴板服务）。
- 这是"只保留一个同步器"的互斥：如果同时使用 Deskflow、Synergy、Input Leap 或 KDE Connect 的剪贴板功能，请直接关闭它们的剪贴板同步，本工具箱不会因为它们的常驻进程而暂停。

自动检测默认开启，进程名单可在 `config.json` 的 `clipboard.suspend.processes` 中增删；`uu_child` 置空表示 `uuremote-server` 一运行就暂停。

**Windows 被控端（例如让另一台电脑控制 Windows）**：UU 官方的被控服务常驻，进程名无法区分“正在被控”和“只是安装了 UU”，viewer 进程更不能作为暂停信号。因此在 Windows 被控端保持 `suspend.auto=false`，在让另一台电脑控制该机器之前，用托盘菜单的“暂停剪贴板同步”（或 `sean-toolbox clipboard pause`）手动暂停；会话结束后选“恢复剪贴板同步”或 `clipboard resume`。这样 UU 官方被控端与官方控制端之间的剪贴板可以正常使用，同时不会和本工具箱互踩。托盘菜单也提供“跨机剪贴板”页入口。

**已知限制（2026-11-22）**：UU Remote 的 Linux host 0.2.64 与官方 Windows viewer 4.48 的文本剪贴板协议不兼容。host 发出 rich format offer 后 viewer 只回确认、不请求数据；反向 viewer 也不发送剪贴板。实测即使暂停本工具箱，UU 双向仍失败，本工具箱的自动让位只能防止两套同步器互踩，不能修复 UU 自身。遇到这种组合时，可关闭本工具箱的“远程控制时暂停”并让 Sean Toolbox 负责两台电脑之间的剪贴板，或等待上游修复；上游跟踪：https://github.com/VallierDev/uu-remote-linux/issues/211

### 配置

在界面里改即可：“设置”页的“跨机剪贴板”分类，或左侧导航的“跨机剪贴板”页（快捷键 `Ctrl+6`，设置在上，连接状态、传输进度和缓存在下）。角色选“监听”时显示监听地址，选“连接”时显示对端地址；对端地址可以填 IP 或主机名加端口，主机名每次重连都会重新解析。改完点“保存设置”，宿主会按新配置重启剪贴板服务。

对应的 `config.json` 段：

```json
"clipboard": {
  "enabled": true,
  "role": "listen",
  "listen": "0.0.0.0:24802",
  "peer": "",
  "max_transfer_bytes": 1073741824,
  "suspend": {
    "auto": true,
    "processes": [
      "uuremote-server",
      "todesk",
      "anydesk",
      "rustdesk",
      "sunshine",
      "teamviewer",
      "wayvnc",
      "krfb",
      "x11vnc",
      "parsecd.exe"
    ],
    "uu_child": ["ffmpeg"],
    "recover_delay_seconds": 3
  }
}
```

连接端把 `role` 改成 `connect`，填 `peer`。旧版本写入的 `mode` 字段会被忽略，保存时去掉。两端必须使用同一协议版本（v3）；版本不一致时状态里会提示两边都更新。配置总是保存为 schema 2；旧 schema 1 会迁移。

### 状态、缓存与网络

```text
sean-toolbox clipboard status
sean-toolbox clipboard clear-cache
sean-toolbox clipboard pause
sean-toolbox clipboard resume
```

`status` 输出连接状态、最近收发、收发计数、文件传输进度、缓存占用、暂停状态和错误；`suspended_by` 为 `manual` 或触发暂停的远控进程名。`pause` / `resume` 与界面按钮相同：`pause` 增加手动暂停，`resume` 只撤销手动暂停；自动检测到的远控会话仍会保持暂停。两者只影响当前运行，不修改配置。监听端需要在防火墙放行 `24802/tcp`（建议仅允许局域网私网来源）；建议给监听端做 DHCP 保留，或把 `peer` 填成能解析的主机名。

收到的文件先放在 `$XDG_CACHE_HOME/sean-toolbox/clipboard`（Linux）或 `%LOCALAPPDATA%\sean-toolbox\clipboard`（Windows），粘贴时由目标程序拷到你选的位置。缓存在启动时、每次收完文件时和每小时清理一次：超过 24 小时的删除，总量超过 2 GiB 时从最旧的删；当前剪贴板上的那份保留，被删后下次粘贴会重新获取。`clear-cache` 或界面里的“清空缓存”删除全部已接收文件（正在进行的传输除外）。发送方不复制文件，没有缓存。

断线后指数退避重连（最长 30 秒）；45 秒收不到对方任何数据即判定断线，睡眠唤醒或对端重启后自动恢复。

## 配置文件

日常设置可直接在界面修改。配置文件位置如下，也可运行 `sean-toolbox config-path` 查看。

| 系统 | 路径 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\SeanToolbox\config.json` |
| macOS | `~/Library/Application Support/SeanToolbox/config.json` |
| Linux | `$XDG_CONFIG_HOME/sean-toolbox/config.json`；变量未设置或不是绝对路径时，使用 `~/.config/sean-toolbox/config.json` |

手动修改前先退出工具箱，修改后重新启动。解析失败时会保留文件并报告错误。配置文件上限 1 MiB，最多 100 个应用，每个应用包含 1–8 个启动候选。

### 分组结构

配置按所属模块分组。版本 `2` 使用下面的结构；版本 `1` 的扁平配置在读取后自动迁移，并在下次保存时写为分组格式。

```json
{
  "schema_version": 2,
  "general": {
    "language": "zh-CN",
    "theme": "system",
    "autostart": false
  },
  "projects": {
    "enabled": true,
    "hotkey": "Ctrl+Alt+Space",
    "vscode_path": null
  },
  "windows": {
    "enabled": true,
    "profiles": []
  },
  "ui": {
    "idle_seconds": 0
  },
  "clipboard": {
    "enabled": false,
    "role": "listen",
    "listen": "0.0.0.0:24802",
    "peer": "",
    "max_transfer_bytes": 1073741824,
    "suspend": {
      "auto": true,
      "processes": [
        "uuremote-server",
        "todesk",
        "anydesk",
        "rustdesk",
        "sunshine",
        "teamviewer",
        "wayvnc",
        "krfb",
        "x11vnc",
        "parsecd.exe"
      ],
      "uu_child": ["ffmpeg"],
      "recover_delay_seconds": 3
    }
  }
}
```

| 分组 | 字段 | 含义与默认值 |
| --- | --- | --- |
| `general` | `language` | `"zh-CN"` 或 `"en"`，默认 `"zh-CN"` |
| `general` | `theme` | `"system"`、`"light"` 或 `"dark"`，默认 `"system"` |
| `general` | `autostart` | 开机启动，默认 `false` |
| `projects` | `enabled` | 最近项目开关，默认 `true` |
| `projects` | `hotkey` | 项目面板快捷键，默认 `"Ctrl+Alt+Space"` |
| `projects` | `vscode_path` | VS Code 可执行文件路径，默认 `null`，由程序查找 |
| `windows` | `enabled` | 应用快捷键开关，默认 `true` |
| `windows` | `profiles` | 应用配置数组，最多 100 项 |
| `ui` | `idle_seconds` | 自动收起后的界面缓存秒数，默认 `0`，范围 `0–3600` |
| `clipboard` | `enabled` | 跨机剪贴板开关，默认 `false` |
| `clipboard` | `role` | `"listen"`（监听）或 `"connect"`（连接），默认 `"listen"` |
| `clipboard` | `listen` | 监听地址与端口，默认 `"0.0.0.0:24802"` |
| `clipboard` | `peer` | 对端地址或主机名加端口，默认 `""` |
| `clipboard` | `max_transfer_bytes` | 单次文件传输总量上限（字节），默认 `1073741824`（1 GiB，最大 1 GiB） |
| `clipboard` | `suspend` | 远程控制时自动让位配置（`auto`、`processes`、`uu_child`、`recover_delay_seconds`，详见上方“跨机剪贴板”段） |
| `emoji` | `enabled` | Emoji 智能搜索开关，默认 `true` |
| `emoji` | `hotkey` | Emoji 浮窗全局快捷键，默认 `"Ctrl+Alt+E"` |
| `emoji` | `output_mode` | 默认输出行为：`"auto_paste"`（默认，Windows/macOS 尽力自动粘贴，Linux Wayland 回退复制）或 `"copy_only"`（仅复制） |
| `emoji` | `skin_tone` | 默认肤色：`"default"` / `"light"` / `"medium_light"` / `"medium"` / `"medium_dark"` / `"dark"` |
| `emoji` | `semantic_mirror` | 可选的离线语义模型 Hugging Face 镜像地址，默认 `null` |
| `emoji` | `semantic_idle_minutes` | 语义模型空闲卸载保活时长（分钟，0–120），默认 `5` |

未知字段会被拒绝；手写配置时请保留 `schema_version`。Skills 的部署方式、每日更新和已安装列表保存在独立的 `skills/state.json`，不在这个文件中。

### 应用配置示例

下面是一项 Windows 应用配置，放在 `windows.profiles` 数组中：

```json
{
  "id": "vscode",
  "name": "VS Code",
  "platform": "windows",
  "matcher": "Code.exe",
  "hotkey": "F4",
  "enabled": true,
  "maximize": false,
  "cycle_continuous": true,
  "launch": [
    {
      "executable": "%LOCALAPPDATA%\\Programs\\Microsoft VS Code\\Code.exe",
      "args": ["--new-window"],
      "cwd": null
    }
  ]
}
```

`platform` 可取 `windows`、`macos`、`linux`，应用配置只在对应平台启用。`id` 用于命令行切换和导入合并；`cycle_continuous` 控制多个窗口切换到末尾后是否回到第一个。

启动参数使用 JSON 字符串数组，例如 `["--new-window", "D:\\Work\\My Project"]`。程序路径和工作目录支持 `~`、`%VAR%`、`${VAR}` 展开；参数按原样逐项传递。Windows 应用启动项填写 `.exe` 路径。最近项目模块还支持从标准安装布局中的 `code.cmd` 定位到 `Code.exe`。

### Quake 字段

在应用配置中加入 `quake` 对象；省略该字段时使用普通切换模式：

```json
{
  "enabled": true,
  "edge": "top",
  "alignment": "center",
  "width_percent": 100,
  "height_percent": 50,
  "monitor": "cursor",
  "always_on_top": false,
  "hide_on_focus_loss": false
}
```

`edge` 支持 `top` / `bottom` / `left` / `right`；`alignment` 支持 `start` / `center` / `end`；`monitor` 支持 `cursor` / `foreground` / `primary`。置顶和失焦收起的适用平台见前面的 Quake 选项表。

### 导入与导出

设置页可导出当前已保存的 JSON 配置，也可导入工具箱 JSON 或 WinGuake 格式的 INI。选择文件后先预览，检查应用列表、快捷键和提示，再应用。

- **合并**：按 `id` 更新同名应用并追加新应用，`id` 比较不区分大小写；通用设置保持当前值。
- **替换 JSON**：采用文件中的应用列表和通用设置。
- **替换 INI**：采用导入的应用列表，通用设置保持当前值。INI 导入项属于 Windows 配置。

无法转换的快捷键会留空并提示手动设置。保存时校验配置和快捷键冲突，通过后写入文件并应用。

## 截图、离线识别与贴图

按默认快捷键 `Ctrl+Alt+A`、点击托盘菜单“截图”或运行 `sean-toolbox screenshot` 启动交互式截图。工具箱在实时桌面上直接叠加半透明选区层，**不冻结屏幕**，视频、动画和光标保持正常流畅；确认复制、保存、贴图、识别或取色时再瞬时隐藏选区层并捕获当前帧像素。Windows 覆盖全部虚拟桌面显示器；Linux KDE Wayland 通过 `org.kde.KWin.ScreenShot2`（需桌面入口声明受限接口，否则自动回退至 `spectacle -f -b -n`）按需截帧，并借助 KWin 脚本获取顶层窗口几何及覆盖层/贴图置顶规则。

### 智能选区、微调与标注

- **智能选区与微调**：悬停时自动吸附可见顶层窗口，单击即可锁定区域，也可自由拖拽框选并用 8 个带方向光标的控点微调；支持方向键 `↑/↓/←/→` 逐像素微调选区位置、`Shift + 方向键` 逐像素调整宽高。
- **取色**：悬停或调整选区期间按 `C` 直接采样光标下的实时像素并复制 `#RRGGBB` 色值。
- **紧凑图标工具栏与矢量标注**：选中区域后在选区边缘弹出图标工具栏（悬停查看功能与快捷键提示，右侧绿色对勾为“复制并完成”），支持矩形、椭圆、箭头、自由画笔、半透明荧光笔、文字（原生输入法编辑）、马赛克/高斯模糊以及自动递增序号（`1·2·3`）。已绘制对象可切回“移动”模式选中、拖动、改色或按 `Delete` / `Backspace` 删除，支持 `Ctrl+Z` / `Ctrl+Y` 撤销重做。
- **快捷操作**：双击选区 / `Enter` / `Ctrl+C` 复制到剪贴板并退出（开启跨机剪贴板时自动同步到对端）；`Ctrl+S` 另存为；`Ctrl+Shift+S` 按时间戳快速保存到预设目录（默认系统 `Pictures/Screenshots`）；右键两段退出（有选区先取消选区，无选区退出），`Esc` 随时退出。

### 离线 OCR 与二维码识别

在截图工具栏点击识别图标或按 `O`，截图覆盖层立即退出，并在独立的置顶可拖动结果窗口中显示识别内容（不影响继续操作其他软件）：

- **二维码**：立即离线解析选区内的二维码，支持一键复制或直接打开链接。
- **多模型离线 OCR**：主程序不包含模型权重，支持按需下载并本地共存多个离线模型包（默认 **PP-OCRv6 Medium** 约 139 MB 追求最高精度；另可选 **PP-OCRv6 Small** 约 31 MB、**PP-OCRv6 Tiny** 约 6.3 MB、**PP-OCRv5 Mobile** 约 21 MB、**PP-OCRv5 Server** 约 173 MB），以及 **系统原生 OCR**（Windows WinRT / macOS Vision，免下载零体积；Linux 不可用并自动回退至 PP-OCRv6 Medium）。PaddleOCR 模型还可独立开启“页面方向纠偏（0°/90°/180°/270°）”与“文本行上下纠偏（0°/180°）”共享附加包。默认从 Hugging Face 下载并自动回退至 `hf-mirror.com`，可在“设置 → 截图”配置默认模型、自定义镜像、Windows 系统 OCR 语言覆盖，或按包单独下载与删除。OCR 结果弹窗顶部支持临时切换模型并立即重新识别（不改动默认配置），贴图窗口按 `O` 同样复用该弹窗。识别结果按自然阅读顺序排版，支持局部选中复制或一键复制全部文本。

### 贴图置顶

在截图工具栏点击“贴图”或按 `P`，会将当前选区（含已绘制标注）钉在屏幕最前，支持同时保留多个贴图窗口：

- 左键拖拽移动窗口；滚轮缩放（25%–400%）；`Ctrl + 滚轮` 调整透明度（25%–100%）。
- 双击或 `Esc` 关闭贴图；`Ctrl+C` 复制、`Ctrl+S` 另存为、`O` 离线识别文字/二维码、`0` 还原 100%。
- 右键菜单提供复制、另存为、识别、还原尺寸、透明度预设与关闭。
- 截图工具栏（快捷键 `M`）与贴图右键菜单均支持“存入备忘快贴”，将当前图像直接收藏为图片备忘。

## 备忘快贴

在“设置 → 备忘快贴”中录制一个全局快捷键（默认留空，不抢占系统热键），也可以从托盘菜单点击“备忘快贴”或运行 `sean-toolbox memo` 唤出置顶浮动面板；管理窗口侧栏的“备忘快贴”页用于大屏整理、回收站恢复、导入导出与同步管理。

### 面板操作与快捷键

- **检索与筛选**：支持按备注标题、正文、`#标签` 以及中文全拼/首字母搜索，按类型（全部/文本/代码/图片）与标签快速筛选；默认按置顶优先 + 使用频次/最近使用（Frecency）排序。
- **一键快贴**：`Enter` 或双击条目写入剪贴板、收起面板并自动模拟粘贴（Windows `SendInput`、macOS `CGEvent`、Linux X11 `XTest`；Linux Wayland 通过 XDG `RemoteDesktop` Portal 持久授权模拟 `Ctrl+V`，未授权时自动降级为仅复制）；`Shift+Enter` 模拟 `Ctrl+Shift+V`（适合终端）；`Ctrl+C` 仅复制不粘贴；`Alt+1`–`Alt+9` 直接快贴前 9 条。
- **剪贴板直录**：剪贴板中有尚未收录的新文本或图片时，面板顶部显示轻提示条，支持一键“直接记录（`Ctrl+D`）”或“编辑后保存”；在搜索框中按 `Ctrl+V` 遇到剪贴板图片时自动进入新建图片备忘；`Ctrl+N` 新建、`Ctrl+E` 编辑、`Ctrl+P` 置顶、`Esc` 分级返回（退出编辑 → 清空搜索 → 隐藏面板）。
- **隐私、模板与防误删**：
  - 标记“敏感”的条目在列表与预览中默认打码（`••••`），点击“显示明文”才可见；标记“敏感”或“仅本机”的条目快贴时自动跳过跨机剪贴板广播。
  - 按条目开启“模板变量”后，粘贴/复制时自动展开 `{{date}}`、`{{time}}`、`{{datetime}}`、`{{clipboard}}`。
  - 限制单条文本 ≤ 512 KiB、单张图片 ≤ 20 MiB；删除进入回收站并弹出短时撤销条，主窗口可恢复或彻底清除。

### GitHub 私有仓库同步与备份

在“设置 → 备忘快贴”填写 GitHub **私有仓库**地址（SSH 或已配置系统凭证的 HTTPS，复用本机 `git` CLI，不在配置中保存 PAT）和分支名（默认 `main`）：

- 同步树采用一文件一条目（`items/<uuid>.json`）+ 内容寻址图片（`images/<sha256>.png`）；本机使用频次（`usage.json`）与标记为“仅本机（`local_only`）”的条目保存在独立本地目录，绝不推送到仓库。
- 宿主启动拉取一次、运行中默认每 10 分钟定时拉取（设为 `0` 关闭定时），本地增删改防抖 5 秒自动提交并推送；离线时不影响本地使用。
- 两台设备离线改了同一条备忘时，程序自动按较新 `updated_at` 保留原 ID，较旧版本另存为带 `#冲突副本` 标签的新条目，永不遗留 Git 冲突标记。
- 主窗口同时提供自有格式 ZIP（含图片）和 JSON 导入导出，导入按内容哈希自动去重合并。

## Emoji 智能搜索

按默认快捷键 `Ctrl+Alt+E`、点击托盘菜单“Emoji”或运行 `sean-toolbox emoji`（等同 `sean-toolbox show emoji`），在鼠标所在显示器居中唤出无边框置顶彩色 Emoji 浮窗（KDE Plasma Wayland 下通过 KWin 规则自动排除在任务栏和窗口切换器之外）。

### 双层离线智能检索

- **基础词法层（0 ms，内置零依赖）**：覆盖 Unicode 16.0 全量基础 Emoji（默认折叠肤色变体）与精选常用 Unicode 符号/颜文字（如 `→`、`✓`、`⌘`、`¯\_(ツ)_/¯`），支持 CLDR 中英文、全拼/简拼首字母（如 `chigua`、`lmjj`）、中文口语/网络梗别名（如狗头、吃瓜、摸鱼、加班崩溃）、GitHub/Slack `:shortcode:` 与常见 Gitmoji/开发者词（`lgtm`、`bug`、`deploy`、`wip`）、拼写容错与个人高频（frecency）加权。
- **离线语义增强层（按需下载）**：在“设置 → Emoji”可按需下载量化多语言语义模型（`multilingual-e5-small` int8，约 135 MB，纯 Rust `tract-onnx` 推理，默认支持 Hugging Face 与 `hf-mirror.com` 自动回退）。输入时先立刻呈现词法结果，停顿约 150 ms 后在后台运行语义向量检索并通过 RRF 混合重排；空闲达到配置的保活分钟数（默认 5 分钟）后自动卸载释放内存，常驻宿主不加载模型。

### 快捷键与右键操作

| 操作 | 快捷键或鼠标动作 |
| --- | --- |
| 搜索 | 唤出后自动聚焦搜索框；`Ctrl+F` / `Ctrl+K` 重新聚焦并全选 |
| 网格选格 | 空搜索或按 `↓` / `Tab` 进入 9 列网格后用 `↑/↓/←/→`、`Page Up/Down` 移动；继续打字自动回到搜索框 |
| 快速直选前 9 项 | `Ctrl+1`–`Ctrl+9` |
| 切换分类 | 空搜索时 `Alt+←` / `Alt+→` 或点击顶部分类栏 |
| 默认插入/复制 | `Enter` 或左键单击：Windows（Unicode 注入）与 macOS（已授辅助功能时 `Cmd+V`）自动上屏，Linux Wayland 自动回退为复制到剪贴板 |
| 仅复制 | `Shift+Enter` 或 `Ctrl+C` |
| 连续多选不收起 | `Alt+Enter`，或点击搜索栏右侧图钉按钮开启连续模式 |
| 更多操作 | 右键任意条目打开操作条：收藏置顶（`Ctrl+D`）、复制 `:shortcode:`（`Ctrl+Shift+C`）、复制 Unicode 码点（`U+XXXX`）或临时选择 6 种肤色 |
| 打开 Emoji 设置 | `Ctrl+,` 或右上角设置按钮 |
| 收起面板 | `Esc` 或切换到其他窗口 |

### 原生彩色渲染与个人状态隔离

浮窗直接光栅化系统原生彩色 Emoji 字体（Windows `Segoe UI Emoji`、Linux `Noto Color Emoji`、macOS `Apple Color Emoji`）并缓存，不额外增大安装包体积，且显示与粘贴效果一致。高频历史、收藏置顶与自定义别名保存在独立文件 `emoji/state.json`（位于配置目录下），不写入 `config.json`，可在“设置 → Emoji”管理自定义别名或清空历史。

## 开发工具箱

开发工具箱（DevTools）是纯 Rust + Slint 实现的离线高频开发工具独立窗口，默认不绑定全局快捷键（可在“设置 → 开发工具箱”配置全局快捷键），也可随时通过托盘菜单的“开发工具箱”、设置页的“打开开发工具箱”或命令行 `sean-toolbox devtools` 打开。

窗口支持自由缩放，关闭后与管理窗口一样参与空闲释放。按 `Ctrl+K`（macOS `⌘K`）可随时聚焦左侧工具搜索框，支持英文、中文及拼音首字母快速切换；按 `Esc` 先清空搜索词，再按关闭窗口。

内置 13 项常用离线工具：

- **JSON / TOML**：2/4 空格格式化、压缩、键排序、字符串转义/反转义、JSON ↔ TOML 互转。
- **编解码与 URL**：Base64（标准/URL 安全）、URL 百分号编解码与 URL 结构/查询参数拆解、Unicode（`\uXXXX`）、HTML 实体、Hex、Gzip+Base64。
- **哈希与 HMAC**：同时计算 MD5、SHA-1/256/384/512、BLAKE2b-256、CRC32；填写密钥后自动切换为 HMAC 系列并支持大小写切换。
- **JWT 解析**：解码 Header 与 Payload，自动解析 `iss`/`sub`/`aud`/`iat`/`nbf`/`exp` 并提示有效剩余时间或已过期时长。
- **时间戳转换**：显示实时当前 Unix 秒/毫秒，自动识别 Unix 秒/毫秒/微秒/纳秒、ISO-8601、RFC 2822 与常见日期格式。
- **正则测试**：支持 `i`/`m`/`s`/`g` 标志、实时匹配位置与命名/编号捕获组列表及替换预览。
- **文本对比**：左右双栏逐行 Diff，支持忽略空白差异与一键复制 Unified Diff。
- **UUID 与随机**：批量生成 UUID v4/v7、强随机密码（可配置长度与字符集）、Hex Token、URL-safe Token。
- **文本与命名**：实时统计字符/词/行/字节，提供 9 种命名风格一键复制及去空行/去重/排序/反转/行号等行处理。
- **进制转换**：自动识别 `0x`/`0b`/`0o` 或指定 2/8/10/16/36 进制，支持最大 128 位整数互转。
- **IP / 子网计算**：支持 IPv4 与 IPv6 CIDR，输出网络地址、广播地址、掩码、通配符、主机范围、地址数、作用域与二进制表示。
- **颜色转换**：解析 `#HEX`、`rgb()`/`rgba()`、`hsl()`，提供实时色块、白字/黑字 WCAG 对比度评级及 OKLCH 输出。
- **二维码生成**：支持 L/M/Q/H 容错级别，离线渲染预览并支持直接复制 PNG 到剪贴板或保存为 PNG 文件。

开启“剪贴板智能探测”（默认开启）后，打开窗口若检测到剪贴板为 JWT、JSON、Unix 时间戳、颜色、CIDR、带参 URL 或 Base64，会在顶部显示一条推荐横幅，一键填入对应工具执行。

## 命令行

```text
sean-toolbox                              打开主界面（窗口切换页）
sean-toolbox show                         打开主界面（窗口切换页）
sean-toolbox show projects                打开最近项目面板
sean-toolbox show windows                 打开“窗口切换”页
sean-toolbox show settings                打开设置
sean-toolbox show diagnostics             打开运行状态
sean-toolbox show skills                  打开 Skills 管理
sean-toolbox show clipboard               打开跨机剪贴板
sean-toolbox show memos                   打开备忘快贴浮动面板
sean-toolbox show memos-manager           打开主界面的“备忘快贴”管理页
sean-toolbox show devtools                打开开发工具箱独立窗口
sean-toolbox screenshot                   启动交互式截图（等同 show screenshot）
sean-toolbox emoji                        打开 Emoji 智能搜索浮窗（等同 show emoji）
sean-toolbox devtools                     打开开发工具箱独立窗口（等同 show devtools）
sean-toolbox memo                         打开备忘快贴浮动面板
sean-toolbox memo status                  输出备忘快贴与同步状态
sean-toolbox memo sync                    立即执行一次 GitHub 备忘同步
sean-toolbox memo add "文本" [--title T] [--tag TAG]... [--code LANG] [--file PATH] [--image PATH] [--sensitive] [--local] [--pin] [--template]
                                         从参数、文件、图片或标准输入新增备忘
sean-toolbox --background                 启动常驻宿主
sean-toolbox toggle vscode                切换 id 为 vscode 的应用
sean-toolbox launch vscode                仅启动 id 为 vscode 的应用，不切换窗口
sean-toolbox status                       输出 JSON 运行状态
sean-toolbox config                       输出当前配置与修订版本
sean-toolbox config-path                  输出配置文件路径
sean-toolbox skills list                  输出 Skills 状态、仓库及清单
sean-toolbox skills discover              提交仓库发现任务
sean-toolbox skills update                提交全部仓库来源 Skills 更新
sean-toolbox skills daily on              开启每日自动更新
sean-toolbox skills daily off             关闭每日自动更新
sean-toolbox skills deploy symlink        新启用的部署目标使用符号链接
sean-toolbox skills deploy copy           新启用的部署目标使用复制
sean-toolbox clipboard keygen             生成 32 字节跨机剪贴板预共享密钥
sean-toolbox clipboard status             输出跨机剪贴板运行状态
sean-toolbox clipboard clear-cache        清空跨机剪贴板已接收文件缓存
sean-toolbox clipboard pause              手动暂停跨机剪贴板同步
sean-toolbox clipboard resume             撤销手动暂停
sean-toolbox quit                         退出宿主和界面
sean-toolbox --version                    显示版本
sean-toolbox --help                       显示帮助
```

打开界面的命令会按需启动宿主。`status`、`config`、`toggle`、`launch`、`skills`、`clipboard status|clear-cache|pause|resume`、`quit` 需要宿主正在运行；`config-path`、`clipboard keygen`、`--version` 和 `--help` 可直接使用。后台启动日志位于配置目录的 `host.log`。

Skills 命令立即返回是否接受任务，接受不代表更新完成。使用 `sean-toolbox skills status`（等同 `list`）查看 `skills.busy`、`skills.last_error` 和各项结果；更新完成后 `busy` 变为 `false`。

## 常见问题

| 现象 | 检查方法 |
| --- | --- |
| 快捷键没有响应 | 在“运行状态”检查注册结果，调整与系统或其他应用冲突的快捷键 |
| Linux Wayland 快捷键没有响应 | 确认运行状态显示 `Linux / KWin (Wayland)`；需要 KDE Plasma 与会话 D-Bus（最近项目面板的任务栏排除规则还需 `kreadconfig6` 和 `kwriteconfig6`），非 KDE 合成器暂不支持；`F3` 是否与 quake 冲突 |
| 应用可以启动但无法切回窗口 | 核对匹配标识；Windows 检查目标应用的权限，macOS 检查辅助功能授权 |
| macOS 更换安装位置后无法控制窗口 | 在“系统设置 → 隐私与安全性 → 辅助功能”重新授权，再到运行状态页重新检查 |
| Linux 没有托盘图标 | 先确认宿主在运行：`systemctl --user status 'app-sean\x2dtoolbox@autostart.service'`；桌面需提供托盘宿主；托盘使用图标主题名 `sean-toolbox`，按安装步骤安装 `packaging/sean-toolbox.svg` |
| Linux 窗口、任务栏或切换器显示通用图标 | 界面进程的 app id 必须匹配桌面入口名 `sean-toolbox.desktop`；确认安装的是当前构建，并已把 `packaging/sean-toolbox.svg` 放到图标主题目录 |
| Linux 无法选择导入或导出文件 | 安装并启用 XDG Desktop Portal 文件选择后端，或安装 `zenity` |
| 最近项目列表为空 | 先在 VS Code Stable 中打开项目，再刷新；确认使用的是标准用户数据目录 |
| 关闭面板后仍有界面进程 | 检查缓存时间、另一个可见窗口、未保存草稿及尚未完成的操作 |
