-- What a round looks for (#904): `review`, findings about the code, or
-- `refactor`, what to refactor in it. A refactoring round goes as a review
-- round does; its candidates are debts unless said otherwise, and the work
-- it promotes goes under the item the round is for (`nomd_core::rounds`).
ALTER TABLE rounds ADD COLUMN kind TEXT NOT NULL DEFAULT 'review'
  CHECK (kind IN ('review','refactor'));
