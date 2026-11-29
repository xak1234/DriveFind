BEGIN;
CREATE TABLE roots(
 root TEXT PRIMARY KEY, enabled INTEGER NOT NULL DEFAULT 0, online INTEGER NOT NULL DEFAULT 0,
 serial INTEGER, items INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE folders(
 id INTEGER PRIMARY KEY, root TEXT NOT NULL REFERENCES roots(root), parent INTEGER REFERENCES folders(id) ON DELETE CASCADE,
 raw BLOB NOT NULL UNIQUE, folded TEXT NOT NULL, items INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX folders_parent ON folders(parent);
CREATE TABLE entries(
 id INTEGER PRIMARY KEY, folder INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
 raw BLOB NOT NULL, folded TEXT NOT NULL, kind INTEGER NOT NULL, UNIQUE(folder,raw)
);
CREATE INDEX entries_exact ON entries(folded);
CREATE VIRTUAL TABLE name_terms USING fts5(folded,content='entries',content_rowid='id',tokenize='trigram case_sensitive 1',detail=none,columnsize=0);
CREATE VIRTUAL TABLE folder_terms USING fts5(folded,content='folders',content_rowid='id',tokenize='trigram case_sensitive 1',detail=none,columnsize=0);
CREATE TRIGGER entries_insert AFTER INSERT ON entries BEGIN
 INSERT INTO name_terms(rowid,folded) VALUES(new.id,new.folded);
END;
CREATE TRIGGER entries_delete AFTER DELETE ON entries BEGIN
 INSERT INTO name_terms(name_terms,rowid,folded) VALUES('delete',old.id,old.folded);
END;
CREATE TRIGGER folders_insert AFTER INSERT ON folders BEGIN
 INSERT INTO folder_terms(rowid,folded) VALUES(new.id,new.folded);
END;
CREATE TRIGGER folders_delete AFTER DELETE ON folders BEGIN
 INSERT INTO folder_terms(folder_terms,rowid,folded) VALUES('delete',old.id,old.folded);
 UPDATE roots SET items=items-old.items WHERE root=old.root;
END;
CREATE TRIGGER folders_count AFTER UPDATE OF items ON folders BEGIN
 UPDATE roots SET items=items+new.items-old.items WHERE root=new.root;
END;
PRAGMA user_version=1;
COMMIT;
