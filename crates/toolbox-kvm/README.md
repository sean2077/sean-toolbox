# toolbox-kvm

UI-independent cross-machine keyboard and mouse sharing (KVM) engine for
Sean Toolbox.

## Architecture

- `topology`: 5×5 2D screen grid routing (`HubRouter`), multi-monitor edge
  mapping, corner dead-zones, switch delay / double-tap anti-trigger, and
  drag edge lock.
- `hid`: Platform-neutral USB HID Usage physical key codes and per-device
  modifier remapping (such as `Ctrl ↔ Cmd` swap for macOS peers).
- `protocol`: Compact binary wire protocol for pointer motion, button, wheel,
  key press/release, enter/leave, keepalive, and peer topology updates over a
  dedicated `TCP_NODELAY` Noise NNpsk0 channel (default `24803/tcp`, shared
  `link.key` via `toolbox-link-net`).
- `state` & `service`: Hub and Client workers, heartbeat/liveness detection,
  stuck-key release on leave/disconnect/pause/emergency hotkey
  (`Ctrl+Alt+Shift+Escape`), client key auto-repeat, scroll deduplication, and
  screen lock (`ScrollLock`).
- `win_ipc`: Dual unidirectional binary named-pipe transport to the optional
  Windows elevated broker (`toolbox-kvm-service`).
- `backend/`:
  - `linux_wayland.rs`: Native `zbus` + `reis` `InputCapture` / `RemoteDesktop`
    Portal backend with persistent `restore_token`, single-channel event loop,
    end-to-end `capture_id` correlation, and automatic EIS reconnection.
  - `linux_x11.rs`: X11 barrier/pointer/keyboard capture and `XTest` injection.
  - `windows.rs`: Zero-UAC user-mode capture/injection with automatic
    failover/reconnection to `SeanToolboxKvm`, closed-loop `GetCursorInfo()`
    cursor wake for Windows 11 `SPI_GETMOUSEVANISH`/`CURSOR_SUPPRESSED`, and
    absolute virtual-desktop `SendInput` for XAML tray drag.
  - `macos.rs`: Quartz `CGEventTap` capture and `CGEventPost` injection.

## Testing

```sh
cargo test --locked -p toolbox-kvm
```
