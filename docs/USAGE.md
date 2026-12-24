# 使用指南

[返回首页](../README.md)

## 打开工具箱

点击应用图标或左键点击托盘图标，会打开主界面（管理窗口）的「总览」首屏（`Ctrl+1`），展示常驻宿主/跨机协同/Skills 实时状态、常用功能快捷启动、全局快捷键速览与开发工具直达入口。左侧语义分组侧栏可直达最近项目、窗口切换、备忘快贴、Emoji、截图、开发工具箱、技能管理、跨机协同、设置和运行状态；按 `Ctrl+K`（macOS `⌘K`）可随时唤出内置命令面板，用中英文或拼音首字母跳转任意页面、13 项开发工具及常用动作。宿主已在后台运行时，再次点击图标会唤起主界面。

`Ctrl+Alt+Space`、托盘菜单的“最近项目”和 `sean-toolbox show projects` 用于打开独立的最近项目面板。开机启动或 `--background` 仍只启动常驻宿主。

## 最近项目

按 `Ctrl+Alt+Space` 唤出项目面板。每次打开都会刷新历史、清空搜索并聚焦输入框；空搜索按最近访问顺序显示，输入后按项目名和路径模糊匹配。在 KDE Plasma Wayland 下，宿主会安装 KWin 窗口规则（需要 `kreadconfig6` 和 `kwriteconfig6`）将面板排除在任务栏和窗口切换器之外，不会与主窗口一起显示为两个独立任务。

| 操作 | 快捷键或鼠标动作 |
| --- | --- |
| 选择项目 | `↑` / `↓`，或单击；到首尾时停止 |
| 按页移动 | `Page Up` / `Page Down` |
| 打开项目 | `Enter` 或双击；`Ctrl+1`–`Ctrl+9` 直接打开前 9 项 |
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

设置页采用顶部三页签结构（**常规与外观 / 全局快捷键总表 / 配置与备份**），各功能模块的详细选项收敛回各自专属工作空间页，避免多处重复配置：

- **常规与外观**：切换中文或英文、选择跟随系统/霜白浅色/深炭暗色主题、6 套强调色预设（靛蓝 / 电光蓝 / 翡翠绿 / 琥珀橙 / 玫红 / 极简石墨）、舒适/紧凑界面密度、开机启动、空闲释放缓存时间与 VS Code 路径。Linux 下开机启动写入 XDG autostart，并为 systemd 生成的单元添加 `Restart=on-failure`（3 秒），宿主异常退出会自动重启；从托盘或命令行主动退出不会重启。
- **全局快捷键总表**：集中展示、录制并校验全部模块的全局热键（最近项目、截图、Emoji、备忘快贴、开发工具箱、跨机协同锁屏/切机/应急释放），一键定位冲突。
- **配置与备份**：导出与导入 Sean Toolbox JSON 备份，以及从磁盘重载配置。

**混合智能保存与反馈**：语言、主题、强调色、界面密度、开机自启、截图格式、OCR 模型、Emoji 输出/肤色、开发工具自动探测等单点偏好在无未保存草稿时改动即自动提交保存；应用配置、跨机协同网络与拓扑、热键及目录路径等多字段修改仍保留草稿安全，并在底部平滑浮出保存条（`Ctrl+S` 保存 / 放弃）。操作结果由右上角自动消失的悬浮 Toast 提示。窗口较窄（`800×580`）时，侧栏自动折叠为带提示的图标，所有页面保持无溢出。Skills 操作直接提交到宿主，不依赖设置的保存条。

| 管理窗口操作 | 快捷键 |
| --- | --- |
| 打开命令面板（双语 / 拼音搜索跳转） | `Ctrl+K` |
| 搜索当前页面 | `Ctrl+F`；在状态页聚焦诊断详情 |
| 新增应用（窗口切换页） | `Ctrl+N` |
| 保存当前待提交修改 | `Ctrl+S` |
| 总览 / 最近项目 / 窗口切换 | `Ctrl+1` / `Ctrl+2` / `Ctrl+3` |
| 备忘快贴 / Emoji / 截图 | `Ctrl+4` / `Ctrl+5` / `Ctrl+6` |
| 开发工具箱 / 技能管理 / 跨机协同 | `Ctrl+7` / `Ctrl+8` / `Ctrl+9` |
| 系统设置 / 运行状态 | `Ctrl+,` / `Ctrl+0` |

macOS 也支持上述快捷键对应的 `⌘` 组合键；悬停导航项可查看对应快捷键。确认框和 Skills 详情优先接收 `Esc`，先退出当前确认或详情，再处理窗口关闭。

“自动收起后缓存”控制最近项目面板在失焦或打开项目后收起时，界面进程保留多久。默认 `0` 秒，可设为 `1–3600` 秒以加快再次唤起。已有配置沿用保存的数值。

主动点击关闭按钮、选择“关闭界面”或按 `Esc` 关闭最后一个界面时，进程立即退出。另一界面仍可见、存在草稿、文件对话框或操作尚未完成时，会继续保留界面进程。关闭有修改的管理窗口时，会询问是否放弃修改。托盘和全局快捷键由常驻宿主继续处理。

## 跨机协同

工具箱内置跨机协同（`link`）模块，将**鼠键共享（KVM）**与**星型多端剪贴板同步**统一在单一加密体系与配置段中，支持 Linux（Wayland Portal+EIS 主力 / X11 后端）、Windows（用户态零 UAC + 可选提权服务）和 macOS（Quartz）三端全双向协作与多台设备的 5×5 二维屏幕拓扑。

### 角色、端口与密钥

- **控制端（Hub）**：`role=hub`，接管鼠键边缘捕获并作为星型中心管理多台被控设备，默认监听 `0.0.0.0:24802`（剪贴板）与 `0.0.0.0:24803`（鼠键 KVM，`TCP_NODELAY`），可选开启 `24804/udp` 局域网自动发现。双独立 TCP 通道避免大文件传输阻塞鼠标移动。
- **被控端（Client）**：`role=client`，填写控制端的 `hub_address`（IP 或主机名）；若开启局域网自动发现，留空也可在同网段自动发现并跟随 DHCP 变更重连。
- 所有通道共用 32 字节预共享密钥 `link.key`（`Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s` 端到端加密；UDP 发现信标亦经 HMAC-SHA256 认证）。

生成密钥：

```text
sean-toolbox link keygen
```

- Linux：`~/.config/sean-toolbox/link.key`（0600）
- Windows：`%LOCALAPPDATA%\SeanToolbox\link.key`
- macOS：`~/Library/Application Support/SeanToolbox/link.key`
- 密钥不进 `config.json`，跨机传输请用 `scp` 拷贝文件。

### 鼠键共享（KVM）特性

- **物理键码直传（USB HID Usage）**：在控制端采集物理键位，被控端按目标系统扫描码原样注入，中文输入法（fcitx5-rime / Weasel / macOS 输入法）与系统组合键原生可用；支持按设备配置修饰键重映射（如跨 macOS 一键互换 `Ctrl ↔ Cmd`）。
- **二维屏幕网格与多屏边缘**：在「跨机协同」页（`Ctrl+9`）的「拓扑与设备」页签通过 5×5 网格排布设备，相邻边缘自动双向联通（支持 `Hub ↔ Client A ↔ Client B` 直接跨屏）；跨边按共享边比例映射光标位置，可为单台设备限定单块显示器边缘并设置角落死区、切换延迟或双击防误触。连接传输与键鼠手感参数分置在「连接与传输」和「KVM 与安全」页签。
- **安全兜底与零卡键**：离开屏幕、断线、暂停或触发紧急脱困快捷键（默认 `Ctrl+Alt+Shift+Escape`）时自动释放全部已按下的键位与鼠标按钮；支持锁屏到当前机器（默认 `ScrollLock`）、切机快捷键、防休眠与切入唤醒屏幕。
- **Windows 权限模式**：默认纯用户态零 UAC 开箱即用；如需在被控端操作管理员窗口、UAC 弹窗和锁屏，可勾选“Windows 提权服务模式”并在管理员终端运行 `sean-toolbox link service install` 注册 `sean-toolbox-kvm-service.exe`（仅暴露窄范围输入注入管道）。

### 星型多端剪贴板

- 所有已连接且启用剪贴板的设备共享剪贴板（可在拓扑中按设备独立开关 KVM 与剪贴板）。
- **文字、HTML、图片**：复制后经 Hub 实时广播给其余已启用剪贴板的设备；单项上限文字/HTML 16 MiB、图片 64 MiB，敏感标记内容不同步。
- **文件和文件夹**：复制时仅广播清单；任一设备真正粘贴时按需从源设备经 Hub 流式拉取（总上限由 `max_transfer_bytes` 控制，最大 1 GiB），接收缓存位于 `$XDG_CACHE_HOME/sean-toolbox/clipboard` / `%LOCALAPPDATA%\sean-toolbox\clipboard`（超 24 小时或 2 GiB 自动清理）。

### 远程控制让位与手动暂停

`link.suspend` 支持手动暂停（托盘 / 界面 / `sean-toolbox link pause [all|kvm|clipboard]`）以及可选的远控进程自动暂停（默认 `auto=false`，避免与 UU 远程控制端/不兼容剪贴板协议冲突）。

### 配置与命令行

```text
sean-toolbox link keygen [--force]
sean-toolbox link status
sean-toolbox link pause [all|kvm|clipboard]
sean-toolbox link resume [all|kvm|clipboard]
sean-toolbox link switch <device_id|local|next>
sean-toolbox link clear-cache
sean-toolbox link service status|install|uninstall|restart
```

控制端防火墙需放行私网来源的 `24802/tcp`、`24803/tcp`（以及开启自动发现时的 `24804/udp`）。

## 配置文件

日常设置可直接在界面修改。配置文件位置如下，也可运行 `sean-toolbox config-path` 查看。

| 系统 | 路径 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\SeanToolbox\config.json` |
| macOS | `~/Library/Application Support/SeanToolbox/config.json` |
| Linux | `$XDG_CONFIG_HOME/sean-toolbox/config.json`；变量未设置或不是绝对路径时，使用 `~/.config/sean-toolbox/config.json` |

手动修改前先退出工具箱，修改后重新启动。解析失败时会保留文件并报告错误。配置文件上限 1 MiB，最多 100 个应用，每个应用包含 1–8 个启动候选。

### 分组结构

配置按所属模块分组，当前使用 schema 版本 `2`（已移除早期 schema v1 扁平配置与 WinGuake INI 导入路径）：

```json
{
  "schema_version": 2,
  "general": {
    "language": "zh-CN",
    "theme": "system",
    "accent": "indigo",
    "density": "comfortable",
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
  "link": {
    "enabled": false,
    "device_id": "",
    "device_name": "",
    "role": "hub",
    "listen_host": "0.0.0.0",
    "clipboard_port": 24802,
    "kvm_port": 24803,
    "hub_address": "",
    "discovery": {
      "enabled": true,
      "port": 24804
    },
    "clipboard": {
      "enabled": true,
      "max_transfer_bytes": 1073741824
    },
    "kvm": {
      "enabled": true,
      "prevent_sleep": true,
      "wake_on_enter": true,
      "switch_delay_ms": 0,
      "double_tap_ms": 0,
      "corner_dead_zone_px": 16,
      "windows_elevated_service": false,
      "hotkeys": {
        "lock_to_screen": "ScrollLock",
        "cycle_screen": "",
        "emergency_release": "Ctrl+Alt+Shift+Escape"
      }
    },
    "suspend": {
      "auto": false,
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
    },
    "topology": {
      "hub_cell": { "x": 2, "y": 2 },
      "peers": []
    }
  },
  "screenshot": {
    "enabled": true,
    "hotkey": "Ctrl+Alt+A",
    "quick_save_dir": null,
    "quick_save_format": "png",
    "ocr_model": "ppocrv6-medium",
    "ocr_doc_orientation": false,
    "ocr_textline_orientation": false,
    "ocr_system_language": null,
    "ocr_mirror": null
  },
  "emoji": {
    "enabled": true,
    "hotkey": "Ctrl+Alt+E",
    "output_mode": "auto_paste",
    "skin_tone": "default",
    "semantic_model": "arctic-embed-m-v2",
    "semantic_mirror": null,
    "semantic_idle_minutes": 5
  },
  "memos": {
    "enabled": true,
    "hotkey": "",
    "data_dir": null,
    "sync_repo_url": null,
    "sync_branch": "main",
    "sync_interval_minutes": 10
  },
  "devtools": {
    "enabled": true,
    "hotkey": "",
    "auto_detect_clipboard": true,
    "auto_paste_on_tool_hotkey": true,
    "tool_hotkeys": {}
  }
}
```

| 分组 | 字段 | 含义与默认值 |
| --- | --- | --- |
| `general` | `language` | `"zh-CN"` 或 `"en"`，默认 `"zh-CN"` |
| `general` | `theme` | `"system"`、`"light"` 或 `"dark"`，默认 `"system"` |
| `general` | `accent` | 强调色预设：`"indigo"`（默认）/ `"blue"` / `"emerald"` / `"amber"` / `"rose"` / `"monochrome"` |
| `general` | `density` | 界面密度：`"comfortable"`（默认）或 `"compact"` |
| `general` | `autostart` | 开机启动，默认 `false` |
| `projects` | `enabled` | 最近项目开关，默认 `true` |
| `projects` | `hotkey` | 项目面板快捷键，默认 `"Ctrl+Alt+Space"` |
| `projects` | `vscode_path` | VS Code 可执行文件路径，默认 `null`，由程序查找 |
| `windows` | `enabled` | 应用快捷键开关，默认 `true` |
| `windows` | `profiles` | 应用配置数组，最多 100 项 |
| `ui` | `idle_seconds` | 自动收起后的界面缓存秒数，默认 `0`，范围 `0–3600` |
| `link` | `enabled` / `role` | 跨机协同总开关（默认 `false`）与角色（`"hub"` 或 `"client"`） |
| `link` | `device_id` / `device_name` | 本机唯一标识与显示名称 |
| `link` | `listen_host` / `clipboard_port` / `kvm_port` / `hub_address` | Hub 监听地址与双独立 TCP 端口（默认 `0.0.0.0`、`24802`、`24803`）及 Client 连接地址 |
| `link` | `discovery` | 局域网自动发现（`enabled` 默认 `true`，`port` 默认 `24804`） |
| `link` | `clipboard` | 星型剪贴板开关（默认 `true`）与单次文件传输上限 `max_transfer_bytes`（默认/上限 1 GiB） |
| `link` | `kvm` | 鼠键共享开关、防休眠、切入唤醒、切换延迟/双击/角落死区、Windows 提权服务开关与热键（`ScrollLock`、`Ctrl+Alt+Shift+Escape`） |
| `link` | `suspend` | 远程控制时自动让位配置（`auto` 默认 `false`、`processes`、`uu_child`、`recover_delay_seconds`） |
| `link` | `topology` | 5×5 二维屏幕拓扑（`hub_cell` 及 `peers` 列表，含设备格位、单屏边缘、切机热键与修饰键映射） |
| `screenshot` | `enabled` / `hotkey` | 截图开关（默认 `true`）与全局快捷键（默认 `"Ctrl+Alt+A"`） |
| `screenshot` | `quick_save_dir` / `quick_save_format` | 快速保存目录（默认 `null`，回退系统图片目录）与格式（`"png"` / `"jpeg"`） |
| `screenshot` | `ocr_model` / `ocr_doc_orientation` / `ocr_textline_orientation` / `ocr_system_language` / `ocr_mirror` | 默认 OCR 模型（默认 `"ppocrv6-medium"`，可选 `ppocrv6-small`/`ppocrv6-tiny`/`ppocrv5-mobile`/`ppocrv5-server`/`system-native`）、方向纠偏开关、Windows 系统 OCR 语言与镜像 |
| `emoji` | `enabled` / `hotkey` | Emoji 智能搜索开关（默认 `true`）与全局快捷键（默认 `"Ctrl+Alt+E"`） |
| `emoji` | `output_mode` / `skin_tone` | 默认输出行为（`"auto_paste"` / `"copy_only"`）与默认肤色（`"default"` 等 6 档） |
| `emoji` | `semantic_model` / `semantic_mirror` / `semantic_idle_minutes` | 离线语义模型（默认 `"arctic-embed-m-v2"`，可选 `"bge-m3"` / `"multilingual-e5-small"`）、下载镜像与空闲保活分钟数（默认 `5`，范围 `0–120`） |
| `memos` | `enabled` / `hotkey` / `data_dir` | 备忘快贴开关（默认 `true`）、全局快捷键（默认 `""`）与自定义数据目录（默认 `null`） |
| `memos` | `sync_repo_url` / `sync_branch` / `sync_interval_minutes` | GitHub 私有仓库同步地址、分支（默认 `"main"`）与定时拉取间隔（默认 `10` 分钟，`0` 关闭） |
| `devtools` | `enabled` / `hotkey` | 开发工具箱开关（默认 `true`）与主窗口全局快捷键（默认 `""`） |
| `devtools` | `auto_detect_clipboard` / `auto_paste_on_tool_hotkey` / `tool_hotkeys` | 剪贴板智能探测（默认 `true`）、按单项工具热键自动粘贴（默认 `true`）及 13 项工具的独立热键映射表 |

未知字段会被拒绝；手写配置时请保留 `schema_version`。跨机密钥保存在独立的 `link.key`，Skills、Emoji 个人历史与备忘数据分别独立存放，不写入此文件。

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

设置页可导出当前已保存的 JSON 配置，也可导入 Sean Toolbox JSON 备份文件。选择文件后先预览，检查应用列表、快捷键与设置摘要，再应用。

- **合并**：按 `id` 更新同名应用并追加新应用，`id` 比较不区分大小写；通用设置保持当前值。
- **全部替换**：采用备份文件中的应用列表和全部配置项。

保存时校验配置与快捷键冲突，通过后原子写入文件并应用。

## 截图、离线识别与贴图

按默认快捷键 `Ctrl+Alt+A`、点击托盘菜单“截图”或运行 `sean-toolbox screenshot` 启动交互式截图。工具箱在实时桌面上直接叠加半透明选区层，**不冻结屏幕**，视频、动画和光标保持正常流畅；确认复制、保存、贴图、识别或取色时再瞬时隐藏选区层并捕获当前帧像素。Windows 覆盖全部虚拟桌面显示器；Linux KDE Wayland 通过 `org.kde.KWin.ScreenShot2`（需桌面入口声明受限接口，否则自动回退至 `spectacle -f -b -n`）按需截帧，并借助 KWin 脚本获取顶层窗口几何及覆盖层/贴图置顶规则。

### 智能选区、微调与标注

- **智能选区与微调**：悬停时自动吸附可见顶层窗口，单击即可锁定区域，也可自由拖拽框选并用 8 个带方向光标的控点微调；支持方向键 `↑/↓/←/→` 逐像素微调选区位置、`Shift + 方向键` 逐像素调整宽高。
- **取色**：悬停或调整选区期间按 `C` 直接采样光标下的实时像素并复制 `#RRGGBB` 色值。
- **暗色毛玻璃工具栏与画布内零延迟提示**：选中区域后在选区边缘弹出图标工具栏（鼠标悬停任意图标——含颜色、线宽与禁用态撤销/重做——即在画布内零延迟弹出文字与快捷键气泡，自动避让样式子条与屏幕边缘；右侧绿色对勾为“复制并完成”），支持矩形、椭圆、箭头、自由画笔、半透明荧光笔、文字（暗色毛玻璃原生输入法编辑框）、马赛克/高斯模糊以及自动递增序号（`1·2·3`）。已绘制对象可切回“移动”模式选中、拖动、改色或按 `Delete` / `Backspace` 删除，支持 `Ctrl+Z` / `Ctrl+Y` 撤销重做。
- **快捷操作**：双击选区 / `Enter` / `Ctrl+C` 复制到剪贴板并退出（开启跨机剪贴板时自动同步到对端）；`Ctrl+S` 另存为；`Ctrl+Shift+S` 按时间戳快速保存到预设目录（默认系统 `Pictures/Screenshots`）；右键两段退出（有选区先取消选区，无选区退出），`Esc` 随时退出。

### 离线 OCR 与二维码识别

在截图工具栏点击识别图标或按 `O`，截图覆盖层立即退出，并在独立的置顶可拖动结果窗口中显示识别内容（不影响继续操作其他软件）：

- **二维码**：立即离线解析选区内的二维码，支持一键复制或直接打开链接。
- **多模型离线 OCR**：主程序不包含模型权重，支持按需下载并本地共存多个离线模型包（默认 **PP-OCRv6 Medium** 约 139 MB 追求最高精度；另可选 **PP-OCRv6 Small** 约 31 MB、**PP-OCRv6 Tiny** 约 6.3 MB、**PP-OCRv5 Mobile** 约 21 MB、**PP-OCRv5 Server** 约 173 MB），以及 **系统原生 OCR**（Windows WinRT / macOS Vision，免下载零体积；Linux 不可用并自动回退至 PP-OCRv6 Medium）。PaddleOCR 模型还可独立开启“页面方向纠偏（0°/90°/180°/270°）”与“文本行上下纠偏（0°/180°）”共享附加包。默认从 Hugging Face 下载并自动回退至 `hf-mirror.com`，可在主界面「截图」专属页配置默认模型、自定义镜像、Windows 系统 OCR 语言覆盖，或按包单独下载与删除。OCR 结果弹窗顶部支持临时切换模型并立即重新识别（不改动默认配置），贴图窗口按 `O` 同样复用该弹窗。识别结果按自然阅读顺序排版，支持局部选中复制或一键复制全部文本。

### 贴图置顶

在截图工具栏点击“贴图”或按 `P`，会将当前选区（含已绘制标注）钉在屏幕最前，支持同时保留多个贴图窗口：

- 左键拖拽移动窗口；滚轮缩放（25%–400%）；`Ctrl + 滚轮` 调整透明度（25%–100%）。
- 双击或 `Esc` 关闭贴图；`Ctrl+C` 复制、`Ctrl+S` 另存为、`O` 离线识别文字/二维码、`0` 还原 100%。
- 右键菜单提供复制、另存为、识别、还原尺寸、透明度预设与关闭。
- 截图工具栏（快捷键 `M`）与贴图右键菜单均支持“存入备忘快贴”，将当前图像直接收藏为图片备忘。

## 备忘快贴

在主界面「备忘快贴 → 同步与设置」页签（或「设置 → 全局快捷键总表」）录制全局快捷键（默认留空，不抢占系统热键），也可以从托盘菜单点击“备忘快贴”或运行 `sean-toolbox memo` 唤出透明圆角浮窗；主界面「备忘快贴」页签用于大屏整理、回收站恢复、导入导出（收纳于顶栏 `···` 菜单）与同步管理；预览区次级复制动作（终端粘贴、追加复制、单行、代码块、原始模板、删除）统一收纳于预览顶栏 `···` 溢出菜单。

### 面板操作与快捷键

- **检索与筛选**：支持按备注标题、正文、`#标签` 以及中文全拼/首字母搜索，按类型（全部/文本/代码/图片）与标签快速筛选；默认按置顶优先 + 使用频次/最近使用（Frecency）排序。
- **一键快贴**：`Enter` 或双击条目写入剪贴板、收起面板并自动模拟粘贴（Windows `SendInput`、macOS `CGEvent`、Linux X11 `XTest`；Linux Wayland 通过 XDG `RemoteDesktop` Portal 持久授权模拟 `Ctrl+V`，未授权时自动降级为仅复制）；`Shift+Enter` 模拟 `Ctrl+Shift+V`（适合终端）；`Ctrl+C` 仅复制不粘贴；`Alt+1`–`Alt+9` 直接快贴前 9 条。
- **剪贴板直录**：剪贴板中有尚未收录的新文本或图片时，面板顶部显示轻提示条，支持一键“直接记录（`Ctrl+D`）”或“编辑后保存”；在搜索框中按 `Ctrl+V` 遇到剪贴板图片时自动进入新建图片备忘；`Ctrl+N` 新建、`Ctrl+E` 编辑、`Ctrl+P` 置顶、`Esc` 分级返回（退出编辑 → 清空搜索 → 隐藏面板）。
- **隐私、模板与防误删**：
  - 标记“敏感”的条目在列表与预览中默认打码（`••••`），点击“显示明文”才可见；标记“敏感”或“仅本机”的条目快贴时自动跳过跨机剪贴板广播。
  - 按条目开启“模板变量”后，粘贴/复制时自动展开 `{{date}}`、`{{time}}`、`{{datetime}}`、`{{clipboard}}`。
  - 限制单条文本 ≤ 512 KiB、单张图片 ≤ 20 MiB；删除进入回收站并弹出短时撤销条，主窗口可恢复或彻底清除。

### GitHub 私有仓库同步与备份

在主界面「备忘快贴 → 同步与设置」页签填写 GitHub **私有仓库**地址（SSH 或已配置系统凭证的 HTTPS，复用本机 `git` CLI，不在配置中保存 PAT）和分支名（默认 `main`）：

- 同步树采用一文件一条目（`items/<uuid>.json`）+ 内容寻址图片（`images/<sha256>.png`）；本机使用频次（`usage.json`）与标记为“仅本机（`local_only`）”的条目保存在独立本地目录，绝不推送到仓库。
- 宿主启动拉取一次、运行中默认每 10 分钟定时拉取（设为 `0` 关闭定时），本地增删改防抖 5 秒自动提交并推送；离线时不影响本地使用。
- 两台设备离线改了同一条备忘时，程序自动按较新 `updated_at` 保留原 ID，较旧版本另存为带 `#冲突副本` 标签的新条目，永不遗留 Git 冲突标记。
- 主窗口同时提供自有格式 ZIP（含图片）和 JSON 导入导出，导入按内容哈希自动去重合并。

## Emoji 智能搜索

按默认快捷键 `Ctrl+Alt+E`、点击托盘菜单“Emoji”或运行 `sean-toolbox emoji`（等同 `sean-toolbox show emoji`），在鼠标所在显示器居中唤出无边框置顶彩色 Emoji 浮窗（KDE Plasma Wayland 下通过 KWin 规则自动排除在任务栏和窗口切换器之外）。

### 双层离线智能检索

- **基础词法层（0 ms，内置零依赖）**：覆盖 Unicode 16.0 全量基础 Emoji（默认折叠肤色变体）与精选常用 Unicode 符号/颜文字（如 `→`、`✓`、`⌘`、`¯\_(ツ)_/¯`），支持 CLDR 中英文、全拼/简拼首字母（如 `chigua`、`lmjj`）、中文口语/网络梗别名（如狗头、吃瓜、摸鱼、加班崩溃）、GitHub/Slack `:shortcode:` 与常见 Gitmoji/开发者词（`lgtm`、`bug`、`deploy`、`wip`）、拼写容错与个人高频（frecency）加权。
- **离线语义增强层（按需下载、多模型共存）**：在“Emoji → 语义模型”可按需选择并下载量化多语言语义模型（纯 Rust `tract-onnx` 推理，默认支持 Hugging Face 与 `hf-mirror.com` 自动回退，各模型可独立下载/删除共存）：
  - **Arctic Embed M v2.0（推荐默认）**：`Snowflake/snowflake-arctic-embed-m-v2.0` int8，约 313 MB，Apache-2.0，中英检索精度与响应速度均衡（约 87 ms/次）；
  - **BGE-M3（最高精度）**：`onnx-community/bge-m3-ONNX` int8，约 558 MB，MIT，中文口语、成语与隐晦意图理解最强（约 156 ms/次）；
  - **Multilingual E5 Small（轻量极速）**：`Xenova/multilingual-e5-small` int8，约 129 MB，MIT，体积最小、推理最快（约 25 ms/次）。
  输入时先立刻呈现词法结果（含无空格中文短句词项命中）；对自然语言查询停顿约 150 ms 后在后台运行语义向量检索，经每查询 z-score 置信度过滤与 RRF 混合重排（`:shortcode:`、单字符和已命中的纯拼音查询自动跳过语义噪音）；空闲达到配置的保活分钟数（默认 5 分钟）后自动卸载释放内存，常驻宿主不加载模型。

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
| 更多操作 | 右键任意条目在目标格子就近弹出浮层菜单：收藏置顶（`Ctrl+D`）、复制 `:shortcode:`（`Ctrl+Shift+C`）、复制 Unicode 码点（`U+XXXX`）或临时选择 6 种肤色 |
| 打开 Emoji 设置 | `Ctrl+,` 或右上角设置按钮（直达主界面 Emoji 专属页） |
| 收起面板 | `Esc` 或切换到其他窗口 |

### 原生彩色渲染与个人状态隔离

浮窗直接光栅化系统原生彩色 Emoji 字体（Windows `Segoe UI Emoji`、Linux `Noto Color Emoji`、macOS `Apple Color Emoji`）并缓存，不额外增大安装包体积，且显示与粘贴效果一致。高频历史、收藏置顶与自定义别名保存在独立文件 `emoji/state.json`（位于配置目录下），不写入 `config.json`，可在主界面「Emoji」专属页管理自定义别名或清空历史。

## 开发工具箱

开发工具箱（DevTools）是纯 Rust + Slint 实现的离线高频开发工具独立窗口（保留系统原生标题栏），默认不绑定全局快捷键（可在主界面「开发工具箱 → 设置」页签或「设置 → 全局快捷键总表」配置），也可随时通过托盘菜单、主界面「开发工具箱」页的 13 项直达卡片、`Ctrl+K` 命令面板或命令行 `sean-toolbox devtools` 打开。

窗口支持自由缩放，关闭后与管理窗口一样参与空闲释放。左侧采用 4 大语义分组与独立图标导航，按 `Ctrl+K`（macOS `⌘K`）可随时聚焦工具搜索框，支持英文、中文及拼音首字母快速切换；JSON 与文本行处理的次级转换动作收纳于 `···` 菜单，输入输出区采用带快捷操作的等宽代码面板；按 `Esc` 依次关闭菜单、清空搜索词、关闭窗口。

内置 13 项常用离线工具：

- **JSON / TOML**：2/4 空格格式化、压缩、键排序、字符串转义/反转义、JSON ↔ TOML 互转；输入有效 JSON 时实时格式化，输出区支持语法高亮、行号、对象/数组/TOML 节的逐级折叠与一键折叠/展开（折叠后点击整行可直接复制整块子树）、以及一键切换纯文本框选。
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

### 单项工具全局快捷键与自动粘贴

在主界面「开发工具箱 → 快捷键与探测」页签（也可从「设置 → 全局快捷键总表」一键跳转）中，除了为整个开发工具箱窗口设置全局热键外，还可以为 13 项工具中的任意一项单独绑定全局快捷键（例如为 `JSON / TOML` 绑定 `Ctrl+Alt+J`），并与其它模块、应用和工具热键做双向冲突校验。

默认开启“按单项工具快捷键时自动粘贴剪贴板”：复制一段 JSON（或 JWT、时间戳、URL、颜色、CIDR、待哈希文本等）后，直接按下对应工具的全局快捷键，工具箱会自动展开/聚焦该工具、粘贴剪贴板文本并立即格式化或求值；若剪贴板为空或非文本，则仅展开该工具而保留现有输入。关闭“启用开发工具箱快捷键”会同时释放主窗口和全部单项工具快捷键。

命令行同样支持直达单项工具：`sean-toolbox devtools json`（遵循自动粘贴设置）、`sean-toolbox devtools json --paste`（强制粘贴）或 `sean-toolbox devtools json --no-paste`（仅打开不粘贴）。

## 命令行

```text
sean-toolbox                              打开主界面（总览页）
sean-toolbox show                         打开主界面（总览页）
sean-toolbox show overview                打开“总览”页
sean-toolbox show projects                打开最近项目面板
sean-toolbox show windows                 打开“窗口切换”页
sean-toolbox show settings                打开设置
sean-toolbox show diagnostics             打开运行状态
sean-toolbox show skills                  打开 Skills 管理
sean-toolbox show link                    打开“跨机协同”页
sean-toolbox show memos                   打开备忘快贴浮动面板
sean-toolbox show memos-manager           打开主界面的“备忘快贴”管理页
sean-toolbox show devtools                打开开发工具箱独立窗口
sean-toolbox show devtools-<tool>         直达指定开发工具（如 devtools-json）
sean-toolbox screenshot                   启动交互式截图（等同 show screenshot）
sean-toolbox emoji                        打开 Emoji 智能搜索浮窗（等同 show emoji）
sean-toolbox devtools [tool] [--paste|--no-paste]
                                         打开开发工具箱独立窗口或直达单项工具并可选自动粘贴剪贴板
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
sean-toolbox link keygen [--force]        生成 32 字节跨机协同预共享密钥（link.key）
sean-toolbox link status                  输出跨机协同（KVM 与多端剪贴板）状态
sean-toolbox link clear-cache             清空跨机剪贴板已接收文件缓存
sean-toolbox link pause [all|kvm|clipboard]    手动暂停跨机协同
sean-toolbox link resume [all|kvm|clipboard]   恢复跨机协同
sean-toolbox link switch <device|local|next>   切换当前 KVM 焦点设备
sean-toolbox link service status|install|uninstall|restart  管理 Windows 可选提权服务
sean-toolbox quit                         退出宿主和界面
sean-toolbox --version                    显示版本
sean-toolbox --help                       显示帮助
```

打开界面的命令会按需启动宿主。`status`、`config`、`toggle`、`launch`、`skills`、`link status|clear-cache|pause|resume|switch|service`、`quit` 需要宿主正在运行；`config-path`、`link keygen`、`--version` 和 `--help` 可直接使用。后台启动日志位于配置目录的 `host.log`。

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
