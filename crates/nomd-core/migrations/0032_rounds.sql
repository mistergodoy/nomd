-- Review rounds by agents (#431, decision #434): what a round's reviewers
-- find waits here, in tables of its own, until it is checked and promoted.
-- A candidate is never an item: the to-do list, the context, the search,
-- the judges and the export read the items only, so nothing of a round
-- reaches a conversation that is not in it, with no filter to keep in
-- every query. Promotion makes the confirmed ones items, through the same
-- write as any other item, and keeps the item's id on the candidate: a
-- promotion run again skips it. A closed round is kept: the record of what
-- was looked at, refuted and promoted (`nomd round`, `nomd_core::rounds`).

-- One round: the work it is for (the review task), when it was opened and
-- closed, by whom.
CREATE TABLE rounds (
  id        INTEGER PRIMARY KEY,
  item_id   INTEGER NOT NULL REFERENCES items(id),
  title     TEXT NOT NULL CHECK (length(trim(title)) > 0),
  opened_by TEXT NOT NULL,
  opened_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  closed_at TEXT
);

-- The batches the candidates are checked in (`round batch`), each
-- reserved by the reviewer that takes it (`round next --as`): `holder`
-- names it, as the reviewer gave it, with when it took the batch.
CREATE TABLE round_batches (
  id       INTEGER PRIMARY KEY,
  round_id INTEGER NOT NULL REFERENCES rounds(id),
  label    TEXT NOT NULL,
  holder   TEXT,
  taken_at TEXT,
  CHECK ((holder IS NULL) = (taken_at IS NULL))
);
CREATE INDEX round_batches_round ON round_batches(round_id);

-- A finding (or a lead: something to look into, `lead`) as its reviewer
-- wrote it, then the verdict of whoever checked it: confirmed, refuted,
-- uncertain, or a duplicate of another candidate (`duplicate_of`) or of an
-- item already recorded (`duplicate_item`). `item_id`: the item it became.
CREATE TABLE round_candidates (
  id             INTEGER PRIMARY KEY,
  round_id       INTEGER NOT NULL REFERENCES rounds(id),
  kind           TEXT NOT NULL CHECK (kind IN ('task','debt','decision','note','bug')),
  lead           INTEGER NOT NULL DEFAULT 0 CHECK (lead IN (0,1)),
  title          TEXT NOT NULL CHECK (length(trim(title)) > 0),
  body           TEXT,
  severity       TEXT NOT NULL CHECK (severity IN ('critical','high','medium','low','info')),
  category       TEXT,
  confidence     TEXT CHECK (confidence IN ('high','medium','low')),
  evidence       TEXT,
  scenario       TEXT,
  unit           TEXT,
  added_by       TEXT NOT NULL,
  added_at       TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  batch_id       INTEGER REFERENCES round_batches(id),
  verdict        TEXT CHECK (verdict IN ('confirmed','refuted','uncertain','duplicate')),
  verdict_note   TEXT,
  verdict_by     TEXT,
  verdict_at     TEXT,
  duplicate_of   INTEGER REFERENCES round_candidates(id),
  duplicate_item INTEGER REFERENCES items(id),
  item_id        INTEGER UNIQUE REFERENCES items(id),
  CHECK ((verdict IS NULL) = (verdict_at IS NULL)),
  CHECK ((verdict IS NULL) = (verdict_by IS NULL)),
  CHECK (coalesce(verdict, '') = 'duplicate'
         OR (duplicate_of IS NULL AND duplicate_item IS NULL)),
  CHECK (coalesce(verdict, '') <> 'duplicate'
         OR ((duplicate_of IS NULL) <> (duplicate_item IS NULL))),
  CHECK (duplicate_of IS NULL OR duplicate_of <> id),
  CHECK (item_id IS NULL OR coalesce(verdict, '') = 'confirmed')
);
CREATE INDEX round_candidates_round ON round_candidates(round_id);
CREATE INDEX round_candidates_batch ON round_candidates(batch_id);

-- What a candidate points at: the files it is about (`file`), the topics
-- its writer suggests (`tag`), the items it cites (`item`, linked as
-- related once promoted), the candidates of its round it bears on
-- (`candidate`, the same between the items) and the items the judge may
-- read as the same thing that are not (`not_same_as`). Ids as text.
CREATE TABLE round_refs (
  candidate INTEGER NOT NULL REFERENCES round_candidates(id),
  kind      TEXT NOT NULL CHECK (kind IN ('file','tag','item','candidate','not_same_as')),
  value     TEXT NOT NULL CHECK (length(trim(value)) > 0),
  PRIMARY KEY (candidate, kind, value)
) WITHOUT ROWID;
