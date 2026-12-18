//! Integrity repair after a merge (domain-model §10). Every device applies the
//! same deterministic rules, so they all reach the same result; the fixes are
//! written as ordinary local changes so they sync out.

use std::collections::{BTreeMap, HashMap, HashSet};

use focusflow_store::{Kind, Store, StoreError};
use uuid::Uuid;

/// parent of every node: `Some(parent)` or `None` for a root.
type Parents = BTreeMap<Uuid, Option<Uuid>>;

/// Repair the database; returns how many items were changed.
pub fn repair(store: &mut Store) -> Result<usize, StoreError> {
    let snap = store.load()?.snapshot;

    // --- Folders ---------------------------------------------------------
    let all_folders: Parents = snap.folders.values().map(|f| (f.id, f.parent_id)).collect();
    let live_folders: Parents = snap
        .folders
        .values()
        .filter(|f| !f.deleted)
        .map(|f| (f.id, f.parent_id))
        .collect();
    let folder_fix = fix_tree(store, Kind::Folder, &live_folders, &all_folders)?;
    let mut folders = Vec::new();
    for (id, parent) in &folder_fix {
        let mut f = snap.folders[id].clone();
        f.parent_id = *parent;
        folders.push(f);
    }

    // --- Tags ------------------------------------------------------------
    let all_tags: Parents = snap.tags.values().map(|t| (t.id, t.parent_id)).collect();
    let live_tags: Parents = snap
        .tags
        .values()
        .filter(|t| !t.deleted)
        .map(|t| (t.id, t.parent_id))
        .collect();
    let mut tags = Vec::new();
    for (id, parent) in fix_tree(store, Kind::Tag, &live_tags, &all_tags)? {
        let mut t = snap.tags[&id].clone();
        t.parent_id = parent;
        tags.push(t);
    }

    // --- Tasks -----------------------------------------------------------
    let mut tasks: BTreeMap<Uuid, focusflow_core::model::Task> = BTreeMap::new();
    let live_folder = |id: Uuid| live_folders.contains_key(&id);
    for t in snap.tasks.values().filter(|t| !t.deleted) {
        let mut fixed = t.clone();
        if t.is_project() {
            // A project never has a parent; its folder must exist.
            fixed.parent_id = None;
            if let Some(f) = t.folder_id.filter(|f| !live_folder(*f)) {
                fixed.folder_id = nearest_live(f, &all_folders, &live_folder);
            }
        } else {
            // Only projects have a folder.
            fixed.folder_id = None;
        }
        if fixed != *t {
            tasks.insert(t.id, fixed);
        }
    }
    let all_tasks: Parents = snap.tasks.values().map(|t| (t.id, t.parent_id)).collect();
    let live_tasks: Parents = snap
        .tasks
        .values()
        .filter(|t| !t.deleted)
        .map(|t| (t.id, tasks.get(&t.id).map_or(t.parent_id, |f| f.parent_id)))
        .collect();
    for (id, parent) in fix_tree(store, Kind::Task, &live_tasks, &all_tasks)? {
        tasks
            .entry(id)
            .or_insert_with(|| snap.tasks[&id].clone())
            .parent_id = parent;
    }

    let mut n = 0;
    n += store.write(&folders.iter().collect::<Vec<_>>())?.len();
    n += store.write(&tags.iter().collect::<Vec<_>>())?.len();
    n += store.write(&tasks.values().collect::<Vec<_>>())?.len();
    Ok(n)
}

/// New parents for the nodes of one tree: missing parents first, then cycles.
fn fix_tree(
    store: &Store,
    kind: Kind,
    live: &Parents,
    all: &Parents,
) -> Result<BTreeMap<Uuid, Option<Uuid>>, StoreError> {
    let mut fixes = BTreeMap::new();
    let mut current = live.clone();
    let is_live = |id: Uuid| live.contains_key(&id);

    // Missing parent: move to the nearest remaining ancestor, else the root.
    for (&id, &parent) in live {
        if let Some(p) = parent.filter(|p| !is_live(*p)) {
            let target = nearest_live(p, all, &is_live).filter(|t| *t != id);
            fixes.insert(id, target);
            current.insert(id, target);
        }
    }

    // Cycles: break each at the member whose parent_id changed longest ago.
    for cycle in find_cycles(&current) {
        let mut best: Option<(Option<focusflow_core::hlc::Hlc>, Uuid)> = None;
        for id in cycle {
            let clock = store
                .record(kind, id)?
                .and_then(|r| r.clocks.get("parent_id").copied());
            if best.is_none_or(|b| (clock, id) < b) {
                best = Some((clock, id));
            }
        }
        if let Some((_, id)) = best {
            fixes.insert(id, None);
            current.insert(id, None);
        }
    }
    Ok(fixes)
}

/// Starting at `from`, walk up through deleted nodes to the first live one.
fn nearest_live(from: Uuid, all: &Parents, is_live: &impl Fn(Uuid) -> bool) -> Option<Uuid> {
    let mut seen = HashSet::new();
    let mut cur = Some(from);
    while let Some(id) = cur {
        if is_live(id) {
            return Some(id);
        }
        if !seen.insert(id) {
            return None;
        }
        cur = all.get(&id).copied().flatten();
    }
    None
}

/// Every cycle in a parent map, each as its member ids.
fn find_cycles(parents: &Parents) -> Vec<Vec<Uuid>> {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Visiting,
        Done,
    }
    let mut state: HashMap<Uuid, State> = HashMap::new();
    let mut cycles = Vec::new();
    for &start in parents.keys() {
        let mut path = Vec::new();
        let mut cur = Some(start);
        while let Some(id) = cur {
            match state.get(&id) {
                Some(State::Done) => break,
                Some(State::Visiting) => {
                    let pos = path
                        .iter()
                        .position(|x| *x == id)
                        .expect("on the current path");
                    cycles.push(path[pos..].to_vec());
                    break;
                }
                None => {}
            }
            state.insert(id, State::Visiting);
            path.push(id);
            cur = parents
                .get(&id)
                .copied()
                .flatten()
                .filter(|p| parents.contains_key(p));
        }
        for id in path {
            state.insert(id, State::Done);
        }
    }
    cycles
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn finds_each_cycle_once() {
        let parents: Parents = [
            (u(1), Some(u(2))),
            (u(2), Some(u(1))),
            (u(3), Some(u(1))),
            (u(4), Some(u(4))),
            (u(5), None),
        ]
        .into_iter()
        .collect();
        let mut cycles = find_cycles(&parents);
        cycles.iter_mut().for_each(|c| c.sort());
        cycles.sort();
        assert_eq!(cycles, vec![vec![u(1), u(2)], vec![u(4)]]);
    }

    #[test]
    fn nearest_live_walks_through_deleted_nodes() {
        let all: Parents = [(u(1), None), (u(2), Some(u(1))), (u(3), Some(u(2)))]
            .into_iter()
            .collect();
        let live = |id: Uuid| id == u(1);
        assert_eq!(nearest_live(u(3), &all, &live), Some(u(1)));
        assert_eq!(nearest_live(u(9), &all, &live), None);
    }
}
