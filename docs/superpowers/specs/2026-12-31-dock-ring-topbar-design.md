# Dock, desktop ring and top bar: design

Approved 2026-12-31. Reference: a video of a Fedora/GNOME desktop with a
macOS-style dock and the Desktop Cube extension.

## Intent
Make this Windows 11 PC look and feel like the setup in the video.

## Dock
- Floating icon row, bottom centre. Icons magnify smoothly near the mouse; name label above.
- Pinned apps plus running apps, dot under open ones. Drag to reorder; right-click to pin, unpin, close.
- Click opens, focuses or minimises. Windows pour into and out of their icon.
- Dots button at the end opens the Start menu.
- The Windows taskbar hides while the app runs and always comes back on quit.

## Desktop ring
- Ctrl+Alt+Tab: camera pulls back and up, showing every virtual desktop as a panel on a 3D ring
  over a blurred wallpaper. Nearest is largest.
- Tab, arrows, wheel or mouse drag spin it. Enter or click zooms in. Esc cancels.
- Desktops other than the current one appear as snapshots.
- Dock and top bar stay visible above it.

## Top bar
- Thin translucent strip across the top; windows do not maximise under it.
- Left: CPU and network speed. Centre: date and time. Right: tray and status (network, volume, battery).

## Non-goals
Full-screen app grid; replacing Alt+Tab. (Starting with Windows was later made the default.)

## Approaches
- **Rust + Direct3D 11/Direct2D (chosen):** native, smooth at 165 Hz, toolchain already installed.
- WPF on .NET Framework: no download, but weak 3D and transparent-window performance.
- Electron: quick to style, but heavy for something always running.

Anti-goal: ever leaving the user without a taskbar, including after a crash.
