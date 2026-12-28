//! `nomd workflow`: the project's workflows (#906).

use anyhow::Result;
use nomd_core::Store;

use super::text_file;
use crate::cli::WorkflowCommand;
use crate::output::outln;

pub(super) fn run(store: &mut Store, command: WorkflowCommand) -> Result<()> {
    match command {
        WorkflowCommand::Ls => {
            for w in store.workflows()? {
                let mark = match (w.built_in, w.saved) {
                    (true, false) => " (built in)",
                    (true, true) => " (built in, changed here)",
                    _ => "",
                };
                outln!("{}{mark}: {}", w.name, w.summary());
            }
        }
        WorkflowCommand::Show { name } => outln!("{}", store.workflow(&name)?.text),
        WorkflowCommand::Set { name, text, file } => {
            let text = match file {
                Some(file) => text_file(&file)?,
                None => text.unwrap_or_default(),
            };
            let changed = store.set_workflow(&name, &text)?;
            let done = if changed { "saved" } else { "unchanged" };
            outln!("workflow {} {done}", name.trim());
        }
        WorkflowCommand::Rm { name } => {
            store.remove_workflow(&name)?;
            let name = name.trim();
            if store.workflows()?.iter().any(|w| w.name == name) {
                outln!("workflow {name} is back to the one nomd brings");
            } else {
                outln!("workflow {name} removed");
            }
        }
    }
    Ok(())
}
