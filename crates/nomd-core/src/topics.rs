//! The project's vocabulary of topics: the only values an item tag may
//! take. Each topic has a description saying what belongs under it, so the
//! agent picks one by reading them.
//!
//! Synonyms registered as different topics would split the search, so a
//! new topic (or alias) goes through three gates:
//!
//! 1. **Read the list first**: the caller passes the `topics_version` it got
//!    from [`Store::list_topics`]; any topic change since bumps it. For an
//!    alias of a topic that exists it may be left out (#369): the alias is
//!    compared with every topic here, and the version read before that
//!    stands for it.
//! 2. **Same name**: once normalized like the search (accents, plurals,
//!    stem), a name equal to an existing topic or alias is refused
//!    outright. So is a kind or status (`bugs`, `Decisões`, `em andamento`),
//!    compared without the stem (#368): the search's stemmer is Portuguese,
//!    and on the English kinds and statuses it refused Portuguese words
//!    that are no form of them (`dono` as `done`).
//! 3. **Close**: a name a typo away, one name containing the other, one
//!    named in the other's description, or descriptions sharing most of
//!    their words. Refused unless the caller says, for each close topic,
//!    why this one is different (`distinct_from`), which is kept.
//!
//! Gates 2 and 3 are lexical: synonyms with no word in common get past them. A
//! [`TopicJudge`] adds the meaning: a language model that says whether the new
//! topic is the same subject as an existing one (refused, like gate 2) or
//! related to some (added to gate 3). It runs before the write transaction (it
//! takes seconds) and the write checks the version again, for a new alias too:
//! a verdict on topics that changed meanwhile is not used. A caller whose
//! store others wait for (the MCP server's, one for every call, #535) asks it
//! with the store free: what to ask ([`Store::topic_ask`],
//! [`Store::topic_update_ask`]), the judge ([`TopicAsk::judge`]), the write
//! ([`Store::create_topic_with`], [`Store::update_topic_with`]). Without a
//! judge, or when it fails, the lexical gates still apply and the result
//! carries a note saying the semantic check did not run.
//!
//! What a name is compared by, and the topic a word stands for, is in `names`;
//! gates 2 and 3 in `gates`; the judge's in `meaning`.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, params};

use crate::store::Writer;
use crate::{Error, Result, Status, Store, db};

mod gates;
mod meaning;
mod names;

pub(crate) use gates::aliases;
pub use meaning::{NoJudge, TopicAsk, TopicJudge, TopicReading, Verdict};
pub use names::slug;
pub(crate) use names::{resolve_filter, resolve_tag};

use gates::{
    Known, check_close, check_description, check_reasons, description_terms, known, new_aliases,
    refuse_same_name,
};
use names::{checked_slug, reserved};

/// The topic `nomd import-md` tags what it brings in with (migration 0006).
/// It marks where an item came from, not what it is about, so the semantic
/// judge never compares with it: any new subject would look related to
/// "items still to sort" (#31). [`Store::merge_topic`] refuses it either way
/// (#370): merged, the next import would tag with another subject.
pub const IMPORTED: &str = "imported";
/// Topics per project: past this, merge before adding.
pub const MAX_TOPICS: usize = 40;
/// Tags per item.
pub const MAX_TAGS_PER_ITEM: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    pub name: String,
    pub description: String,
    pub aliases: Vec<String>,
    /// Items tagged with it, by status (archived ones left out).
    pub counts: BTreeMap<Status, i64>,
}

#[derive(Debug, Clone, Default)]
pub struct NewTopic {
    pub name: String,
    pub description: String,
    pub aliases: Vec<String>,
    /// For each close topic the core named: why this one is different.
    pub distinct_from: Vec<(String, String)>,
    /// `topics_version` from the last [`Store::list_topics`].
    pub seen_version: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct TopicPatch {
    pub description: Option<String>,
    /// Two spellings of one slug (`Manual`, `manual`) are one alias, here
    /// and in `remove_aliases` (#373).
    pub add_aliases: Vec<String>,
    pub remove_aliases: Vec<String>,
    /// As in [`NewTopic`], when the new description is close to another topic.
    pub distinct_from: Vec<(String, String)>,
    /// Required with a new description. With new aliases alone, optional:
    /// given, it must be the current one; left out, the version read before
    /// the checks takes its place, and the write is refused if the topics
    /// changed since (#369).
    pub seen_version: Option<i64>,
}

impl TopicPatch {
    /// The new description, as it is stored, if there is one, once what can
    /// be checked without the topics is.
    fn checked_description(&self) -> Result<Option<String>> {
        let description = self
            .description
            .as_deref()
            .map(check_description)
            .transpose()?;
        check_reasons(&self.distinct_from)?;
        Ok(description)
    }
}

/// Refuses a new item with more topics than it takes.
pub(crate) fn check_how_many(topics: usize) -> Result<()> {
    if topics > MAX_TAGS_PER_ITEM {
        return Err(Error::invalid(format!(
            "{topics} topics given: an item is about one to {MAX_TAGS_PER_ITEM} subjects"
        )));
    }
    Ok(())
}

/// A result and, when the semantic check did not run, why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged<T> {
    pub value: T,
    pub note: Option<String>,
}

/// The refusal of a name no topic has.
fn no_topic(name: &str) -> Error {
    Error::invalid(format!("no topic '{name}'"))
}

fn version(conn: &Connection) -> Result<i64> {
    Ok(conn
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'topics_version'",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

fn check_seen(conn: &Connection, seen: Option<i64>) -> Result<()> {
    let current = version(conn)?;
    if seen != Some(current) {
        return Err(Error::invalid(format!(
            "read the current topics first: call list_topics (topics_version is {current}), \
             check that none of them already covers this subject, then retry with \
             seen_version = {current}. Each topic created or changed moves the version on: \
             make these calls one at a time, not in parallel"
        )));
    }
    Ok(())
}

impl Writer<'_> {
    fn bump_topics(&self) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES ('topics_version', '1')
             ON CONFLICT(key) DO UPDATE SET value = CAST(value AS INTEGER) + 1",
            [],
        )?;
        Ok(())
    }

    fn insert_alias(&self, alias: &str, topic: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO topic_aliases(alias, topic) VALUES (?1, ?2)",
            params![alias, topic],
        )?;
        self.changed("topic", topic, "alias", None, Some(alias))
    }

    fn remove_alias(&self, alias: &str, topic: &str) -> Result<()> {
        let n = self.conn.execute(
            "DELETE FROM topic_aliases WHERE alias = ?1 AND topic = ?2",
            params![alias, topic],
        )?;
        if n == 0 {
            return Err(Error::invalid(format!(
                "'{alias}' is not an alias of '{topic}'"
            )));
        }
        self.changed("topic", topic, "alias", Some(alias), None)
    }

    /// Gives `topic` the description `new`; its distinctions stay where
    /// `distinctions` has none. Replaced, the ones before are kept in their
    /// own event (#858).
    fn describe_topic(&self, topic: &Known, new: &str, distinctions: Option<&str>) -> Result<()> {
        let before: Option<String> = self.conn.query_row(
            "SELECT distinctions FROM topics WHERE name = ?1",
            [&topic.name],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "UPDATE topics SET description = ?1,
                    distinctions = coalesce(?2, distinctions),
                    updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
              WHERE name = ?3",
            params![new, distinctions, topic.name],
        )?;
        self.changed(
            "topic",
            &topic.name,
            "description",
            Some(&topic.description),
            Some(new),
        )?;
        if distinctions.is_some() && distinctions != before.as_deref() {
            self.changed(
                "topic",
                &topic.name,
                "distinctions",
                before.as_deref(),
                distinctions,
            )?;
        }
        Ok(())
    }
}

impl Store {
    /// Every topic, with its aliases and item counts, and the
    /// `topics_version` to pass back when creating one. The version is read
    /// before the list (#414): a topic another process writes in between
    /// leaves an old version, which `check_seen` refuses, never a list
    /// without it under the version that has it.
    pub fn list_topics(&self) -> Result<(i64, Vec<Topic>)> {
        let conn = self.connection();
        let version = version(conn)?;
        let mut counts: BTreeMap<String, BTreeMap<Status, i64>> = BTreeMap::new();
        let mut stmt = conn.prepare(
            "SELECT t.name, i.status, count(*) FROM tags t JOIN items i ON i.id = t.item_id
              WHERE i.archived = 0 GROUP BY 1, 2",
        )?;
        for r in stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Status>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })? {
            let (name, status, n) = r?;
            counts.entry(name).or_default().insert(status, n);
        }
        let topics = known(conn)?
            .into_iter()
            .map(|k| Topic {
                counts: counts.remove(&k.name).unwrap_or_default(),
                aliases: k.slugs[1..].to_vec(),
                name: k.name,
                description: k.description,
            })
            .collect();
        Ok((version, topics))
    }

    /// Registers a topic after the checks in the module docs. Returns its
    /// name (as a slug), and a note when the semantic check did not run.
    pub fn create_topic(
        &mut self,
        new: NewTopic,
        judge: &dyn TopicJudge,
    ) -> Result<Judged<String>> {
        let reading = self.topic_ask(&new)?.judge(judge)?;
        self.create_topic_with(new, &reading)
    }

    /// The first step of [`Store::create_topic`]: what to ask the judge of
    /// `new`, once the lexical checks let it through.
    pub fn topic_ask(&self, new: &NewTopic) -> Result<TopicAsk> {
        let name = checked_slug(&new.name, "topic name")?;
        if let Some(r) = reserved(&name) {
            return Err(Error::invalid(format!(
                "'{name}' repeats '{r}', a kind or status: items already have that field \
                 (list_items filters by kind and status)"
            )));
        }
        let description = check_description(&new.description)?;
        check_reasons(&new.distinct_from)?;

        // Before asking the judge (seconds): what the lexical checks refuse
        // anyway, without a semantic verdict to add.
        let all = known(self.connection())?;
        check_seen(self.connection(), new.seen_version)?;
        if all.len() >= MAX_TOPICS {
            return Err(Error::invalid(format!(
                "this project already has {MAX_TOPICS} topics: merge close ones \
                 (merge_topic) before adding another"
            )));
        }
        let pool: Vec<&Known> = all.iter().collect();
        refuse_same_name(&name, &pool)?;
        let aliases = new_aliases(&new.aliases, &name, &all)?;

        Ok(TopicAsk {
            name,
            own_description: description.clone(),
            description: Some(description),
            aliases,
            others: all,
            seen: new.seen_version.unwrap_or_default(),
        })
    }

    /// The last step of [`Store::create_topic`]: the write, with what the
    /// judge read. The checks run again: the topics may have changed since.
    pub fn create_topic_with(
        &mut self,
        new: NewTopic,
        reading: &TopicReading,
    ) -> Result<Judged<String>> {
        let name = slug(&new.name);
        let description = check_description(&new.description)?;
        check_reasons(&new.distinct_from)?;
        let name = self.write(|w| {
            check_seen(w.conn, new.seen_version)?;
            let all = known(w.conn)?;
            let desc = description_terms(&name, &description);
            let others: Vec<&Known> = all.iter().collect();
            let distinctions =
                check_close(&name, &desc, &others, &new.distinct_from, &reading.semantic)?;
            let aliases = new_aliases(&new.aliases, &name, &all)?;
            w.conn.execute(
                "INSERT INTO topics(name, description, distinctions) VALUES (?1, ?2, ?3)",
                params![name, description, distinctions],
            )?;
            w.event("topic", &name, "create", None, None, Some(&description))?;
            if let Some(d) = &distinctions {
                w.changed("topic", &name, "distinctions", None, Some(d))?;
            }
            for a in &aliases {
                w.insert_alias(a, &name)?;
            }
            w.bump_topics()?;
            Ok(name)
        })?;
        Ok(Judged {
            value: name,
            note: reading.note.clone(),
        })
    }

    /// Changes a topic's description or aliases. Returns whether anything
    /// changed, and a note when the semantic check did not run.
    pub fn update_topic(
        &mut self,
        name: &str,
        patch: TopicPatch,
        judge: &dyn TopicJudge,
    ) -> Result<Judged<bool>> {
        let reading = self.topic_update_ask(name, &patch)?.judge(judge)?;
        self.update_topic_with(name, patch, &reading)
    }

    /// The first step of [`Store::update_topic`]: what to ask the judge, the
    /// new description against the other topics, and each new alias, once
    /// the lexical checks let them through.
    pub fn topic_update_ask(&self, name: &str, patch: &TopicPatch) -> Result<TopicAsk> {
        let name = slug(name);
        let description = patch.checked_description()?;
        // What the aliases are checked against. Read before the topics: one
        // created between the two reads leaves the version old, and the
        // write refuses.
        let seen = match patch.seen_version {
            Some(v) => v,
            None => version(self.connection())?,
        };
        let mut all = known(self.connection())?;
        let Some(at) = all.iter().position(|k| k.name == name) else {
            return Err(no_topic(&name));
        };
        if !patch.add_aliases.is_empty() {
            check_seen(self.connection(), Some(seen))?;
        }
        let changed = description.clone().filter(|d| *d != all[at].description);
        if changed.is_some() {
            check_seen(self.connection(), patch.seen_version)?;
        }
        let aliases = new_aliases(&patch.add_aliases, &name, &all)?;
        let current = all.remove(at);
        Ok(TopicAsk {
            name,
            own_description: description.unwrap_or(current.description),
            description: changed,
            aliases,
            others: all,
            seen,
        })
    }

    /// The last step of [`Store::update_topic`]: the write, with what the
    /// judge read, refused if the topics changed since.
    pub fn update_topic_with(
        &mut self,
        name: &str,
        patch: TopicPatch,
        reading: &TopicReading,
    ) -> Result<Judged<bool>> {
        let name = slug(name);
        let description = patch.checked_description()?;
        let changed = self.write(|w| {
            let all = known(w.conn)?;
            let Some(cur) = all.iter().find(|k| k.name == name) else {
                return Err(no_topic(&name));
            };
            if !patch.add_aliases.is_empty() {
                check_seen(w.conn, Some(reading.seen))?;
            }
            let mut changed = false;
            if let Some(d) = description.filter(|d| *d != cur.description) {
                check_seen(w.conn, patch.seen_version)?;
                let desc = description_terms(&cur.slugs.join(" "), &d);
                let others: Vec<&Known> = all.iter().filter(|k| k.name != name).collect();
                let distinctions = check_close(
                    &name,
                    &desc,
                    &others,
                    &patch.distinct_from,
                    &reading.semantic,
                )?;
                w.describe_topic(cur, &d, distinctions.as_deref())?;
                changed = true;
            }
            // Each slug once, as the aliases added: removed twice, the
            // second found none and refused the request.
            let mut removed = BTreeSet::new();
            for a in &patch.remove_aliases {
                let a = slug(a);
                if removed.insert(a.clone()) {
                    w.remove_alias(&a, &name)?;
                    changed = true;
                }
            }
            for a in new_aliases(&patch.add_aliases, &name, &all)? {
                w.insert_alias(&a, &name)?;
                changed = true;
            }
            if changed {
                w.bump_topics()?;
            }
            Ok(changed)
        })?;
        Ok(Judged {
            value: changed,
            note: reading.note.clone(),
        })
    }

    /// Merges `from` into `into`: its items get `into`, and `from` (with
    /// its aliases) becomes an alias of `into`. Returns how many items
    /// were retagged. [`IMPORTED`] is refused on both sides (#370): as
    /// `from`, the next import would tag with `into`, its items still to sort
    /// mixed with the sorted ones; as `into`, a subject would become an alias
    /// of a topic the judge never compares with.
    pub fn merge_topic(&mut self, from: &str, into: &str) -> Result<usize> {
        let (from, into) = (slug(from), slug(into));
        if from == into {
            return Err(Error::invalid("merge a topic into a different one"));
        }
        if from == IMPORTED || into == IMPORTED {
            return Err(Error::invalid(format!(
                "'{IMPORTED}' is not a subject: it marks what nomd import-md brought in, still \
                 to sort, so it cannot be merged; to sort an item, change its tags"
            )));
        }
        self.write(|w| {
            for t in [&from, &into] {
                let exists: bool = w.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM topics WHERE name = ?1)",
                    [t],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err(no_topic(t));
                }
            }
            // Where the merge's events begin, kept in its last one: a tag
            // the session changed right before is no part of it (#756).
            let first: i64 =
                w.conn
                    .query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM events", [], |r| {
                        r.get(0)
                    })?;
            let items: Vec<i64> = db::rows(
                w.conn,
                "SELECT item_id FROM tags WHERE name = ?1 ORDER BY item_id",
                [&from],
                |r| r.get(0),
            )?;
            for &id in &items {
                w.take_tag_off(id, &from)?;
                w.put_tag(id, &into)?;
            }
            w.conn.execute(
                "UPDATE topic_aliases SET topic = ?1 WHERE topic = ?2",
                params![into, from],
            )?;
            w.conn
                .execute("DELETE FROM topics WHERE name = ?1", [&from])?;
            w.event(
                "topic",
                &from,
                "delete",
                Some("merged_into"),
                Some(&first.to_string()),
                Some(&into),
            )?;
            w.insert_alias(&from, &into)?;
            w.bump_topics()?;
            Ok(items.len())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// #414: a topic another process writes while the list is read, at
    /// whichever step of the reading, is in the list or leaves it with a
    /// version `create_topic` refuses.
    #[test]
    fn a_topic_written_while_the_list_is_read_is_in_it_or_makes_it_old() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, crate::Actor::default()).unwrap();
        let other = Arc::new(Mutex::new(Connection::open(&db).unwrap()));
        let (mut inside, mut missed) = (0, 0);
        for step in 0.. {
            assert!(step < 10_000, "the reading does not end");
            let name = format!("t{step}");
            let (conn, new, mut n) = (other.clone(), name.clone(), 0);
            let written = Arc::new(Mutex::new(false));
            let done = written.clone();
            s.connection_mut()
                .progress_handler(
                    1,
                    Some(move || {
                        if n == step {
                            conn.lock()
                                .unwrap()
                                .execute_batch(&format!(
                                    "BEGIN;
                                     INSERT INTO topics(name, description) VALUES ('{new}', '{new}, written meanwhile');
                                     INSERT INTO meta(key, value) VALUES ('topics_version', '1')
                                       ON CONFLICT(key) DO UPDATE SET value = value + 1;
                                     COMMIT;"
                                ))
                                .unwrap();
                            *done.lock().unwrap() = true;
                        }
                        n += 1;
                        false
                    }),
                )
                .unwrap();
            let (seen, topics) = s.list_topics().unwrap();
            s.connection_mut()
                .progress_handler(0, None::<fn() -> bool>)
                .unwrap();
            if !*written.lock().unwrap() {
                break;
            }
            inside += 1;
            if !topics.iter().any(|t| t.name == name) {
                missed += 1;
                assert!(check_seen(s.connection(), Some(seen)).is_err(), "{step}");
            }
            // The same list at each step.
            other
                .lock()
                .unwrap()
                .execute("DELETE FROM topics WHERE name = ?1", [&name])
                .unwrap();
        }
        assert!(inside > 0 && missed > 0, "{inside} {missed}");
    }
}
