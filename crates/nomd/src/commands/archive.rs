//! `nomd md`: the project's markdown files, archived and converted.

use std::path::Path;

use anyhow::Result;
use nomd_core::{Store, mdarchive, mdrefs};

use crate::admin;
use crate::cli::MdCommand;
use crate::output::{out, outln};

/// `nomd md`, in the project whose root is `root`.
pub(super) fn run(store: &mut Store, command: MdCommand, root: &Path) -> Result<()> {
    let archive = store.md_archive_dir()?;
    match command {
        MdCommand::Scan { apply, exclude } => {
            admin::md_scan(store, root, &archive, &exclude, apply)?;
        }
        MdCommand::Ls => {
            let files = store.md_files(None)?;
            out!("{}", mdarchive::inventory_text(&files));
            if !files.is_empty() {
                let refs = mdrefs::of_inventory(root, &files);
                out!("{}", mdrefs::text(refs.as_ref()));
            }
        }
        MdCommand::Read {
            id,
            part,
            skim,
            take_over,
        } => {
            let text = if skim {
                store.md_skim(&archive, id)?
            } else if take_over {
                store.md_take_over(&archive, id, part)?
            } else {
                store.md_part(&archive, id, part)?
            };
            out!("{text}");
        }
        MdCommand::Classify {
            id,
            category,
            summary,
        } => {
            store.md_classify(id, &category, &summary)?;
            outln!("md #{id}: {}", category.trim().to_lowercase());
        }
        MdCommand::Done { id, note, force } => {
            store.md_done(id, &note, force)?;
            outln!("md #{id}: converted");
        }
        MdCommand::Restore { id, note } => {
            let path = store.md_restore(root, &archive, id, note.as_deref())?;
            outln!("md #{id}: put back at {path}");
        }
    }
    Ok(())
}
