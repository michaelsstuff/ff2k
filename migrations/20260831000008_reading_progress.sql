-- ============================================================================
-- Migration: Reading Progress Tracking, Status Engine & User Preferences
-- ============================================================================

-- 1. Add reading preferences & privacy toggles to users
ALTER TABLE users 
ADD COLUMN IF NOT EXISTS reading_history_enabled BOOLEAN NOT NULL DEFAULT TRUE,
ADD COLUMN IF NOT EXISTS reading_list_public BOOLEAN NOT NULL DEFAULT FALSE,
ADD COLUMN IF NOT EXISTS reading_speed_wpm INT NOT NULL DEFAULT 200;

-- 2. Reading State Classification Enum
DO $$ 
BEGIN 
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'user_reading_state') THEN 
        CREATE TYPE user_reading_state AS ENUM (
            'reading',               -- In-progress reading
            'caught_up_in_progress', -- Read all available chapters of an ongoing story (updates expected!)
            'completed',             -- Read all chapters of a completed story
            'caught_up_abandoned'    -- Read all chapters of an abandoned story
        ); 
    END IF; 
END $$;

-- 3. Chapter-Level Journal (Write-Once on completion)
CREATE TABLE IF NOT EXISTS user_chapter_progress (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    chapter_id UUID NOT NULL REFERENCES chapters(id) ON DELETE CASCADE,
    sequence_number INT NOT NULL,
    progress_percent FLOAT8 NOT NULL DEFAULT 0.0,
    is_completed BOOLEAN NOT NULL DEFAULT FALSE,
    time_spent_seconds INT NOT NULL DEFAULT 0,
    last_read_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT unique_user_chapter_progress UNIQUE (user_id, chapter_id)
);

CREATE INDEX IF NOT EXISTS idx_chapter_progress_user_work ON user_chapter_progress(user_id, work_id);

-- 4. Work-Level Aggregated Progress (Hot-Row with fillfactor=80 for HOT updates)
CREATE TABLE IF NOT EXISTS user_work_progress (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    last_read_chapter_id UUID REFERENCES chapters(id) ON DELETE SET NULL,
    last_read_chapter_sequence INT NOT NULL DEFAULT 1,
    chapter_progress_percent FLOAT8 NOT NULL DEFAULT 0.0,
    work_progress_percent FLOAT8 NOT NULL DEFAULT 0.0,
    reading_state user_reading_state NOT NULL DEFAULT 'reading',
    last_read_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT unique_user_work_progress UNIQUE (user_id, work_id)
) WITH (fillfactor = 80);

CREATE INDEX IF NOT EXISTS idx_user_work_progress_user_state ON user_work_progress(user_id, reading_state, last_read_at DESC);
CREATE INDEX IF NOT EXISTS idx_user_work_progress_user_work ON user_work_progress(user_id, work_id);
