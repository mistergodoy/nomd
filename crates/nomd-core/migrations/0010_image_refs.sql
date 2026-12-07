-- An item's images: a reference of kind 'image' whose value is the name of
-- a file in files/, next to the database (`nomd attach`). The body names
-- it as ![alt](name); the web page shows it, the context injects only the
-- text. SQLite cannot change a CHECK in place: the table is rebuilt with
-- the same rows and index.
CREATE TABLE refs_new (
  item_id INTEGER NOT NULL REFERENCES items(id),
  kind    TEXT NOT NULL CHECK (kind IN ('file','commit','url','image')),
  value   TEXT NOT NULL CHECK (length(trim(value)) > 0),
  PRIMARY KEY (item_id, kind, value)
) WITHOUT ROWID;
INSERT INTO refs_new(item_id, kind, value) SELECT item_id, kind, value FROM refs;
DROP TABLE refs;
ALTER TABLE refs_new RENAME TO refs;
CREATE INDEX refs_value ON refs(kind, value);
