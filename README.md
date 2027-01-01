# Mac OS style taskbar for Windows

**MacDock** replaces the Windows 11 taskbar with a macOS-style dock, and adds 3D rings for
switching windows and virtual desktops, like the cube on Linux. Written in Rust with Direct3D and
Direct2D.

## Install
1. Download `MacDock.exe` from the [latest release](https://github.com/AJITHKS099/Mac-OS-style-taskbar-for-windows/releases/latest).
2. Put it in a folder you will keep, then open it. There is nothing else to install.

Windows may warn that the publisher is unknown, because the file is not signed.
MacDock starts with Windows from then on; turn that off in Settings.

## Settings and updates
Right-click the dock and choose **Dock settings**, or open `MacDock.exe` again.

- **Update automatically** is on by default. MacDock looks for a new release shortly after it starts
  and every six hours, installs it, and switches to it once you have been away for five minutes or
  the next time it starts.
- **Check for updates** looks right away and lets you install by hand. With automatic updates off,
  MacDock only contacts GitHub when you press this.

Updates come only from this repository's releases and must match the SHA-256 checksum GitHub lists.
If a new version fails to start, the previous one is put back.

## Search: Windows+F
Press Windows+F, or click the magnifying glass in the dock, and type. It finds apps, files and folders
(Desktop, Documents, Downloads, Pictures, Videos, Music and other built-in drives), opens web addresses, and
searches the web. Up and Down choose, Enter opens, Esc closes. What you type stays on this PC unless you
open a web result.

## Window ring: Alt+Tab
Hold Alt and press Tab to turn the ring of open windows (Shift+Tab goes back), let go to switch, Esc to
cancel. Arrows, the mouse wheel and clicking work too. In full-screen games Windows' own Alt+Tab is used.

## Desktop ring: Ctrl+Alt+Tab
| Do this | To |
|---|---|
| Tab, arrows, mouse wheel or drag | Spin the ring (Shift+Tab goes back) |
| Enter, Space, or click a desktop | Go there |
| 1-9 | Go straight to that desktop |
| Esc | Cancel |

Swiping sideways with four fingers on a precision touchpad turns the same ring, unless that swipe is set to
something else in Windows' touchpad settings. Up shows all windows and down the desktop, as usual. MacDock turns
off Windows' own four-finger swipe while it runs and puts it back when you quit.

The dock slides away while the ring is open and returns with the desktop you land on, unless a window fills
it. [Dynamic Notch](https://github.com/AJITHKS099/dynamic-notch) becomes a slit meanwhile (needs a version newer than 1.8.4).

## Dock
The Windows icon opens the Start menu; right-click it for the menu Windows has there.

Click opens, focuses or minimises. Ctrl+click or middle-click opens another window.
Drag to reorder. Right-click to keep an app in the dock or close it. Pinned apps come first, then
other open apps, then the Recycle Bin.

The dock slides away while a maximised, snapped or full-screen window reaches it. To bring it back over
that window, press the Windows key or keep pushing the pointer down against the bottom of
the screen for a fifth of a second. In games and other full-screen apps only the Windows key does it.

## Good to know
- To quit, right-click the Recycle Bin in the dock. The Windows taskbar comes back, also after a crash.
  If it is ever missing, run `MacDock.exe --restore`.
- Windows keeps Alt+Tab, Ctrl+Alt+Tab and Windows+F for itself, so MacDock watches key presses to catch them. It stores nothing.
- The Windows tray icons are hidden together with the Windows taskbar.
- Only the main screen is covered.
- Settings and pinned apps are kept in `%USERPROFILE%\.macdock`.

## Build
Needs Rust and the Visual Studio C++ build tools. Run `.\build.ps1`; it runs the tests and puts
`MacDock.exe` in this folder. `.\release.ps1` publishes the version in `Cargo.toml` as a release.
