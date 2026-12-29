//! The script of a refactoring round (#904): what its agents look for, how
//! the round goes and how each refactoring is shown to change nothing.
//! `nomd round open --kind refactor` prints it, and `nomd round guide` again
//! after a cut. It is text of the program, not of the database: a round
//! opened before a correction to it is read with the correction.

use nomd_core::rounds::{Round, RoundKind};

/// The script of round `r`, its commands with its numbers; `None` for a
/// review round, which has none.
pub(super) fn guide(r: &Round) -> Option<String> {
    match r.kind {
        RoundKind::Review => None,
        RoundKind::Refactor => Some(
            REFACTOR
                .replace("{round}", &r.id.to_string())
                .replace("{item}", &r.item_id.to_string()),
        ),
    }
}

const REFACTOR: &str = "\
Refactoring round {round}, for #{item}. No behavior changes: same output, exit codes, files, \
stored data and messages. A defect found on the way is added as a bug (\"kind\": \"bug\") and \
fixed apart, never inside a refactoring.

What to look for (the category of the candidate):
- duplication: the same logic in two places, which must change together;
- size: a module or a function that does several things, and where it divides;
- naming: a name or a type that no longer says what it is;
- dead-code: what nothing uses, a parameter always given the same value, a field no one reads.

1. Find. Share the modules out, one finder per module, and add each candidate as it is found:
   nomd round add {round} --as <name>   (JSON on the standard input: nomd round add --help)
   One candidate is one small commit: divide what is bigger. `unit`: the module; `files`; \
`category`; `body`: what to change; `evidence`: the places (file:line) and the measure (lines, \
copies, callers); `severity`: what leaving it costs (most are low or medium).
2. Check. Agents other than the finders read the code again, a batch each. A batch keeps a \
module's candidates together: small modules share one, and a module with more than --size \
(default 8) is split:
   nomd round batch {round}
   nomd round next {round} --as <name>
   nomd round verdict <C> confirmed|refuted|uncertain --note \"...\" --as <name>
   nomd round verdict <C> duplicate --of <C>|--item <item> --note \"...\" --as <name>
   Confirmed: it is true, worth its commit, and can be done with no change of behavior. A matter \
of taste is refuted.
3. Promote. The confirmed tasks and debts become items under #{item}:
   nomd round promote {round} --dry-run
   nomd round promote {round}
   nomd round summary {round}   (record it as a note)
   nomd round close {round}
4. Refactor, one item at a time: nomd start <item>, the change, every check the project's CI runs \
passing, one commit, then its status. Never two at once in the same files.
5. Prove that nothing changed. Tests check only what someone thought of: also run the program \
from before and the one from after on the same inputs, wrong ones included, and compare output, \
exit codes, files and stored data. Run the old one against itself first: what differs there \
(times, order) does not count. Compare the cost too. Repeat it with the last commit, then close \
#{item}.

After a cut, nothing is lost: `nomd round status {round}` says where the round stands, `nomd show \
{item}` which items are left, and `nomd round guide {round}` prints this again.
";
