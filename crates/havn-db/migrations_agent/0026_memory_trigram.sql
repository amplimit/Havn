-- Memory and skills search by trigram, as past chats (0009) and topic
-- pages (0024) are (issue #431). Their indexes split text on letters and
-- spaces, so a Chinese or Japanese sentence was one token and a word
-- inside it never matched. Trigrams match any substring of three
-- characters or more; shorter terms are matched with LIKE. The indexes
-- are rebuilt from the rows they had.
DROP TRIGGER memory_ai;
DROP TRIGGER memory_ad;
DROP TRIGGER memory_au;
DROP TABLE memory_fts;

CREATE VIRTUAL TABLE memory_fts USING fts5(
    key, value,
    content='memory',
    content_rowid='rowid',
    tokenize='trigram'
);

CREATE TRIGGER memory_ai AFTER INSERT ON memory BEGIN
    INSERT INTO memory_fts(rowid, key, value) VALUES (new.rowid, new.key, new.value);
END;

CREATE TRIGGER memory_ad AFTER DELETE ON memory BEGIN
    INSERT INTO memory_fts(memory_fts, rowid, key, value) VALUES('delete', old.rowid, old.key, old.value);
END;

CREATE TRIGGER memory_au AFTER UPDATE ON memory BEGIN
    INSERT INTO memory_fts(memory_fts, rowid, key, value) VALUES('delete', old.rowid, old.key, old.value);
    INSERT INTO memory_fts(rowid, key, value) VALUES (new.rowid, new.key, new.value);
END;

INSERT INTO memory_fts(memory_fts) VALUES('rebuild');

DROP TRIGGER skills_ai;
DROP TRIGGER skills_ad;
DROP TRIGGER skills_au;
DROP TABLE skills_fts;

CREATE VIRTUAL TABLE skills_fts USING fts5(
    name, description, body,
    content='skills_index',
    content_rowid='rowid',
    tokenize='trigram'
);

CREATE TRIGGER skills_ai AFTER INSERT ON skills_index BEGIN
    INSERT INTO skills_fts(rowid, name, description, body)
    VALUES (new.rowid, new.name, new.description, new.body);
END;

CREATE TRIGGER skills_ad AFTER DELETE ON skills_index BEGIN
    INSERT INTO skills_fts(skills_fts, rowid, name, description, body)
    VALUES('delete', old.rowid, old.name, old.description, old.body);
END;

CREATE TRIGGER skills_au AFTER UPDATE ON skills_index BEGIN
    INSERT INTO skills_fts(skills_fts, rowid, name, description, body)
    VALUES('delete', old.rowid, old.name, old.description, old.body);
    INSERT INTO skills_fts(rowid, name, description, body)
    VALUES (new.rowid, new.name, new.description, new.body);
END;

INSERT INTO skills_fts(skills_fts) VALUES('rebuild');
