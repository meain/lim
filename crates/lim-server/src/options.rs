//! What a "start agent" form offers: the harnesses, why one cannot be started,
//! their models and modes as last reported, and where to work.

use lim_proto::{Capabilities, Defaults, Event, HarnessOption, StartOptions};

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
    build(inner, state, learned, used, mode, old.defaults.clone())
}

/// The event that replaces the user's defaults, if they differ.
pub(crate) fn set_defaults(inner: &Inner, state: &State, defaults: Defaults) -> Option<Event> {
    build(inner, state, None, None, None, defaults)
}

fn build(
    inner: &Inner,
    state: &State,
    learned: Option<(&str, &Capabilities)>,
    used: Option<&str>,
    mode: Option<(&str, &str)>,
    defaults: Defaults,
) -> Option<Event> {
    let old = state.replica.start_options();
    let mut offered = inner.offered();
    // The default is first; the rest keep the server's order.
    offered.sort_by_key(|h| defaults.harness.as_ref() != Some(&h.id));
    let harnesses = offered
        .into_iter()
        .map(|h| {
            let before = old.harnesses.iter().find(|o| o.id == h.id);
            let mut models = before.map(|b| b.models.clone()).unwrap_or_default();
            let mut modes = before.map(|b| b.modes.clone()).unwrap_or_default();
            let mut efforts = before.map(|b| b.efforts.clone()).unwrap_or_default();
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
                if !capabilities.efforts.is_empty() {
                    efforts.clone_from(&capabilities.efforts);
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
                efforts,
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
        default_cwd: defaults
            .cwd
            .clone()
            .or_else(|| inner.config.settings.default_cwd.clone()),
        directories: inner.config.settings.directories.clone(),
        recent,
        defaults,
    };
    (options != *old).then_some(Event::StartOptionsChanged { options })
}
