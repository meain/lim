//! The menu bar status of running and waiting agents. GPUI has no tray, so this
//! is native: an `NSStatusItem` on macOS and a StatusNotifierItem on Linux.

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    pub struct Tray;
    impl Tray {
        pub fn new(_: super::OnEvent) -> Result<Self, String> {
            Err("no menu bar support on this platform".into())
        }
        pub fn set(&mut self, _: &super::Status) {}
    }
}

/// What the menu bar shows.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Status {
    pub running: usize,
    pub waiting: usize,
    /// Agents worth jumping to: waiting first, then running.
    pub agents: Vec<Entry>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub waiting: bool,
}

impl Status {
    /// The text next to the clock.
    pub fn title(&self) -> String {
        match (self.running, self.waiting) {
            (0, 0) => "Lim".into(),
            (r, 0) => format!("Lim ▶{r}"),
            (0, w) => format!("Lim ●{w}"),
            (r, w) => format!("Lim ▶{r} ●{w}"),
        }
    }

    pub fn summary(&self) -> String {
        format!("{} running, {} need you", self.running, self.waiting)
    }

    pub fn label(entry: &Entry) -> String {
        let state = if entry.waiting { "●" } else { "▶" };
        format!("{state}  {}", entry.title)
    }
}

/// A click in the menu.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Event {
    Show,
    Open(String),
    Quit,
}

/// Called on the main thread on macOS and on a private thread on Linux.
pub type OnEvent = Box<dyn Fn(Event) + Send>;

/// Fails, with a reason to show, where there is nowhere to put it: off the main
/// thread on macOS, or with no StatusNotifierItem host on Linux (stock GNOME).
pub use platform::Tray;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_counts_what_is_going_on() {
        let status = |running, waiting| Status {
            running,
            waiting,
            agents: Vec::new(),
        };
        assert_eq!(status(0, 0).title(), "Lim");
        assert_eq!(status(4, 2).title(), "Lim ▶4 ●2");
        assert_eq!(status(0, 1).title(), "Lim ●1");
    }
}
