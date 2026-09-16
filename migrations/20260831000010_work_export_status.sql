-- Migration: Work-Level Export State Machine and Failure Reason Tracking

DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'work_export_status') THEN
        CREATE TYPE work_export_status AS ENUM ('uncompiled', 'processing', 'ready', 'failed', 'stale');
    END IF;
END $$;

ALTER TABLE works
ADD COLUMN IF NOT EXISTS export_status work_export_status NOT NULL DEFAULT 'uncompiled',
ADD COLUMN IF NOT EXISTS export_failure_reason TEXT;

CREATE INDEX IF NOT EXISTS idx_works_export_status ON works (export_status);

