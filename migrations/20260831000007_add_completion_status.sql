-- ============================================================================
-- Migration: Add Work Completion Status & Stale Query Index
-- ============================================================================

DO $$ 
BEGIN 
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'completion_status') THEN 
        CREATE TYPE completion_status AS ENUM ('in_progress', 'complete', 'abandoned'); 
    END IF; 
END $$;

ALTER TABLE works
ADD COLUMN IF NOT EXISTS completion_status completion_status NOT NULL DEFAULT 'in_progress';

CREATE INDEX IF NOT EXISTS idx_works_completion_stale
ON works (completion_status, updated_at)
WHERE completion_status = 'in_progress';
