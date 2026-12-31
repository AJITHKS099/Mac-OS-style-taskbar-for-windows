# Mac OS style taskbar for Windows

**MacDock** replaces the Windows 11 taskbar with a macOS-style dock and a top bar, and adds a 3D
ring for switching virtual desktops, like the cube on Linux. Written in Rust with Direct3D and
Direct2D.

## Install
1. Download `MacDock.exe` from the [latest release](https://github.com/AJITHKS099/Mac-OS-style-taskbar-for-windows/releases/latest).
2. Put it in a folder you will keep, then open it. There is nothing else to install.

Windows may warn that the publisher is unknown, because the file is not signed.
MacDock starts with Windows from then on; turn that off in Settings.

## Settings and updates
Right-click an empty part of the top bar and choose **Settings**, or open `MacDock.exe` again.

- **Update automatically** is on by default. MacDock looks for a new release shortly after it starts
  and every six hours, installs it, and switches to it once you have been away for five minutes or
  the next time it starts.
- **Check for updates** looks right away and lets you install by hand. With automatic updates off,
  MacDock only contacts GitHub when you press this.

Updates come only from this repository's releases and must match the SHA-256 checksum GitHub lists.
If a new version fails to start, the previous one is put back.

## Desktop ring: Ctrl+Alt+Tab
| Do this | To |
|---|---|
| Tab, arrows, mouse wheel or drag | Spin the ring (Shift+Tab goes back) |
| Enter, Space, or click a desktop | Go there |
| 1-9 | Go straight to that desktop |
| Esc | Cancel |

## Dock
Click opens, focuses or minimises. Ctrl+click or middle-click opens another window.
Drag to reorder. Right-click to keep an app in the dock or close it. The dots open the Start menu.

## Top bar
CPU and network speed, clock (opens the calendar), tray icons, and network, volume and battery
(open quick settings). Scroll on the bar to change the volume.

## Good to know
- To quit, right-click an empty part of the top bar. The Windows taskbar comes back, also after a crash.
  If it is ever missing, run `MacDock.exe --restore`.
- Windows keeps Ctrl+Alt+Tab for itself, so MacDock watches key presses to catch it. It stores nothing.
- Only the main screen is covered.
- Settings and pinned apps are kept in `%USERPROFILE%\.macdock`.

## Build
Needs Rust and the Visual Studio C++ build tools. Run `.\build.ps1`; it runs the tests and puts
`MacDock.exe` in this folder. `.\release.ps1` publishes the version in `Cargo.toml` as a release.
