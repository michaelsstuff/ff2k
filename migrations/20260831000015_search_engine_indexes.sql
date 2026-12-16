-- ============================================================================
-- Migration 000015: Tuned PostgreSQL Search Engine & GIN Index Layer
-- ============================================================================
-- Adds pg_trgm + unaccent extensions, a denormalized `work_search_documents`
-- table (GIN-indexed UUID[] tag arrays + weighted tsvector + trigram search text),
-- transactional refresh triggers (excluding high-frequency counter columns),
-- reverse M:N tag indexes, partial published sort indexes, and trigram indexes
-- for typo/accent-tolerant tag and author autocomplete.

CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE EXTENSION IF NOT EXISTS unaccent;

-- Immutable unaccent wrapper safe for expression indexes and generated/trigger vectors
CREATE OR REPLACE FUNCTION ff2k_unaccent(input_text TEXT)
RETURNS TEXT
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
STRICT
AS $$
    SELECT public.unaccent('public.unaccent', input_text);
$$;

-- ============================================================================
-- 1. Denormalized Work Search Documents (1:1 with works)
-- ============================================================================
CREATE TABLE IF NOT EXISTS work_search_documents (
    work_id UUID PRIMARY KEY REFERENCES works(id) ON DELETE CASCADE,
    fandom_ids UUID[] NOT NULL DEFAULT '{}',
    global_tag_ids UUID[] NOT NULL DEFAULT '{}',
    -- Stores ONLY explicitly attached work_scoped_tags (no implicit character-in-ship expansion)
    scoped_tag_ids UUID[] NOT NULL DEFAULT '{}',
    author_ids UUID[] NOT NULL DEFAULT '{}',
    search_vector tsvector NOT NULL DEFAULT ''::tsvector,
    search_text TEXT NOT NULL DEFAULT '',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_wsd_fandom_ids_gin
    ON work_search_documents USING GIN (fandom_ids);
CREATE INDEX IF NOT EXISTS idx_wsd_global_tag_ids_gin
    ON work_search_documents USING GIN (global_tag_ids);
CREATE INDEX IF NOT EXISTS idx_wsd_scoped_tag_ids_gin
    ON work_search_documents USING GIN (scoped_tag_ids);
CREATE INDEX IF NOT EXISTS idx_wsd_author_ids_gin
    ON work_search_documents USING GIN (author_ids);
CREATE INDEX IF NOT EXISTS idx_wsd_search_vector_gin
    ON work_search_documents USING GIN (search_vector);
CREATE INDEX IF NOT EXISTS idx_wsd_search_text_trgm
    ON work_search_documents USING GIN (search_text gin_trgm_ops);

-- ============================================================================
-- 2. Reverse Lookup Indexes on M:N Tables & Partial Published Sort Indexes
-- ============================================================================
CREATE INDEX IF NOT EXISTS idx_work_fandoms_fandom_work
    ON work_fandoms (fandom_id, work_id);
CREATE INDEX IF NOT EXISTS idx_work_global_tags_tag_work
    ON work_global_tags (tag_id, work_id);
CREATE INDEX IF NOT EXISTS idx_work_scoped_tags_tag_work
    ON work_scoped_tags (tag_id, work_id);
CREATE INDEX IF NOT EXISTS idx_work_authors_user_work
    ON work_authors (user_id, work_id);

CREATE INDEX IF NOT EXISTS idx_works_pub_updated
    ON works (updated_at DESC) WHERE status = 'published';
CREATE INDEX IF NOT EXISTS idx_works_pub_bayesian
    ON works (bayesian_score DESC, updated_at DESC) WHERE status = 'published';
CREATE INDEX IF NOT EXISTS idx_works_pub_likes
    ON works (likes_count DESC, updated_at DESC) WHERE status = 'published';
CREATE INDEX IF NOT EXISTS idx_works_pub_views
    ON works (views_count DESC, updated_at DESC) WHERE status = 'published';

-- ============================================================================
-- 3. Trigram GIN Indexes for Typo & Accent-Tolerant Autocomplete
-- ============================================================================
CREATE INDEX IF NOT EXISTS idx_fandoms_name_trgm
    ON fandoms USING GIN ((ff2k_unaccent(name::text)) gin_trgm_ops);
CREATE INDEX IF NOT EXISTS idx_global_tags_name_trgm
    ON global_tags USING GIN ((ff2k_unaccent(name::text)) gin_trgm_ops);
CREATE INDEX IF NOT EXISTS idx_scoped_tags_name_trgm
    ON scoped_tags USING GIN ((ff2k_unaccent(canonical_name::text)) gin_trgm_ops);
CREATE INDEX IF NOT EXISTS idx_tag_aliases_name_trgm
    ON tag_aliases USING GIN ((ff2k_unaccent(alias_name::text)) gin_trgm_ops);
CREATE INDEX IF NOT EXISTS idx_users_username_trgm
    ON users USING GIN ((ff2k_unaccent(username::text)) gin_trgm_ops);

-- ============================================================================
-- 4. Transactional Search Document Refresh Function & Triggers
-- ============================================================================
CREATE OR REPLACE FUNCTION ff2k_refresh_work_search_document(p_work_id UUID)
RETURNS VOID
LANGUAGE plpgsql
AS $$
DECLARE
    v_title TEXT;
    v_summary TEXT;
    v_fandom_ids UUID[];
    v_global_tag_ids UUID[];
    v_scoped_tag_ids UUID[];
    v_author_ids UUID[];
    v_fandom_text TEXT;
    v_global_tag_text TEXT;
    v_scoped_tag_text TEXT;
    v_author_text TEXT;
    v_vector tsvector;
    v_search_text TEXT;
BEGIN
    SELECT title::text, summary
    INTO v_title, v_summary
    FROM works
    WHERE id = p_work_id;

    -- If the work was deleted (e.g. cascade cleanup), nothing to upsert
    IF NOT FOUND THEN
        RETURN;
    END IF;

    SELECT
        COALESCE(ARRAY_AGG(wf.fandom_id ORDER BY wf.fandom_id), '{}'::uuid[]),
        COALESCE(STRING_AGG(f.name::text, ' '), '')
    INTO v_fandom_ids, v_fandom_text
    FROM work_fandoms wf
    JOIN fandoms f ON f.id = wf.fandom_id
    WHERE wf.work_id = p_work_id;

    SELECT
        COALESCE(ARRAY_AGG(wgt.tag_id ORDER BY wgt.tag_id), '{}'::uuid[]),
        COALESCE(STRING_AGG(gt.name::text, ' '), '')
    INTO v_global_tag_ids, v_global_tag_text
    FROM work_global_tags wgt
    JOIN global_tags gt ON gt.id = wgt.tag_id
    WHERE wgt.work_id = p_work_id;

    SELECT
        COALESCE(ARRAY_AGG(wst.tag_id ORDER BY wst.tag_id), '{}'::uuid[]),
        COALESCE(STRING_AGG(st.canonical_name::text, ' '), '')
    INTO v_scoped_tag_ids, v_scoped_tag_text
    FROM work_scoped_tags wst
    JOIN scoped_tags st ON st.id = wst.tag_id
    WHERE wst.work_id = p_work_id;

    SELECT
        COALESCE(ARRAY_AGG(wa.user_id ORDER BY wa.user_id), '{}'::uuid[]),
        COALESCE(STRING_AGG(u.username::text, ' '), '')
    INTO v_author_ids, v_author_text
    FROM work_authors wa
    JOIN users u ON u.id = wa.user_id
    WHERE wa.work_id = p_work_id;

    v_vector :=
        setweight(to_tsvector('english', ff2k_unaccent(COALESCE(v_title, ''))), 'A') ||
        setweight(to_tsvector('english', ff2k_unaccent(COALESCE(v_author_text, '') || ' ' || COALESCE(v_fandom_text, ''))), 'B') ||
        setweight(to_tsvector('english', ff2k_unaccent(COALESCE(v_scoped_tag_text, '') || ' ' || COALESCE(v_global_tag_text, ''))), 'B') ||
        setweight(to_tsvector('english', ff2k_unaccent(COALESCE(v_summary, ''))), 'C');

    v_search_text := ff2k_unaccent(
        CONCAT_WS(' ', v_title, v_author_text, v_fandom_text, v_scoped_tag_text, v_global_tag_text, v_summary)
    );

    INSERT INTO work_search_documents (
        work_id,
        fandom_ids,
        global_tag_ids,
        scoped_tag_ids,
        author_ids,
        search_vector,
        search_text,
        updated_at
    )
    VALUES (
        p_work_id,
        v_fandom_ids,
        v_global_tag_ids,
        v_scoped_tag_ids,
        v_author_ids,
        v_vector,
        v_search_text,
        NOW()
    )
    ON CONFLICT (work_id) DO UPDATE SET
        fandom_ids = EXCLUDED.fandom_ids,
        global_tag_ids = EXCLUDED.global_tag_ids,
        scoped_tag_ids = EXCLUDED.scoped_tag_ids,
        author_ids = EXCLUDED.author_ids,
        search_vector = EXCLUDED.search_vector,
        search_text = EXCLUDED.search_text,
        updated_at = NOW();
END;
$$;

-- Trigger on works: intentionally fires ONLY on metadata changes (title/summary),
-- NOT on high-frequency views_count / likes_count / bayesian_score / updated_at flushes.
CREATE OR REPLACE FUNCTION ff2k_trg_works_search_refresh()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    PERFORM ff2k_refresh_work_search_document(NEW.id);
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_works_search_refresh ON works;
CREATE TRIGGER trg_works_search_refresh
    AFTER INSERT OR UPDATE OF title, summary ON works
    FOR EACH ROW
    EXECUTE FUNCTION ff2k_trg_works_search_refresh();

-- Trigger on M:N relation tables
CREATE OR REPLACE FUNCTION ff2k_trg_work_rel_search_refresh()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM ff2k_refresh_work_search_document(OLD.work_id);
        RETURN OLD;
    ELSE
        PERFORM ff2k_refresh_work_search_document(NEW.work_id);
        RETURN NEW;
    END IF;
END;
$$;

DROP TRIGGER IF EXISTS trg_work_fandoms_search_refresh ON work_fandoms;
CREATE TRIGGER trg_work_fandoms_search_refresh
    AFTER INSERT OR UPDATE OR DELETE ON work_fandoms
    FOR EACH ROW
    EXECUTE FUNCTION ff2k_trg_work_rel_search_refresh();

DROP TRIGGER IF EXISTS trg_work_global_tags_search_refresh ON work_global_tags;
CREATE TRIGGER trg_work_global_tags_search_refresh
    AFTER INSERT OR UPDATE OR DELETE ON work_global_tags
    FOR EACH ROW
    EXECUTE FUNCTION ff2k_trg_work_rel_search_refresh();

DROP TRIGGER IF EXISTS trg_work_scoped_tags_search_refresh ON work_scoped_tags;
CREATE TRIGGER trg_work_scoped_tags_search_refresh
    AFTER INSERT OR UPDATE OR DELETE ON work_scoped_tags
    FOR EACH ROW
    EXECUTE FUNCTION ff2k_trg_work_rel_search_refresh();

DROP TRIGGER IF EXISTS trg_work_authors_search_refresh ON work_authors;
CREATE TRIGGER trg_work_authors_search_refresh
    AFTER INSERT OR UPDATE OR DELETE ON work_authors
    FOR EACH ROW
    EXECUTE FUNCTION ff2k_trg_work_rel_search_refresh();

-- ============================================================================
-- 5. Backfill All Existing Works
-- ============================================================================
DO $$
DECLARE
    r RECORD;
BEGIN
    FOR r IN SELECT id FROM works LOOP
        PERFORM ff2k_refresh_work_search_document(r.id);
    END LOOP;
END $$;
