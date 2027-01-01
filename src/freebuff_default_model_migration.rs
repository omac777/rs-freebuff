//! One-time saved default model migration.
//! Ported from `common/src/util/freebuff-default-model-migration.ts`.

pub const FREEBUFF_DEFAULT_MODEL_MIGRATION_ID: &str = "glm-5.3-flash-2026-09-05";

pub trait SavedModelStore {
    fn read_pick(&self) -> Option<String>;
    fn write_pick(&mut self, model: &str);
    fn read_stamp(&self) -> Option<String>;
    fn write_stamp(&mut self, stamp: &str);
}

/// The stamp is written on the first read. Only a pick equal to `previous`
/// moves to `current`. Returns the pick as the store now holds it.
pub fn migrate_saved_default_model(
    store: &mut dyn SavedModelStore,
    previous: &str,
    current: &str,
) -> Option<String> {
    let pick = store.read_pick();
    if store.read_stamp().as_deref() == Some(FREEBUFF_DEFAULT_MODEL_MIGRATION_ID) {
        return pick;
    }
    store.write_stamp(FREEBUFF_DEFAULT_MODEL_MIGRATION_ID);
    if pick.as_deref() != Some(previous) {
        return pick;
    }
    store.write_pick(current);
    Some(current.to_string())
}
