# power-focus

Automatically switches [tuned](https://tuned-project.org/) profiles based on which window has focus. When a matching window is focused, the configured profile is applied; when it loses focus, the default profile is restored.

## Requirements

- KDE Plasma (Wayland) — uses `org_kde_plasma_window_management` for window tracking
- [tuned](https://tuned-project.org/) with the D-Bus interface active (`tuned.service`)
- `tuned-adm` to inspect available profiles

## Installation

```bash
cargo build --release
./install.sh --release
```

`install.sh` registers the desktop file with KWin so that `org_kde_plasma_window_management` access is granted. Without this step, the daemon starts but sees no windows.

For development (debug build):

```bash
cargo build
./install.sh
```

## Configuration

Create `~/.config/power-focus/config.toml`. Run `tuned-adm list` to see all profiles available on your system.

```toml
# Profile used when no rule matches, or when no window is focused.
default_profile = "cachyos-powersave"

# Rules are checked top-to-bottom; the first match wins.
# A rule with both app_id and title requires both to match (AND logic).

[[rules]]
title = { regex = "Path of Exile \\d" }
profile = "cachyos-gaming"

[[rules]]
app_id = { contains = "gamescope" }
profile = "cachyos-gaming"

[[rules]]
app_id = { prefix = "org.kde" }
profile = "cachyos-desktop"
```

### Match types

Each `app_id` and `title` condition accepts exactly one of:

| Key        | Behaviour                         |
|------------|-----------------------------------|
| `contains` | Substring match (case-sensitive)  |
| `prefix`   | Prefix match                      |
| `suffix`   | Suffix match                      |
| `regex`    | Full match using Rust regex syntax |

`app_id` is the Wayland application ID set by the application itself (visible in `wayland-info` or KWin's window properties). For Wine/Proton games this is typically the `.exe` filename, e.g. `pathofexile.exe`.

## Running

```bash
RUST_LOG=info ./target/debug/power-focus
```

The daemon logs each profile switch:

```
INFO  power_focus] focus → pathofexile.exe → profile cachyos-gaming
INFO  power_focus] focus → org.kde.dolphin → profile cachyos-desktop
INFO  power_focus] focus → (none) → profile cachyos-powersave
```

## How it works

The daemon connects to the Wayland compositor via `org_kde_plasma_window_management` (a KDE-specific protocol that exposes all open windows and their state) and to tuned via D-Bus (`com.redhat.tuned` / `switch_profile`). On each focus change it evaluates the rule list top-to-bottom and calls `switch_profile` with the first matching profile, or the default if nothing matches.
