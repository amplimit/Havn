-- Keyword search only (issue #428): every search over memory and skills
-- is FTS5 keyword search, and nothing writes or reads vectors any more.
-- Drops the embedding columns 0005 and 0006 added; the facts and skills
-- in their rows are kept. No index or trigger refers to these columns.

ALTER TABLE memory DROP COLUMN embedding;
ALTER TABLE memory DROP COLUMN embedding_dim;
ALTER TABLE skills_index DROP COLUMN embedding;
ALTER TABLE skills_index DROP COLUMN embedding_dim;
