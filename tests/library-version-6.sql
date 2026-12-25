-- A made-up library as Snaps 98c6846 left it (schema version 6), for the test that a user's own
-- opens as it is. @DIR@ is the folder the test puts it in.
PRAGMA foreign_keys = OFF;
BEGIN TRANSACTION;
CREATE TABLE album_pictures (
        album INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
        picture INTEGER NOT NULL REFERENCES pictures(id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        PRIMARY KEY (album, picture)
    );
INSERT INTO "album_pictures" VALUES(1,1,1);
INSERT INTO "album_pictures" VALUES(1,2,2);
INSERT INTO "album_pictures" VALUES(1,3,3);
CREATE TABLE albums (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, created INTEGER, folder TEXT);
INSERT INTO "albums" VALUES(1,'Trip',1798160433,'@DIR@/Pictures');
CREATE TABLE folders (path TEXT PRIMARY KEY, mtime INTEGER NOT NULL);
INSERT INTO "folders" VALUES('@DIR@/Pictures',1798160433);
INSERT INTO "folders" VALUES('@DIR@/Pictures/2024',1798160433);
CREATE TABLE picture_tags (
        picture INTEGER NOT NULL REFERENCES pictures(id) ON DELETE CASCADE,
        tag INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        PRIMARY KEY (picture, tag)
    );
INSERT INTO "picture_tags" VALUES(2,1);
INSERT INTO "picture_tags" VALUES(4,1);
INSERT INTO "picture_tags" VALUES(3,2);
CREATE TABLE pictures (
        id INTEGER PRIMARY KEY,
        path TEXT NOT NULL UNIQUE,
        folder TEXT NOT NULL,
        size INTEGER NOT NULL,
        mtime INTEGER NOT NULL,
        taken INTEGER,
        fingerprint TEXT NOT NULL,
        missing_since INTEGER
    , rating INTEGER NOT NULL DEFAULT 0, favourite INTEGER NOT NULL DEFAULT 0, added INTEGER);
INSERT INTO "pictures" VALUES(1,'@DIR@/Pictures/c.png','@DIR@/Pictures',153,1798160433,NULL,'82f5bf4c876bcb0763a6085aab6316f4',NULL,0,0,1798160433);
INSERT INTO "pictures" VALUES(2,'@DIR@/Pictures/a.png','@DIR@/Pictures',153,1798160433,NULL,'814b83d44ac6836ed031c0a18e456c12',NULL,4,0,1798160433);
INSERT INTO "pictures" VALUES(3,'@DIR@/Pictures/2024/gone.png','@DIR@/Pictures/2024',153,1798160433,NULL,'6eb7060cfd4254cbffc9be93a9d3f1c4',1798160433,4,0,1798160433);
INSERT INTO "pictures" VALUES(4,'@DIR@/Pictures/2024/b.png','@DIR@/Pictures/2024',153,1798160433,NULL,'4d1e88d5e5de3e1b1b55f071edf42ab3',NULL,0,1,1798160433);
CREATE TABLE places (
                 lat INTEGER NOT NULL, lon INTEGER NOT NULL, name TEXT NOT NULL, country TEXT NOT NULL,
                 PRIMARY KEY (lat, lon));
INSERT INTO "places" VALUES(59330,18060,'Exampletown','SE');
CREATE TABLE roots (path TEXT PRIMARY KEY);
INSERT INTO "roots" VALUES('@DIR@/Pictures');
CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE);
INSERT INTO "tags" VALUES(1,'Summer');
INSERT INTO "tags" VALUES(2,'Boat');
CREATE INDEX pictures_folder ON pictures(folder);
CREATE INDEX pictures_fingerprint ON pictures(fingerprint);
PRAGMA user_version = 6;
COMMIT;
