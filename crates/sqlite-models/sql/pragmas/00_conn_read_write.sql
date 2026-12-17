-- Tier 2 connection-level PRAGMA bootstrap for read-write SQLite connections (Rule G-10(3)).
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
