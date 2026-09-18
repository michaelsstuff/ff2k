-- Migration: Add theme preference to users table

ALTER TABLE users
ADD COLUMN IF NOT EXISTS theme_preference VARCHAR(16) NOT NULL DEFAULT 'auto';

DO $$ BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'theme_preference_check'
    ) THEN
        ALTER TABLE users ADD CONSTRAINT theme_preference_check CHECK (theme_preference IN ('auto', 'dark', 'light'));
    END IF;
END $$;

