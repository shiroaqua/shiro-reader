-- Tier 2 connection-level PRAGMA bootstrap for read-only SQLite connections (Rule G-10(2)-(3)).
PRAGMA query_only = ON;
