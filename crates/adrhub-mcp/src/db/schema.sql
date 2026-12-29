-- The Local DB file: the hub's MongoDB structure (provenance-be `src/db.rs`) in one SQLite file.
--
-- Every collection is a table of documents: `_id` is the ObjectId's hex, `doc` the whole
-- document as relaxed Extended JSON (ObjectIds as {"$oid": ..}, dates as {"$date": ..}).
-- `project_id` is read out of `doc` so per-Project queries and unique keys can use it.
-- Each Mongo index becomes an index on the same fields; Mongo's unique indexes stay unique.
-- Idempotent: run on every open.

-- ---- the hub's collections (provenance-be) --------------------------------------------------

-- users: unique email.
CREATE TABLE IF NOT EXISTS users (
    _id TEXT PRIMARY KEY,
    doc TEXT NOT NULL CHECK (json_valid(doc)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(doc, '$.project_id."$oid"')) VIRTUAL
);
CREATE UNIQUE INDEX IF NOT EXISTS users_email ON users (json_extract(doc, '$.email'));

-- projects: unique identifier (normalized git remote, host/owner/repo).
CREATE TABLE IF NOT EXISTS projects (
    _id TEXT PRIMARY KEY,
    doc TEXT NOT NULL CHECK (json_valid(doc)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(doc, '$.project_id."$oid"')) VIRTUAL
);
CREATE UNIQUE INDEX IF NOT EXISTS projects_identifier ON projects (json_extract(doc, '$.identifier'));

-- links (User <-> Project): unique (user_email, project_id).
CREATE TABLE IF NOT EXISTS links (
    _id TEXT PRIMARY KEY,
    doc TEXT NOT NULL CHECK (json_valid(doc)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(doc, '$.project_id."$oid"')) VIRTUAL
);
CREATE UNIQUE INDEX IF NOT EXISTS links_user_project ON links (json_extract(doc, '$.user_email'), project_id);

-- adrs: unique (project_id, adr_id); (project_id, updated_at) serves Sync.
CREATE TABLE IF NOT EXISTS adrs (
    _id TEXT PRIMARY KEY,
    doc TEXT NOT NULL CHECK (json_valid(doc)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(doc, '$.project_id."$oid"')) VIRTUAL
);
CREATE UNIQUE INDEX IF NOT EXISTS adrs_project_adr_id ON adrs (project_id, json_extract(doc, '$.adr_id'));
CREATE INDEX IF NOT EXISTS adrs_project_updated_at ON adrs (project_id, json_extract(doc, '$.updated_at."$date"'));
-- What the sync loop has yet to push: `pushed_at` null or missing, per Project.
CREATE INDEX IF NOT EXISTS adrs_project_pushed_at ON adrs (project_id, json_extract(doc, '$.pushed_at'));

-- specs: unique (project_id, spec_id); (project_id, updated_at) serves Sync.
CREATE TABLE IF NOT EXISTS specs (
    _id TEXT PRIMARY KEY,
    doc TEXT NOT NULL CHECK (json_valid(doc)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(doc, '$.project_id."$oid"')) VIRTUAL
);
CREATE UNIQUE INDEX IF NOT EXISTS specs_project_spec_id ON specs (project_id, json_extract(doc, '$.spec_id'));
CREATE INDEX IF NOT EXISTS specs_project_updated_at ON specs (project_id, json_extract(doc, '$.updated_at."$date"'));
CREATE INDEX IF NOT EXISTS specs_project_pushed_at ON specs (project_id, json_extract(doc, '$.pushed_at'));

-- concepts (the Concept Glossary): Mongo's multikey unique index on (project_id, keys) means every name and Alias
-- key is unique across a Project's Concepts. SQLite can't index array elements, so
-- `concepts_keys` holds one row per key, kept in step by triggers.
CREATE TABLE IF NOT EXISTS concepts (
    _id TEXT PRIMARY KEY,
    doc TEXT NOT NULL CHECK (json_valid(doc)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(doc, '$.project_id."$oid"')) VIRTUAL
);
CREATE INDEX IF NOT EXISTS concepts_project_updated_at ON concepts (project_id, json_extract(doc, '$.updated_at."$date"'));
CREATE INDEX IF NOT EXISTS concepts_project_pushed_at ON concepts (project_id, json_extract(doc, '$.pushed_at'));
CREATE TABLE IF NOT EXISTS concepts_keys (
    concept TEXT NOT NULL REFERENCES concepts (_id) ON DELETE CASCADE,
    project_id TEXT,
    key TEXT NOT NULL,
    UNIQUE (project_id, key)
);
CREATE TRIGGER IF NOT EXISTS concepts_keys_insert AFTER INSERT ON concepts BEGIN
    INSERT INTO concepts_keys (concept, project_id, key)
        SELECT NEW._id, NEW.project_id, value FROM json_each(NEW.doc, '$.keys');
END;
CREATE TRIGGER IF NOT EXISTS concepts_keys_update AFTER UPDATE OF doc ON concepts BEGIN
    DELETE FROM concepts_keys WHERE concept = OLD._id;
    INSERT INTO concepts_keys (concept, project_id, key)
        SELECT NEW._id, NEW.project_id, value FROM json_each(NEW.doc, '$.keys');
END;
CREATE TRIGGER IF NOT EXISTS concepts_keys_delete AFTER DELETE ON concepts BEGIN
    DELETE FROM concepts_keys WHERE concept = OLD._id;
END;

-- ---- collections only the Local DB has -------------------------------------------------------

-- reconciliation_log: each Task's decisions, read back per Task.
CREATE TABLE IF NOT EXISTS reconciliation_log (
    _id TEXT PRIMARY KEY,
    doc TEXT NOT NULL CHECK (json_valid(doc)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(doc, '$.project_id."$oid"')) VIRTUAL
);
CREATE INDEX IF NOT EXISTS reconciliation_log_task ON reconciliation_log (json_extract(doc, '$.task'));

-- conflicts: a hub record and an unsent local one that cannot both stand (Sync). At most one
-- open conflict per (project_id, hub ADR, local ADR); a resolved one frees the pair.
CREATE TABLE IF NOT EXISTS conflicts (
    _id TEXT PRIMARY KEY,
    doc TEXT NOT NULL CHECK (json_valid(doc)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(doc, '$.project_id."$oid"')) VIRTUAL
);
CREATE UNIQUE INDEX IF NOT EXISTS conflicts_open_pair ON conflicts (project_id, json_extract(doc, '$.hub.adr_id'), json_extract(doc, '$.local.adr_id'))
    WHERE json_extract(doc, '$.state') = 'open';

-- import_conflicts: ADR files a reconciliation Task could not decide on (ADR 0015). At most one
-- open per file of a Project.
CREATE TABLE IF NOT EXISTS import_conflicts (
    _id TEXT PRIMARY KEY,
    doc TEXT NOT NULL CHECK (json_valid(doc)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(doc, '$.project_id."$oid"')) VIRTUAL
);
CREATE UNIQUE INDEX IF NOT EXISTS import_conflicts_open_file ON import_conflicts (project_id, json_extract(doc, '$.file'))
    WHERE json_extract(doc, '$.open') = 1;
