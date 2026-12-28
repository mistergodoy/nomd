//! MCP server: the tracker as tools the agent calls.
//!
//! Every tool goes through the same `Store` operations, the single write
//! path (#13), as the CLI, which the agent uses without the tools. Refusals
//! (validation, constraints, triggers) come back as tool errors the agent
//! can read and act on. Ids are lenient (`12`, `"12"`, `"#12"`, and `item` /
//! `item_id` for `id`) because models get them wrong in those ways. Any
//! other parameter a tool does not have is refused by name, and nothing is
//! written (#318): dropped, what only it said would be lost behind an
//! answer of success.
//!
//! The tools are in a file per subject (`items`, `work`, `reading`, `rules`,
//! `topics`, `project`, `archive`), each with the parameters it takes. How a
//! call is served is in `call`, the session it works in in `session`, and what
//! comes related to an item in `related`. What a change does and says as the
//! CLI's is in `changes.rs`.
//!
//! The tools' annotations (#661) speak only of what a call writes in the
//! project, by the owner's decision (#805). `open_world_hint` is false in
//! every tool, those that ask an external judge included (`create_item`,
//! `start` or the first `show` of an item, for example): what goes to a
//! judge is listed in the README ("What leaves the machine"), and each
//! judge has its own switch. And `todo` and `show` are `read_only_hint`
//! though they record what the conversation was given: no item changes.
//! With `open_world_hint` true on a tool that writes, Codex would ask for
//! approval before each call of it, and `codex exec` would refuse it (#798).
//!
//! Besides the tools, it serves the handoff skill (`skill.rs`, #521) and the
//! project's workflows as prompts (`prompts`, #906).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, Mutex, MutexGuard};

use nomd_core::Store;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::{ServerHandler, ServiceExt, tool_handler};

use crate::harness::Harness;
use crate::owners::Owners;

mod archive;
mod call;
mod items;
mod project;
mod prompts;
mod reading;
mod related;
mod rules;
mod session;
mod topics;
mod work;

pub use reading::{SEARCH_LIMIT, SEARCH_MAX};

use session::Own;

#[derive(Clone)]
pub struct Nomd {
    state: Arc<Mutex<State>>,
    /// The guide, or a pointer to it when the SessionStart hook brings it.
    instructions: &'static str,
    /// The root of the project the server started in (`location::root`:
    /// outside git, the folder of the `.nomd`), whose settings say
    /// which nomd hooks are installed; where an archived markdown file goes
    /// back outside git.
    root: PathBuf,
    /// The database's file, as [`State::db`].
    db: PathBuf,
    /// The harness that runs the server (`--harness`): the sessions it
    /// opens are that harness's, and it guesses only among the ones that
    /// harness's hooks opened (#644).
    harness: Harness,
}

struct State {
    store: Store,
    /// The database's file, next to which compactions wait (#449).
    db: PathBuf,
    /// The folder the server started in.
    cwd: PathBuf,
    /// The folder the store's branch and worktree were last read from.
    at: PathBuf,
    /// The conversation (session and subagent) the instructions were last
    /// recorded for.
    instructed: Option<(i64, Option<String>)>,
    /// The sessions this server ends when it stops (#317): the one it
    /// started itself, with no hook to open one, and those an MCP server
    /// opened under the id a call's `_meta` named, this one or another,
    /// that it works in, however it came to them ([`State::enter`], #644),
    /// unless another server still works in them.
    own: BTreeMap<i64, Own>,
    /// The MCP servers that work in each session of the database
    /// (`owners`); `None` when its path has no folder.
    owners: Option<Owners>,
    /// The harness's id of the session of the last call, by the session it
    /// is: its compactions are looked for at each call (#449), without
    /// reading it again from the database.
    external_id: Option<(i64, String)>,
    /// This call opened its session, or reopened it: no SessionStart hook
    /// did, nor its maintenance (#539).
    opened: bool,
    /// What that maintenance found and cannot repair, for the next `todo`.
    attention: String,
    /// The sessions told that this server is older than the nomd installed
    /// ([`State::outdated`], #909).
    told_outdated: BTreeSet<i64>,
}

type ToolResult = Result<String, String>;

/// An error of the store as a tool's answer says it.
fn said(e: nomd_core::Error) -> String {
    e.to_string()
}

fn parse<T: FromStr<Err = nomd_core::Error>>(s: &str) -> Result<T, String> {
    s.trim().parse().map_err(said)
}

fn parse_all<T: FromStr<Err = nomd_core::Error>>(items: &[String]) -> Result<Vec<T>, String> {
    items.iter().map(|s| parse(s)).collect()
}

impl Nomd {
    /// The server, run by `harness`: whose start hook decides between the
    /// guide and a pointer to it in the instructions. `root`: the project's,
    /// from `cwd` (`location::root`).
    pub fn new(store: Store, db: PathBuf, cwd: PathBuf, root: PathBuf, harness: Harness) -> Self {
        let instructions = if harness.start_hook_installed(&root) {
            nomd_core::context::GUIDE_POINTER
        } else {
            nomd_core::context::GUIDE
        };
        Self {
            state: Arc::new(Mutex::new(State {
                store,
                owners: Owners::of(&db),
                db: db.clone(),
                // The store's location was read in `cwd` when it opened.
                at: cwd.clone(),
                cwd,
                instructed: None,
                own: BTreeMap::new(),
                external_id: None,
                opened: false,
                attention: String::new(),
                told_outdated: BTreeSet::new(),
            })),
            instructions,
            root,
            db,
            harness,
        }
    }

    /// The state, under its lock. A panic in an earlier call poisoned it
    /// (#255): what that call had under way was rolled back as it unwound, so
    /// the state goes on.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| {
            self.state.clear_poison();
            poisoned.into_inner()
        })
    }

    /// The root file references are from (#562): that of the worktree the
    /// call comes from, or outside git the project's.
    fn root_for(&self, s: &Store) -> PathBuf {
        let worktree = s.actor().worktree.as_ref();
        worktree.map_or_else(|| self.root.clone(), PathBuf::from)
    }

    fn holder(store: &Store) -> String {
        store.actor().holder()
    }
}

// ------------------------------------------------------------- parameters

/// Agents sometimes send ids as text (`"12"`, `"#12"`); accept them.
pub(crate) mod flex {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer};

    use crate::changes::choice_from_line;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Number(i64),
        Text(String),
    }

    fn parse<E: Error>(raw: Raw) -> Result<i64, E> {
        match raw {
            Raw::Number(n) => Ok(n),
            Raw::Text(s) => s
                .trim()
                .trim_start_matches('#')
                .parse()
                .map_err(|_| E::custom(format!("expected an item id (a number), got {s:?}"))),
        }
    }

    pub fn id<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        parse(Raw::deserialize(d)?)
    }

    pub fn opt_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
        Option::<Raw>::deserialize(d)?.map(parse).transpose()
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Ids {
        One(Raw),
        Many(Vec<Raw>),
    }

    /// A list of item ids, also given as one id or null.
    pub fn ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<i64>, D::Error> {
        match Option::<Ids>::deserialize(d)? {
            None => Ok(Vec::new()),
            Some(Ids::One(r)) => Ok(vec![parse(r)?]),
            Some(Ids::Many(v)) => v.into_iter().map(parse).collect(),
        }
    }

    /// A list of strings, also given as one string or null.
    pub fn strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
        Ok(match Option::<OneOrMany>::deserialize(d)? {
            None => Vec::new(),
            Some(OneOrMany::One(s)) => vec![s],
            Some(OneOrMany::Many(v)) => v,
        })
    }

    /// An alternative given as an object. A key it does not have is refused
    /// by name (#318).
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RawChoice {
        label: String,
        #[serde(default, alias = "description", alias = "means")]
        text: Option<String>,
        #[serde(default, alias = "defer", alias = "defers", alias = "waits")]
        wait: Option<Flag>,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum RawChoices {
        /// Read one by one ([`choice`]): an untagged enum would not say
        /// what is wrong in one.
        Many(Vec<serde_json::Value>),
        /// The list sent as JSON text, as models sometimes send arrays.
        Text(String),
    }

    /// A flag as models send it: true or false, or the word.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flag {
        Bool(bool),
        Text(String),
    }

    fn choice<E: Error>(raw: serde_json::Value) -> Result<nomd_core::Choice, E> {
        if let serde_json::Value::String(line) = &raw {
            return Ok(choice_from_line(line));
        }
        let RawChoice { label, text, wait } =
            serde_json::from_value(raw).map_err(|e| E::custom(format!("in choices: {e}")))?;
        let c = nomd_core::Choice::new(
            label.trim(),
            text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()),
        );
        Ok(match wait {
            Some(Flag::Bool(true)) => c.waiting(),
            Some(Flag::Text(t)) if t.trim().eq_ignore_ascii_case("true") => c.waiting(),
            _ => c,
        })
    }

    /// The alternatives for the owner (#554): objects with a label and a
    /// text, or lines `label: text`; also the list as JSON text, or null.
    pub fn choices<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<nomd_core::Choice>, D::Error> {
        match Option::<RawChoices>::deserialize(d)? {
            None => Ok(Vec::new()),
            Some(RawChoices::Many(v)) => v.into_iter().map(choice).collect(),
            Some(RawChoices::Text(t)) => match serde_json::from_str::<Vec<serde_json::Value>>(&t) {
                Ok(v) => v.into_iter().map(choice).collect(),
                Err(_) => Ok(vec![choice_from_line(&t)]),
            },
        }
    }
}

impl Nomd {
    /// Every tool, from the parts that define them.
    fn tool_router() -> ToolRouter<Self> {
        Self::item_tools()
            + Self::work_tools()
            + Self::reading_tools()
            + Self::archive_tools()
            + Self::project_tools()
            + Self::rule_tools()
            + Self::topic_tools()
    }
}

/// Every tool this server offers (name, description, input schema), sorted
/// by name: what `nomd web` documents.
pub(crate) fn tools() -> Vec<rmcp::model::Tool> {
    Nomd::tool_router().list_all()
}

// The instructions are the guide that also opens every session, or a
// pointer to it when the SessionStart hook brings it; the macro takes a
// literal only, so get_info is written here.
#[tool_handler]
impl ServerHandler for Nomd {
    /// The call, on a thread of its own (#314): a tool blocks, on a judge
    /// for seconds, and on the runtime's thread the server would read
    /// nothing meanwhile, not even the cancellation of this call.
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        let nomd = self.clone();
        let tool = request.name.clone();
        let runtime = tokio::runtime::Handle::current();
        let work = tokio::task::spawn_blocking(move || nomd.serve_call(&runtime, request, context));
        match work.await {
            Ok(answer) => answer,
            Err(e) => call::tool_error(format!(
                "internal error: nomd's work on {tool} ended without an answer ({e}). This is a \
                 bug in nomd; the server goes on. Check what it wrote before repeating the call"
            )),
        }
    }

    async fn list_skills(
        &self,
        _: Option<rmcp::model::PaginatedRequestParams>,
        _: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListSkillsResult, rmcp::ErrorData> {
        Ok(rmcp::model::ListSkillsResult::with_all_items(vec![
            crate::skill::entry(),
        ]))
    }

    async fn get_skill(
        &self,
        request: rmcp::model::GetSkillRequestParams,
        _: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::GetSkillResult, rmcp::ErrorData> {
        if request.uri != crate::skill::URI {
            return Err(rmcp::ErrorData::invalid_params(
                format!("no skill at {}", request.uri),
                None,
            ));
        }
        Ok(rmcp::model::GetSkillResult::new(crate::skill::entry()))
    }

    /// The skill's file, the one resource there is.
    async fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        _: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, rmcp::ErrorData> {
        use rmcp::model::{ReadResourceResult, ResourceContents};
        if request.uri != crate::skill::URI {
            return Err(rmcp::ErrorData::resource_not_found(
                format!("no resource at {}", request.uri),
                None,
            ));
        }
        let file = ResourceContents::text(crate::skill::text(), request.uri)
            .with_mime_type("text/markdown");
        Ok(ReadResourceResult::new(vec![file]).into())
    }

    async fn list_prompts(
        &self,
        _: Option<rmcp::model::PaginatedRequestParams>,
        _: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListPromptsResult, rmcp::ErrorData> {
        let prompts = self.read_apart(prompts::list).await?;
        Ok(rmcp::model::ListPromptsResult::with_all_items(prompts))
    }

    async fn get_prompt(
        &self,
        request: rmcp::model::GetPromptRequestParams,
        _: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::GetPromptResponse, rmcp::ErrorData> {
        let got = self
            .read_apart(move |s| prompts::get(s, &request.name))
            .await?;
        Ok(got.into())
    }

    fn get_info(&self) -> rmcp::model::ServerConfig {
        rmcp::model::ServerConfig::new(
            rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                // The Skills extension rides on resources.
                .enable_resources()
                .enable_skills()
                .build(),
        )
        .with_server_info(rmcp::model::Implementation::new("nomd", crate::VERSION))
        .with_instructions(self.instructions.to_string())
    }
}

/// Serves MCP on stdin/stdout until the client disconnects (closes stdin),
/// then ends the sessions no hook will: those an MCP server opened that this
/// one is the last to work in (#317, #644). Nothing else may write to stdout
/// while it runs.
pub fn serve(
    store: Store,
    db: PathBuf,
    cwd: PathBuf,
    root: PathBuf,
    harness: Harness,
) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let nomd = Nomd::new(store, db, cwd, root, harness);
    let served = runtime.block_on({
        let nomd = nomd.clone();
        async move {
            let service = match nomd.serve(rmcp::transport::stdio()).await {
                // The client went before it settled on a protocol, as the MCP
                // SDK's probe does: it asks `server/discover` of a process of
                // its own and closes it, on every start of DeepSeek Harness
                // (#793). Not a failure to exit with and print there.
                Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
                service => service?,
            };
            service.waiting().await?;
            anyhow::Ok(())
        }
    });
    // Dropping the runtime waits for the calls still under way, which the
    // service's end cancelled: they stop before their next write and go
    // into the session's log before it ends.
    drop(runtime);
    nomd.end_own_sessions();
    served
}
