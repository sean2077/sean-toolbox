#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod auto_paste;
mod autostart;
#[cfg(any(windows, test))]
mod focus_watch;
mod hotkeys;
mod link_worker;
mod memos_worker;
mod runtime;
mod shortcut_capture;
mod skills_worker;
mod ui_process;
#[cfg(target_os = "linux")]
mod wayland;

use std::{
    fs::{self, OpenOptions},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use toolbox_core::{
    HostCommand, LinkCommand, LinkServiceAction, LinkTarget, MemoCommand, MemoDraft, MemoKind,
    Response, UiPage,
    skills::SkillsCommand,
    storage::{ConfigStore, default_config_path},
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    #[cfg_attr(debug_assertions, allow(unused_variables))]
    let console_attached = if !args.is_empty() && args[0] != "--background" {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
    } else {
        false
    };
    #[cfg(not(windows))]
    let _console_attached = false;

    if let Err(error) = start(&args) {
        eprintln!("Sean Toolbox: {error}");
        #[cfg(all(windows, not(debug_assertions)))]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
            if should_show_error_dialog(&args, console_attached) {
                let text: Vec<u16> = error.encode_utf16().chain(Some(0)).collect();
                let title: Vec<u16> = "Sean Toolbox".encode_utf16().chain(Some(0)).collect();
                unsafe {
                    MessageBoxW(
                        std::ptr::null_mut(),
                        text.as_ptr(),
                        title.as_ptr(),
                        MB_ICONERROR,
                    );
                }
            }
        }
        std::process::exit(1);
    }
}

#[cfg(any(all(windows, not(debug_assertions)), test))]
fn should_show_error_dialog(args: &[String], console_attached: bool) -> bool {
    !console_attached && (args.is_empty() || args.first().map(String::as_str) == Some("show"))
}

fn start(args: &[String]) -> Result<(), String> {
    let command = match args.first().map(String::as_str) {
        Some("--help" | "-h" | "help") => {
            println!(
                "Sean Toolbox — 个人工具箱\n\nsean-toolbox                              打开主界面（窗口切换页）\nsean-toolbox show [projects|windows|settings|diagnostics|skills|link|screenshot|emoji|memos|memos-manager|devtools|devtools-<tool>]\n                                         默认打开主界面（窗口切换页）\nsean-toolbox screenshot                   启动交互式截图\nsean-toolbox emoji                        打开 Emoji 智能搜索浮窗\nsean-toolbox devtools [tool] [--paste|--no-paste]\n                                         打开开发工具箱独立窗口或直达单项工具（如 json、jwt）\nsean-toolbox memo [status|sync|add [text] [--title T] [--tag TAG]... [--code LANG] [--file PATH] [--image PATH] [--sensitive] [--local] [--pin] [--template]]\n                                         管理备忘快贴与同步\nsean-toolbox --background                 常驻托盘，不打开界面\nsean-toolbox toggle <profile-id>           切换应用窗口\nsean-toolbox launch <profile-id>           仅启动应用，不切换窗口\nsean-toolbox status                       输出 JSON 诊断\nsean-toolbox config                       输出当前配置与版本\nsean-toolbox config-path                  输出配置路径\nsean-toolbox skills [list|status|update|discover]\nsean-toolbox skills daily on|off           每日自动更新 Skills\nsean-toolbox skills deploy symlink|copy     设置默认部署方式\nsean-toolbox link status|keygen [--force]|pause [all|kvm|clipboard]|resume [all|kvm|clipboard]|switch <device|local|next>|clear-cache|service <status|install|uninstall|restart>\n                                         管理跨机协同（鼠键共享与多端剪贴板）\nsean-toolbox quit                         退出宿主与界面\nsean-toolbox --version\n\n首次默认热键：Ctrl+Alt+Space（最近项目）、Ctrl+Alt+A（截图）、Ctrl+Alt+E（Emoji）；VS Code F4、Chrome F5。WezTerm 默认不绑键，由 quake 下拉或托盘切换。\n配置可在界面修改。两份可执行文件必须保留在同一目录。"
            );
            return Ok(());
        }
        Some("--version" | "-V") => {
            println!("Sean Toolbox {}", env!("SEAN_TOOLBOX_VERSION"));
            return Ok(());
        }
        Some("config-path") => {
            println!("{}", default_config_path()?.display());
            return Ok(());
        }
        Some("--background") if args.len() == 1 => return run_host(),
        None => HostCommand::Show(UiPage::Overview),
        Some("show") if args.len() <= 2 => parse_show_command(args.get(1).map(String::as_str))?,
        Some("screenshot") if args.len() == 1 => HostCommand::Show(UiPage::Screenshot),
        Some("emoji") if args.len() == 1 => HostCommand::Show(UiPage::Emoji),
        Some("devtools") => parse_devtools_command(&args[1..])?,
        Some("memo") => parse_memo_command(&args[1..])?,
        Some("toggle") if args.len() == 2 => HostCommand::Toggle {
            id: args[1].clone(),
        },
        Some("launch") if args.len() == 2 => HostCommand::Launch {
            id: args[1].clone(),
        },
        Some("status") if args.len() == 1 => HostCommand::Status,
        Some("config") if args.len() == 1 => HostCommand::GetConfig,
        Some("skills") if args.len() <= 3 => parse_skills_command(&args[1..])?,
        Some("link") => match parse_link_command(&args[1..])? {
            Some(cmd) => cmd,
            None => return Ok(()),
        },
        Some("quit") if args.len() == 1 => HostCommand::Quit,
        _ => return Err("Unknown arguments. Run sean-toolbox --help".into()),
    };
    let is_show_command = matches!(
        command,
        HostCommand::Show(_) | HostCommand::ShowDevToolsTool { .. }
    );
    #[cfg(windows)]
    let initial = if is_show_command {
        // Best-effort foreground grant before asking a running host to present the UI.
        // If Ping already sees the endpoint is absent, jump straight to launch_host()
        // instead of paying a second connect timeout.
        match ping_host() {
            Ok(response) => {
                allow_host_foreground(&response);
                toolbox_ipc::call_result(command.clone())
            }
            Err(error) if error.is_unavailable() => Err(error),
            Err(_) => toolbox_ipc::call_result(command.clone()),
        }
    } else {
        toolbox_ipc::call_result(command.clone())
    };
    #[cfg(not(windows))]
    let initial = toolbox_ipc::call_result(command.clone());

    match initial {
        Ok(response) => {
            #[cfg(windows)]
            allow_host_foreground(&response);
            print_response(response)
        }
        Err(error) if is_show_command && error.is_unavailable() => {
            launch_host()?;
            let started = Instant::now();
            loop {
                if quick_ping() {
                    return print_response(toolbox_ipc::call(command.clone())?);
                }
                if started.elapsed() >= Duration::from_secs(10) {
                    return Err(format!(
                        "宿主启动失败 / Host failed to start; inspect {}",
                        default_config_path()?.with_file_name("host.log").display()
                    ));
                }
                thread::sleep(Duration::from_millis(80));
            }
        }
        Err(error) => Err(format!(
            "宿主未运行或无法连接，请先启动 Sean Toolbox / Host unavailable: {error}"
        )),
    }
}

#[cfg(windows)]
fn allow_host_foreground(response: &Response) {
    if response.ok
        && let Some(status) = &response.status
    {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                status.process_id,
            );
        }
    }
}

fn generate_link_key(force: bool) -> Result<(), String> {
    let path = default_config_path()?.with_file_name("link.key");
    let key = toolbox_link_net::generate_key();
    if force {
        toolbox_link_net::write_key_force(&path, &key).map_err(|error| error.to_string())?;
    } else {
        toolbox_link_net::write_key(&path, &key).map_err(|error| error.to_string())?;
    }
    println!("{}", path.display());
    Ok(())
}

fn parse_link_target(raw: Option<&String>) -> Result<LinkTarget, String> {
    match raw.map(String::as_str) {
        None | Some("all") => Ok(LinkTarget::All),
        Some("kvm") => Ok(LinkTarget::Kvm),
        Some("clipboard") => Ok(LinkTarget::Clipboard),
        Some(other) => Err(format!(
            "Unknown link target '{other}' (expected all|kvm|clipboard)"
        )),
    }
}

fn parse_link_command(args: &[String]) -> Result<Option<HostCommand>, String> {
    match args.first().map(String::as_str) {
        None | Some("status") if args.len() <= 1 => {
            Ok(Some(HostCommand::Link(LinkCommand::Status)))
        }
        Some("clear-cache") if args.len() == 1 => {
            Ok(Some(HostCommand::Link(LinkCommand::ClearCache)))
        }
        Some("pause") if args.len() <= 2 => {
            let target = parse_link_target(args.get(1))?;
            Ok(Some(HostCommand::Link(LinkCommand::Pause(target))))
        }
        Some("resume") if args.len() <= 2 => {
            let target = parse_link_target(args.get(1))?;
            Ok(Some(HostCommand::Link(LinkCommand::Resume(target))))
        }
        Some("switch") if args.len() == 2 => Ok(Some(HostCommand::Link(LinkCommand::Switch {
            target: args[1].clone(),
        }))),
        Some("keygen") if args.len() <= 2 => {
            let force = match args.get(1).map(String::as_str) {
                None => false,
                Some("--force") => true,
                Some(other) => return Err(format!("Unknown keygen flag: {other}")),
            };
            generate_link_key(force)?;
            Ok(None)
        }
        Some("service") if args.len() == 2 => {
            let action = match args[1].as_str() {
                "status" => LinkServiceAction::Status,
                "install" => LinkServiceAction::Install,
                "uninstall" => LinkServiceAction::Uninstall,
                "restart" => LinkServiceAction::Restart,
                other => {
                    return Err(format!(
                        "Unknown service action '{other}' (expected status|install|uninstall|restart)"
                    ));
                }
            };
            Ok(Some(HostCommand::Link(LinkCommand::Service(action))))
        }
        _ => Err(
            "Usage: sean-toolbox link status|keygen [--force]|pause [all|kvm|clipboard]|resume [all|kvm|clipboard]|switch <device|local|next>|clear-cache|service <status|install|uninstall|restart>"
                .into(),
        ),
    }
}

fn parse_show_command(target: Option<&str>) -> Result<HostCommand, String> {
    let target = target.unwrap_or("windows");
    if let Some(tool) = target.strip_prefix("devtools-") {
        let canonical = toolbox_core::canonical_devtools_tool_id(tool)
            .ok_or_else(|| format!("Unknown DevTools tool: {tool}"))?;
        return Ok(HostCommand::ShowDevToolsTool {
            tool: canonical.to_owned(),
            paste_clipboard: None,
        });
    }
    Ok(HostCommand::Show(parse_page(target)?))
}

fn parse_devtools_command(args: &[String]) -> Result<HostCommand, String> {
    match args {
        [] => Ok(HostCommand::Show(UiPage::DevTools)),
        [tool] => {
            let canonical = toolbox_core::canonical_devtools_tool_id(tool)
                .ok_or_else(|| format!("Unknown DevTools tool: {tool}"))?;
            Ok(HostCommand::ShowDevToolsTool {
                tool: canonical.to_owned(),
                paste_clipboard: None,
            })
        }
        [tool, flag] => {
            let canonical = toolbox_core::canonical_devtools_tool_id(tool)
                .ok_or_else(|| format!("Unknown DevTools tool: {tool}"))?;
            let paste_clipboard = match flag.as_str() {
                "--paste" | "--paste-clipboard" => Some(true),
                "--no-paste" => Some(false),
                other => {
                    return Err(format!(
                        "Unknown devtools flag '{other}' (expected --paste or --no-paste)"
                    ));
                }
            };
            Ok(HostCommand::ShowDevToolsTool {
                tool: canonical.to_owned(),
                paste_clipboard,
            })
        }
        _ => Err("Usage: sean-toolbox devtools [tool] [--paste|--no-paste]".into()),
    }
}

fn parse_page(page: &str) -> Result<UiPage, String> {
    match page {
        "overview" => Ok(UiPage::Overview),
        "projects" => Ok(UiPage::Projects),
        "windows" => Ok(UiPage::Windows),
        "settings" => Ok(UiPage::Settings),
        "diagnostics" => Ok(UiPage::Diagnostics),
        "skills" => Ok(UiPage::Skills),
        "link" => Ok(UiPage::Link),
        "screenshot" => Ok(UiPage::Screenshot),
        "emoji" => Ok(UiPage::Emoji),
        "memos" => Ok(UiPage::Memos),
        "memos-manager" => Ok(UiPage::MemosManager),
        "devtools" => Ok(UiPage::DevTools),
        _ => Err(format!("Unknown page: {page}")),
    }
}

fn parse_skills_command(args: &[String]) -> Result<HostCommand, String> {
    match args.first().map(String::as_str) {
        None | Some("list" | "status") if args.len() <= 1 => Ok(HostCommand::GetSkills),
        Some("update") if args.len() == 1 => Ok(HostCommand::Skills(SkillsCommand::Update {
            skill_id: None,
        })),
        Some("discover") if args.len() == 1 => Ok(HostCommand::Skills(SkillsCommand::Discover)),
        Some("daily") if args.len() == 2 => match args[1].as_str() {
            "on" => Ok(HostCommand::Skills(SkillsCommand::SetDailyUpdate {
                enabled: true,
            })),
            "off" => Ok(HostCommand::Skills(SkillsCommand::SetDailyUpdate {
                enabled: false,
            })),
            _ => Err("Usage: sean-toolbox skills daily on|off".into()),
        },
        Some("deploy") if args.len() == 2 => match args[1].as_str() {
            "symlink" => Ok(HostCommand::Skills(SkillsCommand::SetDeployMode {
                mode: toolbox_core::skills::SkillDeployMode::Symlink,
            })),
            "copy" => Ok(HostCommand::Skills(SkillsCommand::SetDeployMode {
                mode: toolbox_core::skills::SkillDeployMode::Copy,
            })),
            _ => Err("Usage: sean-toolbox skills deploy symlink|copy".into()),
        },
        _ => Err(
            "Usage: sean-toolbox skills [list|status|update|discover|daily on|off|deploy symlink|copy]"
                .into(),
        ),
    }
}

fn parse_memo_command(args: &[String]) -> Result<HostCommand, String> {
    match args.first().map(String::as_str) {
        None => Ok(HostCommand::Show(UiPage::Memos)),
        Some("status") if args.len() == 1 => Ok(HostCommand::GetMemos),
        Some("sync") if args.len() == 1 => Ok(HostCommand::Memo(MemoCommand::SyncNow)),
        Some("add") => {
            let mut draft = MemoDraft {
                kind: MemoKind::Text,
                dedup: true,
                ..Default::default()
            };
            let mut text_parts: Vec<String> = Vec::new();
            let mut text_file: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--title" | "-t" => {
                        i += 1;
                        draft.title = args.get(i).ok_or("--title requires a value")?.clone();
                    }
                    "--tag" | "-g" => {
                        i += 1;
                        draft
                            .tags
                            .push(args.get(i).ok_or("--tag requires a value")?.clone());
                    }
                    "--code" | "-c" => {
                        i += 1;
                        draft.kind = MemoKind::Code;
                        draft.language = Some(args.get(i).ok_or("--code requires a language")?.clone());
                    }
                    "--file" | "-f" => {
                        i += 1;
                        text_file = Some(args.get(i).ok_or("--file requires a path")?.clone());
                    }
                    "--image" | "-i" => {
                        i += 1;
                        draft.kind = MemoKind::Image;
                        draft.image_path = Some(args.get(i).ok_or("--image requires a path")?.clone());
                    }
                    "--sensitive" => draft.sensitive = true,
                    "--local" => draft.local_only = true,
                    "--pin" => draft.pinned = true,
                    "--template" => draft.expand_template = true,
                    "--no-dedup" => draft.dedup = false,
                    other if other.starts_with('-') => {
                        return Err(format!("Unknown memo add flag: {other}"));
                    }
                    other => text_parts.push(other.to_owned()),
                }
                i += 1;
            }
            if draft.kind != MemoKind::Image {
                if let Some(path) = text_file {
                    draft.content = fs::read_to_string(&path)
                        .map_err(|e| format!("Cannot read {path}: {e}"))?;
                } else if !text_parts.is_empty() {
                    draft.content = text_parts.join(" ");
                } else {
                    use std::io::Read;
                    let mut buf = String::new();
                    std::io::stdin()
                        .read_to_string(&mut buf)
                        .map_err(|e| format!("Cannot read stdin: {e}"))?;
                    draft.content = buf;
                }
            }
            Ok(HostCommand::Memo(MemoCommand::Create {
                draft: Box::new(draft),
            }))
        }
        _ => Err(
            "Usage: sean-toolbox memo [status|sync|add [text] [--title T] [--tag TAG]... [--code LANG] [--file PATH] [--image PATH] [--sensitive] [--local] [--pin] [--template]]"
                .into(),
        ),
    }
}

fn print_response(response: Response) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(&response).map_err(|e| e.to_string())?
    );
    if response.ok {
        Ok(())
    } else {
        Err(response.message)
    }
}

fn launch_host() -> Result<(), String> {
    let config_path = default_config_path()?;
    fs::create_dir_all(
        config_path
            .parent()
            .ok_or("Missing configuration directory")?,
    )
    .map_err(|e| e.to_string())?;
    let log_path = config_path.with_file_name("host.log");
    if fs::metadata(&log_path).is_ok_and(|m| m.len() > 1024 * 1024) {
        let _ = fs::rename(&log_path, log_path.with_extension("log.1"));
    }
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| e.to_string())?;
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command
        .arg("--background")
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000 | 0x00000200);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    let _child = command.spawn().map_err(|e| e.to_string())?;
    Ok(())
}

fn run_host() -> Result<(), String> {
    if quick_ping() {
        return Ok(());
    }
    let endpoint = toolbox_ipc::current_user_endpoint(toolbox_core::HOST_ENDPOINT)
        .map_err(|e| e.to_string())?;
    let path = default_config_path()?;
    let parent = path.parent().ok_or("Missing configuration directory")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let lock_path = std::path::Path::new(&endpoint).with_extension("lock");
    #[cfg(windows)]
    let lock_path = {
        let directory = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or("LOCALAPPDATA is unavailable or not absolute")?
            .join("SeanToolbox");
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        directory.join("host.lock")
    };
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|_| "Sean Toolbox is already starting or running")?;
    let store = ConfigStore::new(path);
    let config = store.load()?;
    config.validate()?;
    if !store.path().exists() {
        store.save(&config)?;
    }
    let server = toolbox_ipc::PipeServer::bind(&endpoint).map_err(|e| e.to_string())?;
    let result = runtime::run(config, store, server, None);
    drop(lock);
    result
}

fn ping_host() -> Result<Response, toolbox_ipc::IpcError> {
    let endpoint = toolbox_ipc::current_user_endpoint(toolbox_core::HOST_ENDPOINT)?;
    toolbox_ipc::request::<_, Response>(
        &endpoint,
        &toolbox_core::Request::new(HostCommand::Ping),
        120,
    )
}

fn quick_ping() -> bool {
    ping_host().is_ok_and(|response| {
        #[cfg(windows)]
        allow_host_foreground(&response);
        response.ok
    })
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).into()).collect()
    }

    #[test]
    fn skills_cli_distinguishes_read_only_status_and_mutations() {
        assert_eq!(parse_page("skills").unwrap(), UiPage::Skills);
        assert!(matches!(
            parse_skills_command(&[]).unwrap(),
            HostCommand::GetSkills
        ));
        assert!(matches!(
            parse_skills_command(&args(&["status"])).unwrap(),
            HostCommand::GetSkills
        ));
        assert!(matches!(
            parse_skills_command(&args(&["update"])).unwrap(),
            HostCommand::Skills(SkillsCommand::Update { skill_id: None })
        ));
        assert!(matches!(
            parse_skills_command(&args(&["daily", "off"])).unwrap(),
            HostCommand::Skills(SkillsCommand::SetDailyUpdate { enabled: false })
        ));
        assert!(matches!(
            parse_skills_command(&args(&["deploy", "symlink"])).unwrap(),
            HostCommand::Skills(SkillsCommand::SetDeployMode {
                mode: toolbox_core::skills::SkillDeployMode::Symlink
            })
        ));
        assert!(matches!(
            parse_skills_command(&args(&["deploy", "copy"])).unwrap(),
            HostCommand::Skills(SkillsCommand::SetDeployMode {
                mode: toolbox_core::skills::SkillDeployMode::Copy
            })
        ));
        for invalid in [
            args(&["daily"]),
            args(&["daily", "yes"]),
            args(&["deploy"]),
            args(&["deploy", "junction"]),
            args(&["update", "extra"]),
            args(&["status", "extra"]),
        ] {
            assert!(parse_skills_command(&invalid).is_err());
        }
    }

    #[test]
    fn windows_error_dialog_only_runs_for_gui_launches_without_console() {
        assert!(should_show_error_dialog(&[], false));
        assert!(should_show_error_dialog(&args(&["show"]), false));
        assert!(should_show_error_dialog(
            &args(&["show", "projects"]),
            false
        ));
        assert!(!should_show_error_dialog(&[], true));
        assert!(!should_show_error_dialog(&args(&["show"]), true));
        assert!(!should_show_error_dialog(&args(&["--background"]), false));
        assert!(!should_show_error_dialog(&args(&["status"]), false));
        assert!(!should_show_error_dialog(
            &args(&["toggle", "vscode"]),
            false
        ));
        assert!(!should_show_error_dialog(&args(&["quit"]), false));
    }

    #[test]
    fn devtools_cli_and_show_targets_parse_tools_and_paste_flags() {
        assert!(matches!(
            parse_devtools_command(&[]).unwrap(),
            HostCommand::Show(UiPage::DevTools)
        ));
        assert!(matches!(
            parse_devtools_command(&args(&["json"])).unwrap(),
            HostCommand::ShowDevToolsTool {
                ref tool,
                paste_clipboard: None,
            } if tool == "json"
        ));
        assert!(matches!(
            parse_devtools_command(&args(&["qr", "--paste"])).unwrap(),
            HostCommand::ShowDevToolsTool {
                ref tool,
                paste_clipboard: Some(true),
            } if tool == "qrcode"
        ));
        assert!(matches!(
            parse_devtools_command(&args(&["jwt", "--no-paste"])).unwrap(),
            HostCommand::ShowDevToolsTool {
                ref tool,
                paste_clipboard: Some(false),
            } if tool == "jwt"
        ));
        assert!(matches!(
            parse_show_command(Some("devtools-json")).unwrap(),
            HostCommand::ShowDevToolsTool {
                ref tool,
                paste_clipboard: None,
            } if tool == "json"
        ));
        assert!(parse_devtools_command(&args(&["nonexistent"])).is_err());
        assert!(parse_show_command(Some("devtools-nonexistent")).is_err());
    }
}
