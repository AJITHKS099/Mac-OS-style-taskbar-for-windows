//! What the menus in the top bar hold. Every entry does something real in the app in front:
//! mostly by pressing the shortcut nearly all Windows apps share.
use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Power { Sleep, Restart, ShutDown, LogOut, Lock }
#[derive(Clone, PartialEq, Debug)]
pub enum Do { Keys(Vec<VIRTUAL_KEY>), Run(&'static str), Power(Power), Show(isize), Close, Minimise, Zoom, HideApp, QuitApp, Pin, Start, Ring, Settings, Quit }

/// `act` is empty for a dividing line.
pub struct Row { pub text: String, pub act: Option<Do>, pub on: bool, pub tick: bool }

/// The app in front. `win` is 0 when that is the desktop itself.
#[derive(Default)]
pub struct Front { pub win: isize, pub name: String, pub pinned: bool, pub terminal: bool, pub wins: Vec<(isize, String)> }

pub const NAMES: [&str; 6] = ["File", "Edit", "View", "Go", "Window", "Help"];
/// Bar titles: 0 is the logo, 1 the app's name, then `NAMES`.
pub const TITLES: usize = NAMES.len() + 2;

pub fn rows(title: usize, f: &Front) -> Vec<Row> {
    let row = |t: &str, act: Do, on: bool| Row { text: t.into(), act: Some(act), on, tick: false };
    let line = || Row { text: String::new(), act: None, on: true, tick: false };
    let run = |t: &str, what: &'static str| row(t, Do::Run(what), true);
    let win = |t: &str, act: Do| row(t, act, f.win != 0);
    let (c, s, a) = (VK_CONTROL, VK_SHIFT, VK_MENU);
    // In a terminal Ctrl+C stops the running program and Ctrl+Z, Ctrl+S and others go to it as well.
    let key = |t: &str, hint: &str, k: &[VIRTUAL_KEY]| row(&format!("{t}\t{hint}"), Do::Keys(k.to_vec()), f.win != 0 && !f.terminal);
    let edit = |t: &str, letter: &str, k: VIRTUAL_KEY| {
        let (hint, keys) = if f.terminal { (format!("Ctrl+Shift+{letter}"), vec![c, s, k]) } else { (format!("Ctrl+{letter}"), vec![c, k]) };
        row(&format!("{t}\t{hint}"), Do::Keys(keys), f.win != 0)
    };
    match title {
        0 => vec![
            run("About This PC", "ms-settings:about"), line(),
            run("System Settings…", "ms-settings:"), run("Microsoft Store…", "ms-windows-store:"), row("Start Menu", Do::Start, true), line(),
            run("Task Manager…", "taskmgr.exe"), line(),
            row("Sleep", Do::Power(Power::Sleep), true), row("Restart…", Do::Power(Power::Restart), true), row("Shut Down…", Do::Power(Power::ShutDown), true), line(),
            row("Lock Screen", Do::Power(Power::Lock), true), row("Log Out…", Do::Power(Power::LogOut), true), line(),
            row("MacDock Settings…", Do::Settings, true), row("Quit and bring back the Windows taskbar", Do::Quit, true),
        ],
        1 => {
            let mut pin = row("Keep in Dock", Do::Pin, f.win != 0);
            pin.tick = f.pinned;
            vec![pin, line(), win(&format!("Hide {}", f.name), Do::HideApp), win(&format!("Quit {}", f.name), Do::QuitApp)]
        }
        2 => vec![key("New", "Ctrl+N", &[c, VK_N]), key("Open…", "Ctrl+O", &[c, VK_O]), line(), key("Save", "Ctrl+S", &[c, VK_S]), key("Print…", "Ctrl+P", &[c, VK_P]), line(), win("Close Window", Do::Close)],
        3 => vec![key("Undo", "Ctrl+Z", &[c, VK_Z]), key("Redo", "Ctrl+Y", &[c, VK_Y]), line(), key("Cut", "Ctrl+X", &[c, VK_X]), edit("Copy", "C", VK_C), edit("Paste", "V", VK_V), edit("Select All", "A", VK_A), line(), edit("Find…", "F", VK_F)],
        4 => vec![key("Actual Size", "Ctrl+0", &[c, VK_0]), key("Zoom In", "Ctrl++", &[c, VK_OEM_PLUS]), key("Zoom Out", "Ctrl+-", &[c, VK_OEM_MINUS]), line(), key("Full Screen", "F11", &[VK_F11])],
        5 => vec![
            key("Back", "Alt+Left", &[a, VK_LEFT]), key("Forward", "Alt+Right", &[a, VK_RIGHT]), line(),
            run("Home", "shell:Profile"), run("Desktop", "shell:Desktop"), run("Documents", "shell:Personal"), run("Downloads", "shell:Downloads"), run("Pictures", "shell:My Pictures"), line(),
            run("This PC", "shell:MyComputerFolder"), run("Recycle Bin", crate::apps::BIN),
        ],
        6 => {
            let mut v = vec![
                win("Minimise", Do::Minimise), win("Zoom", Do::Zoom), line(),
                win("Left Half", Do::Keys(vec![VK_LWIN, VK_LEFT])), win("Right Half", Do::Keys(vec![VK_LWIN, VK_RIGHT])), line(),
                row("Show All Desktops\tCtrl+Alt+Tab", Do::Ring, true),
            ];
            if !f.wins.is_empty() { v.push(line()); }
            v.extend(f.wins.iter().take(20).map(|(h, t)| Row { text: t.clone(), act: Some(Do::Show(*h)), on: true, tick: *h == f.win }));
            v
        }
        _ => vec![key("App Help", "F1", &[VK_F1]), line(), row("MacDock Settings…", Do::Settings, true)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn find<'a>(v: &'a [Row], t: &str) -> &'a Row { v.iter().find(|r| r.text.starts_with(t)).unwrap() }
    #[test] fn copying_in_a_terminal_never_interrupts_it() {
        let f = Front { win: 5, terminal: true, ..Default::default() };
        for t in 0..TITLES { for r in rows(t, &f) { if let (Some(Do::Keys(k)), true) = (&r.act, r.on) {
            assert!(k[0] != VK_CONTROL || k[1] == VK_SHIFT, "{}", r.text);
        } } }
        assert!(find(&rows(3, &f), "Copy").on);
    }
    #[test] fn nothing_is_aimed_at_a_window_when_there_is_none() {
        for t in 1..TITLES { for r in rows(t, &Front::default()) {
            if matches!(r.act, Some(Do::Keys(_) | Do::Close | Do::Minimise | Do::Zoom | Do::HideApp | Do::QuitApp | Do::Pin)) { assert!(!r.on, "{}", r.text); }
        } }
    }
    #[test] fn window_menu_ticks_the_one_in_front() {
        let f = Front { win: 2, wins: vec![(1, "a".into()), (2, "b".into())], ..Default::default() };
        let v = rows(6, &f);
        assert_eq!(v.iter().filter(|r| r.tick).map(|r| r.text.as_str()).collect::<Vec<_>>(), ["b"]);
    }
}
