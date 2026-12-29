//! The newest nomd that opened the database (#909), kept in `meta`. With the
//! same schema an older and a newer nomd work side by side, so a server left
//! running from before an upgrade has nothing else to tell it by; a newer
//! schema closes the database to it ([`Store::check_version`]).
//!
//! Which nomd counts is the binary's to say: a development build does not
//! record itself.

use super::Store;
use crate::{Result, db};

/// The key of `meta` with the version, as `0.4.1`.
const NEWEST: &str = "newest_nomd";

impl Store {
    /// Notes that nomd `version` opened the database, if none newer did. It
    /// writes only when it is the newest yet: a read, on every other open. One
    /// that another connection records after that read is compared too, not
    /// written over.
    pub fn record_nomd(&mut self, version: &str) -> Result<()> {
        self.check_atomic()?;
        loop {
            let newest = db::meta(&self.conn, NEWEST)?;
            if newest
                .as_deref()
                .is_some_and(|n| parts(version) <= parts(n))
            {
                return Ok(());
            }
            db::meanwhile("newest read");
            if db::replace_meta(&self.conn, NEWEST, newest.as_deref(), version)? {
                return Ok(());
            }
        }
    }

    /// The newest nomd that opened the database, if newer than `version`.
    pub fn newer_nomd(&self, version: &str) -> Result<Option<String>> {
        let newest = db::meta(&self.conn, NEWEST)?;
        Ok(newest.filter(|n| parts(n) > parts(version)))
    }
}

/// The numbers of a version, to compare; a pre-release counts as its release.
/// `None`, lower than any, when it is not one.
fn parts(version: &str) -> Option<Vec<u64>> {
    let release = version.split(['-', '+']).next()?;
    release.split('.').map(|n| n.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Actor;

    #[test]
    fn the_newest_nomd_stays_recorded() {
        let mut s = Store::open_in_memory(Actor::default()).unwrap();
        assert_eq!(s.newer_nomd("0.4.1").unwrap(), None);
        s.record_nomd("0.9.0").unwrap();
        // By number, not as text; an older one does not take its place.
        s.record_nomd("0.10.0").unwrap();
        s.record_nomd("0.9.1").unwrap();
        assert_eq!(s.newer_nomd("0.9.1").unwrap().as_deref(), Some("0.10.0"));
        assert_eq!(s.newer_nomd("0.10.0").unwrap(), None);
        assert_eq!(s.newer_nomd("1.0.0").unwrap(), None);
        // What is not a version is older than any, and is replaced.
        db::set_meta(&s.conn, NEWEST, Some("?")).unwrap();
        assert_eq!(s.newer_nomd("0.1.0").unwrap(), None);
        s.record_nomd("0.1.0").unwrap();
        assert_eq!(s.newer_nomd("0.0.9").unwrap().as_deref(), Some("0.1.0"));
    }
}
