//! What a "start agent" form offers: the harnesses, why one cannot be started,
//! their models and modes as last reported, and where to work.

use lim_proto::{Capabilities, Event, HarnessOption, StartOptions};

use crate::{Inner, State};

const RECENT: usize = 10;

/// The event that brings the options up to date, if they changed. `learned` is
/// what a session of a harness just reported, `used` a directory an agent is
/// being started in, `mode` the one just chosen for a harness.
pub(crate) fn refresh(
    inner: &Inner,
    state: &State,
    learned: Option<(&str, &Capabilities)>,
    used: Option<&str>,
    mode: Option<(&str, &str)>,
) -> Option<Event> {
    let old = state.replica.start_options();
    let harnesses = inner
        .offered()
        .into_iter()
        .map(|h| {
            let before = old.harnesses.iter().find(|o| o.id == h.id);
            let mut models = before.map(|b| b.models.clone()).unwrap_or_default();
            let mut modes = before.map(|b| b.modes.clone()).unwrap_or_default();
            if let Some((id, capabilities)) = learned
                && id == h.id
            {
                // A repeated report without choices does not forget them.
                if !capabilities.models.is_empty() {
                    models.clone_from(&capabilities.models);
                }
                if !capabilities.modes.is_empty() {
                    modes.clone_from(&capabilities.modes);
                }
            }
            let last_mode = match mode {
                Some((id, mode)) if id == h.id => Some(mode.to_owned()),
                _ => before.and_then(|b| b.last_mode.clone()),
            };
            HarnessOption {
                unavailable: inner.config.unavailable.get(&h.id).cloned(),
                id: h.id,
                label: h.label,
                models,
                modes,
                last_mode,
            }
        })
        .collect();
    let mut recent = old.recent.clone();
    if let Some(used) = used {
        recent.retain(|r| r != used);
        recent.insert(0, used.to_owned());
        recent.truncate(RECENT);
    }
    let options = StartOptions {
        harnesses,
        default_cwd: inner.config.settings.default_cwd.clone(),
        directories: inner.config.settings.directories.clone(),
        recent,
    };
    (options != *old).then_some(Event::StartOptionsChanged { options })
}
