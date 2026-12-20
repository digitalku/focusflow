//! What the list shows that is device state (domain-model §3.6): Focus, the
//! quick filter and the view toggles. Kept in the store's device settings,
//! so they survive a restart and never sync.

use std::collections::HashMap;

use focusflow_core::model::Energy;
use focusflow_core::views::{
    DeferredShow, DoneShow, EnergyFilter, Filter, Perspective, Toggles, WaitingShow,
};
use focusflow_store::{Store, StoreError};
use uuid::Uuid;

const FOCUS: &str = "view.focus";
const FILTER_TAGS: &str = "view.filter.tags";
const FILTER_ENERGY: &str = "view.filter.energy";
const TOGGLES: &str = "view.toggles.";
const INSPECTOR: &str = "view.inspector";

#[derive(Debug, Default, PartialEq)]
pub struct ViewState {
    /// The focused folder or project. It may be gone since: check it.
    pub focus: Option<Uuid>,
    pub filter: Filter,
    pub toggles: HashMap<Perspective, Toggles>,
    /// Whether the inspector is shown; `None` until the user chooses.
    pub inspector: Option<bool>,
}

fn perspective_key(p: Perspective) -> &'static str {
    match p {
        Perspective::Inbox => "inbox",
        Perspective::Projects => "projects",
        Perspective::Tags => "tags",
        Perspective::Forecast => "forecast",
        Perspective::Flagged => "flagged",
        Perspective::NoDate => "no_date",
        Perspective::Review => "review",
        Perspective::Completed => "completed",
    }
}

fn energy_key(e: EnergyFilter) -> &'static str {
    match e {
        EnergyFilter::NotSet => "not_set",
        EnergyFilter::Is(Energy::Low) => "low",
        EnergyFilter::Is(Energy::Medium) => "medium",
        EnergyFilter::Is(Energy::High) => "high",
    }
}

fn energy_of(s: &str) -> Option<EnergyFilter> {
    Some(match s {
        "not_set" => EnergyFilter::NotSet,
        "low" => EnergyFilter::Is(Energy::Low),
        "medium" => EnergyFilter::Is(Energy::Medium),
        "high" => EnergyFilter::Is(Energy::High),
        _ => return None,
    })
}

/// Read what was saved. Anything missing or unreadable reads as the default.
pub fn load(store: &Store) -> ViewState {
    let get = |key: &str| store.device_setting(key).ok().flatten();
    let focus = get(FOCUS).and_then(|s| Uuid::parse_str(&s).ok());
    let tags = get(FILTER_TAGS)
        .map(|s| {
            s.split(',')
                .filter_map(|t| Uuid::parse_str(t.trim()).ok())
                .collect()
        })
        .unwrap_or_default();
    let energy = get(FILTER_ENERGY).and_then(|s| energy_of(&s));
    let mut toggles = HashMap::new();
    for p in Perspective::ALL {
        if let Some(s) = get(&format!("{TOGGLES}{}", perspective_key(p))) {
            toggles.insert(p, toggles_of(&s));
        }
    }
    let inspector = match get(INSPECTOR).as_deref() {
        Some("shown") => Some(true),
        Some("hidden") => Some(false),
        _ => None,
    };
    ViewState {
        focus,
        filter: Filter { tags, energy },
        toggles,
        inspector,
    }
}

fn set_or_clear(store: &Store, key: &str, value: Option<String>) -> Result<(), StoreError> {
    match value {
        Some(v) => store.set_device_setting(key, &v),
        // Exactly this key: no other key starts with it.
        None => store.delete_device_settings(key).map(|_| ()),
    }
}

pub fn save_focus(store: &Store, focus: Option<Uuid>) -> Result<(), StoreError> {
    set_or_clear(store, FOCUS, focus.map(|id| id.to_string()))
}

pub fn save_filter(store: &Store, filter: &Filter) -> Result<(), StoreError> {
    let tags: Vec<String> = filter.tags.iter().map(Uuid::to_string).collect();
    set_or_clear(
        store,
        FILTER_TAGS,
        (!tags.is_empty()).then(|| tags.join(",")),
    )?;
    set_or_clear(
        store,
        FILTER_ENERGY,
        filter.energy.map(|e| energy_key(e).to_string()),
    )
}

pub fn save_inspector(store: &Store, shown: bool) -> Result<(), StoreError> {
    store.set_device_setting(INSPECTOR, if shown { "shown" } else { "hidden" })
}

/// `deferred=soon,completed=hide,waiting=only`. A kind left out is hidden;
/// a bare name (an older form) means everything of that kind is shown.
fn toggles_of(s: &str) -> Toggles {
    let mut t = Toggles::default();
    for part in s.split(',').map(str::trim) {
        let (name, value) = part.split_once('=').unwrap_or((part, "all"));
        match (name, value) {
            ("deferred", "soon") => t.deferred = DeferredShow::Soon,
            ("deferred", "all") => t.deferred = DeferredShow::All,
            ("completed", "recent") => t.completed = DoneShow::Recent,
            ("completed", "all") => t.completed = DoneShow::All,
            ("waiting", "all" | "show") => t.waiting = WaitingShow::Show,
            ("waiting", "only") => t.waiting = WaitingShow::Only,
            _ => {}
        }
    }
    t
}

fn toggles_text(t: Toggles) -> String {
    let deferred = match t.deferred {
        DeferredShow::Hide => "hide",
        DeferredShow::Soon => "soon",
        DeferredShow::All => "all",
    };
    let completed = match t.completed {
        DoneShow::Hide => "hide",
        DoneShow::Recent => "recent",
        DoneShow::All => "all",
    };
    let waiting = match t.waiting {
        WaitingShow::Hide => "hide",
        WaitingShow::Show => "show",
        WaitingShow::Only => "only",
    };
    format!("deferred={deferred},completed={completed},waiting={waiting}")
}

pub fn save_toggles(store: &Store, p: Perspective, t: Toggles) -> Result<(), StoreError> {
    store.set_device_setting(
        &format!("{TOGGLES}{}", perspective_key(p)),
        &toggles_text(t),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_state_survives_a_reopen() {
        let store = Store::open_in_memory(Uuid::from_u128(1)).unwrap();
        assert_eq!(load(&store), ViewState::default());

        let focus = Uuid::from_u128(7);
        let tags = vec![Uuid::from_u128(8), Uuid::from_u128(9)];
        save_focus(&store, Some(focus)).unwrap();
        save_filter(
            &store,
            &Filter {
                tags: tags.clone(),
                energy: Some(EnergyFilter::Is(Energy::Low)),
            },
        )
        .unwrap();
        let shown = Toggles {
            deferred: DeferredShow::Soon,
            completed: DoneShow::Recent,
            waiting: WaitingShow::Only,
        };
        save_toggles(&store, Perspective::Flagged, shown).unwrap();
        save_toggles(&store, Perspective::Tags, Toggles::default()).unwrap();

        let s = load(&store);
        assert_eq!(s.focus, Some(focus));
        assert_eq!(s.filter.tags, tags);
        assert_eq!(s.filter.energy, Some(EnergyFilter::Is(Energy::Low)));
        assert_eq!(s.toggles[&Perspective::Flagged], shown);
        assert_eq!(s.toggles[&Perspective::Tags], Toggles::default());
        assert!(!s.toggles.contains_key(&Perspective::Inbox));

        assert_eq!(s.inspector, None);
        save_inspector(&store, false).unwrap();
        assert_eq!(load(&store).inspector, Some(false));

        // The older form: names of what is shown.
        store
            .set_device_setting("view.toggles.inbox", "deferred,waiting")
            .unwrap();
        assert_eq!(
            load(&store).toggles[&Perspective::Inbox],
            Toggles {
                deferred: DeferredShow::All,
                completed: DoneShow::Hide,
                waiting: WaitingShow::Show,
            }
        );

        // Cleared: nothing left behind.
        save_focus(&store, None).unwrap();
        save_filter(&store, &Filter::default()).unwrap();
        let s = load(&store);
        assert_eq!(s.focus, None);
        assert!(s.filter.is_empty());

        // A bad value reads as the default.
        store.set_device_setting(FOCUS, "nope").unwrap();
        store.set_device_setting(FILTER_ENERGY, "max").unwrap();
        let s = load(&store);
        assert_eq!(s.focus, None);
        assert_eq!(s.filter.energy, None);
    }
}
