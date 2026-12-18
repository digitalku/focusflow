//! Identity: UUIDv7 for new items, deterministic UUIDv5 where two devices must
//! create the same item independently (sync-design §4).
//!
//! The UUIDv5 names are part of the sync format: every platform must build
//! them exactly like this, or the same occurrence gets two ids.

use uuid::Uuid;

/// Namespace for every FocusFlow UUIDv5. Never change it.
pub const NAMESPACE: Uuid = Uuid::from_u128(0xc0d9bcb0_62ae_4fc5_9fb3_bd398e0b0df3);

/// A new time-ordered id.
pub fn new_id() -> Uuid {
    Uuid::now_v7()
}

/// The id of the link between a task and a tag: the same on every device, so a
/// tag added on two devices at once ends up as one link.
pub fn task_tag_id(task_id: Uuid, tag_id: Uuid) -> Uuid {
    v5(b"task-tag", &[task_id, tag_id])
}

/// The id of the occurrence that follows `completed` (domain-model §7).
pub fn next_occurrence_id(completed: Uuid) -> Uuid {
    v5(b"next-occurrence", &[completed])
}

/// The id of a child copied into a new occurrence.
pub fn copied_child_id(new_parent: Uuid, original_child: Uuid) -> Uuid {
    v5(b"copied-child", &[new_parent, original_child])
}

/// Name = `<kind>:` followed by the raw 16 bytes of each id.
fn v5(kind: &[u8], ids: &[Uuid]) -> Uuid {
    let mut name = Vec::with_capacity(kind.len() + 1 + 16 * ids.len());
    name.extend_from_slice(kind);
    name.push(b':');
    for id in ids {
        name.extend_from_slice(id.as_bytes());
    }
    Uuid::new_v5(&NAMESPACE, &name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_ids_are_stable_and_distinct() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        assert_eq!(task_tag_id(a, b), task_tag_id(a, b));
        assert_ne!(task_tag_id(a, b), task_tag_id(b, a));
        assert_ne!(task_tag_id(a, b), copied_child_id(a, b));
        assert_eq!(next_occurrence_id(a).get_version_num(), 5);
        // Pinned value: a change here breaks sync between app versions.
        assert_eq!(
            next_occurrence_id(a).to_string(),
            Uuid::new_v5(
                &NAMESPACE,
                b"next-occurrence:\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01"
            )
            .to_string()
        );
    }

    #[test]
    fn new_ids_are_v7_and_increase() {
        let a = new_id();
        let b = new_id();
        assert_eq!(a.get_version_num(), 7);
        assert!(b > a);
    }
}
