//! The files kept beside the database: the images and the markdown archive.

use super::checks::Run;
use super::finding::{Repair, Severity};
use crate::{Result, Store};

impl Store {
    /// Images whose file is gone from `files/`.
    pub(super) fn check_images(&self, run: &mut Run) -> Result<()> {
        let missing = self.missing_images()?;
        if !missing.is_empty() {
            let list: Vec<String> = missing.iter().map(|(i, n)| format!("#{i} {n}")).collect();
            run.push(
                Severity::Warning,
                "images",
                format!(
                    "image references without their file in files/ (next to the database): {}. \
                     Attach the image again (nomd attach) or copy the file back",
                    list.join(", ")
                ),
                Repair::None,
            );
        }
        Ok(())
    }

    /// The markdown archive against its rows (#415). Full run only: every
    /// copy is read.
    pub(super) fn check_md_archive(&self, run: &mut Run) -> Result<()> {
        let Ok(archive) = self.md_archive_dir() else {
            return Ok(());
        };
        let check = self.md_archive_check(&archive)?;
        if !check.missing.is_empty() {
            run.push(
                Severity::Warning,
                "md archive",
                format!(
                    "archived file(s) whose copy is gone from {}: {}",
                    archive.display(),
                    check.missing.join(", ")
                ),
                Repair::None,
            );
        }
        if !check.changed.is_empty() {
            run.push(
                Severity::Warning,
                "md archive",
                format!(
                    "archived copy(ies) that no longer match their checksum, so md read \
                     refuses them: {}",
                    check.changed.join(", ")
                ),
                Repair::None,
            );
        }
        if !check.unrecorded.is_empty() {
            run.push(
                Severity::Warning,
                "md archive",
                format!(
                    "file(s) in {} with no row in the inventory, left by an archive that \
                     stopped: {}; to convert one, put it back at its path (what follows \
                     the first folder) if it is not there, and run nomd md scan --apply",
                    archive.display(),
                    check.unrecorded.join(", ")
                ),
                Repair::None,
            );
        }
        Ok(())
    }
}
