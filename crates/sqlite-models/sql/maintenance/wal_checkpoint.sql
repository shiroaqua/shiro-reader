-- Tier 2 WAL truncation executed strictly after ConnectionDrainBarrier::wait_zero() (Rule G-10(3)).
PRAGMA wal_checkpoint(TRUNCATE);
