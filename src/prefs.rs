//! Saved choices, in %USERPROFILE%\.macdock\settings.txt as key=value lines.
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs { pub auto_update: bool, /// CPU and network speed in the top bar.
    pub stats: bool, /// A version that failed to start here; never offered automatically again.
    pub skip: String }
impl Default for Prefs { fn default() -> Self { Prefs { auto_update: true, stats: false, skip: String::new() } } }

pub fn folder() -> PathBuf { PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join(".macdock") }

pub fn parse(s: &str) -> Prefs {
    let mut p = Prefs::default();
    for (k, v) in s.lines().filter_map(|l| l.split_once('=')) {
        match k.trim() { "auto_update" => p.auto_update = v.trim() != "0", "stats" => p.stats = v.trim() == "1", "skip" => p.skip = v.trim().into(), _ => {} }
    }
    p
}
pub fn text(p: &Prefs) -> String { format!("auto_update={}\nstats={}\nskip={}\n", p.auto_update as u8, p.stats as u8, p.skip) }

/// `None` the very first time the app runs.
pub fn load() -> Option<Prefs> { std::fs::read_to_string(folder().join("settings.txt")).ok().map(|s| parse(&s)) }
pub fn save(p: &Prefs) { let _ = std::fs::create_dir_all(folder()); let _ = std::fs::write(folder().join("settings.txt"), text(p)); }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn updates_are_on_unless_turned_off() {
        assert!(parse("").auto_update); assert!(parse("junk\nskip=1.2.3").auto_update);
        let p = Prefs { auto_update: false, stats: true, skip: "1.2.3".into() };
        assert_eq!(parse(&text(&p)), p);
    }
}
