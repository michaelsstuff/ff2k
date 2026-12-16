-- FF2K Hybrid Recommendation Engine (Phases 1 + 2 pgvector + Phase 3 Shadow PMI)

CREATE EXTENSION IF NOT EXISTS vector;

-- 1. Per-Work Stylometry, Author Moods/Pacing, and Local Semantic Embedding (384-dim)
CREATE TABLE work_taste_profiles (
    work_id UUID PRIMARY KEY REFERENCES works(id) ON DELETE CASCADE,
    dialogue_ratio REAL NOT NULL DEFAULT 0.0,
    avg_sentence_length REAL NOT NULL DEFAULT 15.0,
    lexical_diversity REAL NOT NULL DEFAULT 0.5,
    pov_style VARCHAR(16) NOT NULL DEFAULT 'third',
    pacing_index REAL NOT NULL DEFAULT 0.5,
    emotional_valence REAL NOT NULL DEFAULT 0.0,
    tension_score REAL NOT NULL DEFAULT 0.3,
    analyzed_word_count INT NOT NULL DEFAULT 0,
    author_moods TEXT[] NOT NULL DEFAULT '{}',
    author_pacing VARCHAR(16),
    author_focus VARCHAR(16),
    vibe_embedding vector(384),
    embedding_model VARCHAR(128),
    embedding_updated_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_wtp_vibe_embedding_hnsw
    ON work_taste_profiles
    USING hnsw (vibe_embedding vector_cosine_ops);

CREATE INDEX idx_wtp_author_moods_gin
    ON work_taste_profiles
    USING GIN (author_moods);

-- 2. Anonymous Reader Vibe Voting (Cryptographically Unlinkable by Design)
-- Aggregated counts only — NO user_id is ever stored here.
CREATE TABLE work_vibe_tallies (
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    dimension VARCHAR(16) NOT NULL, -- 'mood' | 'pacing' | 'focus'
    vibe_key VARCHAR(32) NOT NULL,
    vote_count INT NOT NULL DEFAULT 0 CHECK (vote_count >= 0),
    PRIMARY KEY (work_id, dimension, vibe_key)
);

CREATE INDEX idx_work_vibe_tallies_work_id
    ON work_vibe_tallies (work_id);

-- Uniqueness receipt ONLY — stores HMAC-SHA256(PEPPER, 'vibe_vote:' || work_id || ':' || user_id).
-- Deliberately omits user_id, vibe_key, and created_at so individual votes cannot be reconstructed.
CREATE TABLE work_vibe_receipts (
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    voter_nullifier_hash CHAR(64) NOT NULL,
    PRIMARY KEY (work_id, voter_nullifier_hash)
);

-- 3. Phase 3 Shadow Co-Completion PMI Edges & Self-Gating Readiness Status
CREATE TABLE work_co_reading_edges (
    source_work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    target_work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    co_readers INT NOT NULL DEFAULT 0,
    weighted_co_score DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    pmi_score DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    same_fandom BOOLEAN NOT NULL DEFAULT FALSE,
    computed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (source_work_id, target_work_id),
    CHECK (source_work_id <> target_work_id)
);

CREATE INDEX idx_co_reading_edges_source_pmi
    ON work_co_reading_edges (source_work_id, pmi_score DESC);

CREATE TABLE recommendation_engine_status (
    id SMALLINT PRIMARY KEY CHECK (id = 1),
    pmi_gate_mode VARCHAR(16) NOT NULL DEFAULT 'shadow'
        CHECK (pmi_gate_mode IN ('shadow', 'auto', 'disabled')),
    eligible_readers_count INT NOT NULL DEFAULT 0,
    qualified_edges_count INT NOT NULL DEFAULT 0,
    catalog_coverage_ratio DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    is_statistically_ready BOOLEAN NOT NULL DEFAULT FALSE,
    last_computed_at TIMESTAMPTZ
);

INSERT INTO recommendation_engine_status (id, pmi_gate_mode)
VALUES (1, 'shadow')
ON CONFLICT (id) DO NOTHING;

-- 4. Explicit Reader Dismissals ("Not for me")
CREATE TABLE user_recommendation_dismissals (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, work_id)
);

CREATE INDEX idx_user_rec_dismissals_user
    ON user_recommendation_dismissals (user_id);
