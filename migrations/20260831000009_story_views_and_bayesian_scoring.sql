-- ============================================================================
-- Migration: Story View Tracking, Bayesian Scoring & Search Indexes
-- ============================================================================

-- 1. Add view count and pre-calculated Bayesian score to works
ALTER TABLE works
ADD COLUMN IF NOT EXISTS views_count INT NOT NULL DEFAULT 0,
ADD COLUMN IF NOT EXISTS bayesian_score FLOAT8 NOT NULL DEFAULT 0.0;

-- 2. Create singleton table for global site scoring constants (C and R)
CREATE TABLE IF NOT EXISTS site_scoring_constants (
    id INT PRIMARY KEY DEFAULT 1,
    confidence_c FLOAT8 NOT NULL DEFAULT 50.0,
    global_ratio_r FLOAT8 NOT NULL DEFAULT 0.0,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT single_row CHECK (id = 1)
);

-- Seed initial default scoring constants
INSERT INTO site_scoring_constants (id, confidence_c, global_ratio_r)
VALUES (1, 50.0, 0.0)
ON CONFLICT (id) DO NOTHING;

-- 3. High-performance indexes for sorting feeds
CREATE INDEX IF NOT EXISTS idx_works_updated_at ON works (updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_works_bayesian_score ON works (bayesian_score DESC, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_works_views_count ON works (views_count DESC, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_works_likes_count ON works (likes_count DESC, updated_at DESC);
