//! A closed item put in the archive, and taken out of it.

use nomd_core::Store;

/// Archives item `id`, or with `undo` takes it out of the archive, closed as
/// it is, and says so.
pub fn archive_item(s: &mut Store, id: i64, undo: bool) -> nomd_core::Result<String> {
    if undo {
        s.unarchive(id)?;
        Ok(format!("#{id} is no longer archived"))
    } else {
        s.archive(id)?;
        Ok(format!("#{id} archived"))
    }
}
