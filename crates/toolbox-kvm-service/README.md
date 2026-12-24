# toolbox-kvm-service

Optional Windows-only elevated input-injection service
(`sean-toolbox-kvm-service.exe`, registered as `SeanToolboxKvm`) for
Sean Toolbox Link KVM.

## Purpose

Sean Toolbox Link KVM works out of the box on Windows in zero-UAC user mode for
normal desktop windows. Installing this optional service enables seamless mouse
and keyboard injection into elevated administrator windows, UAC secure desktops
(`Winlogon`), and the Windows lock screen.

## Design

- Runs as a minimal LocalSystem Session 0 Windows Service Control Manager (SCM)
  supervisor that spawns and supervises a high-priority Session 1 `--broker`
  process on the active console session.
- Communicates with the unprivileged `sean-toolbox.exe` client exclusively over
  dual unidirectional binary named pipes (see `toolbox-kvm::win_ipc`) with
  narrowly scoped input-injection operations—no shell execution, file access, or
  arbitrary IPC.
- Automatically reattaches `SetThreadDesktop` across desktop switches (`Default`
  ↔ `Winlogon`) whenever injection fails.

## Management

Run from an elevated Windows terminal:

```sh
sean-toolbox.exe link service status
sean-toolbox.exe link service install
sean-toolbox.exe link service restart
sean-toolbox.exe link service uninstall
```

Build on Windows:

```sh
cargo build --locked --release -p toolbox-kvm-service
```
