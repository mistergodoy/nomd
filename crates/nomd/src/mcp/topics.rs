//! Topics, the project's vocabulary.

use nomd_core::render;
use nomd_core::topics::{NewTopic, TopicPatch};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{schemars, tool, tool_router};
use serde::Deserialize;

use super::related::with_note;
use super::{Nomd, ToolResult};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateTopic {
    /// Short name; written as a slug (lowercase, no accents, words joined by '-').
    name: String,
    /// What belongs under this topic, with its synonyms (they help catch duplicates).
    description: String,
    /// Other names for the same topic: a tag written with one is stored as the topic.
    #[serde(default)]
    aliases: Vec<String>,
    /// Only when a previous call said the topic is close to existing ones:
    /// for each of them, why this one is different.
    #[serde(default)]
    distinct_from: std::collections::BTreeMap<String, String>,
    /// topics_version from your last list_topics: proof you read the current list.
    #[serde(default)]
    seen_version: Option<i64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateTopic {
    name: String,
    /// New description (needs seen_version, and distinct_from if it becomes
    /// close to another topic).
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    add_aliases: Vec<String>,
    #[serde(default)]
    remove_aliases: Vec<String>,
    #[serde(default)]
    distinct_from: std::collections::BTreeMap<String, String>,
    /// topics_version from your last list_topics: required with description.
    #[serde(default)]
    seen_version: Option<i64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct MergeTopic {
    /// Topic that goes away (it becomes an alias of `into`).
    from: String,
    /// Topic that stays and gets its items.
    into: String,
}

#[tool_router(router = topic_tools, vis = "pub(super)")]
impl Nomd {
    #[tool(
        description = "The project's topics: the only values item tags take. Each has a description of what belongs under it, aliases and item counts by status. Read it before tagging; filter items by topic with list_items.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn list_topics(&self) -> ToolResult {
        self.with(false, |s| {
            let (version, topics) = s.list_topics()?;
            Ok(render::topic_list(version, &topics))
        })
    }

    #[tool(
        description = "Register a new topic, only when no existing one fits (call list_topics first and pass its topics_version as seen_version). Refused when it is the same as or close to an existing topic, by name or by meaning (a language model compares it with the descriptions; takes a few seconds): synonyms as separate topics split the search.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn create_topic(&self, Parameters(p): Parameters<CreateTopic>) -> ToolResult {
        let new = NewTopic {
            name: p.name,
            description: p.description,
            aliases: p.aliases,
            distinct_from: p.distinct_from.into_iter().collect(),
            seen_version: p.seen_version,
        };
        // The judge outside the lock (#535); the write checks the topics
        // again.
        let ask = self.with(false, |s| s.topic_ask(&new))?;
        let reading = ask
            .judge(crate::topic_judge::from_env().as_ref())
            .map_err(|e| e.to_string())?;
        let created = self.with(true, |s| s.create_topic_read(new, &reading))?;
        Ok(with_note(
            format!("created topic {}", created.value),
            created.note,
        ))
    }

    #[tool(
        description = "Change a topic's description or aliases.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn update_topic(&self, Parameters(p): Parameters<UpdateTopic>) -> ToolResult {
        let patch = TopicPatch {
            description: p.description,
            add_aliases: p.add_aliases,
            remove_aliases: p.remove_aliases,
            distinct_from: p.distinct_from.into_iter().collect(),
            seen_version: p.seen_version,
        };
        let name = p.name;
        let ask = self.with(false, |s| s.topic_update_ask(&name, &patch))?;
        let reading = ask
            .judge(crate::topic_judge::from_env().as_ref())
            .map_err(|e| e.to_string())?;
        let updated = self.with(true, |s| s.update_topic_read(&name, patch, &reading))?;
        let text = if updated.value {
            format!("updated topic {name}")
        } else {
            format!("{name}: nothing changed")
        };
        Ok(with_note(text, updated.note))
    }

    #[tool(
        description = "Merge two topics that mean the same: the items of `from` move to `into`, and `from` becomes an alias of `into`.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    fn merge_topic(&self, Parameters(p): Parameters<MergeTopic>) -> ToolResult {
        let n = self.with(true, |s| s.merge_topic(&p.from, &p.into))?;
        Ok(format!(
            "merged {} into {} ({n} item(s) retagged)",
            p.from, p.into
        ))
    }
}
