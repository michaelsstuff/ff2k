-- Initial Schema Migration for Fanfiction Platform

CREATE EXTENSION IF NOT EXISTS "uuid-ossp";
CREATE EXTENSION IF NOT EXISTS "citext";

-- ============================================================================
-- 1. USERS, IDENTITIES & BANS
-- ============================================================================

DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'user_role') THEN
        CREATE TYPE user_role AS ENUM ('reader', 'author', 'moderator', 'admin');
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'user_status') THEN
        CREATE TYPE user_status AS ENUM ('active', 'suspended', 'banned', 'orphaned');
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'auth_provider') THEN
        CREATE TYPE auth_provider AS ENUM ('email', 'apple', 'google');
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS users (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    username CITEXT UNIQUE NOT NULL,
    email CITEXT UNIQUE,
    role user_role NOT NULL DEFAULT 'reader',
    date_of_birth DATE NOT NULL,
    is_age_verified BOOLEAN NOT NULL DEFAULT FALSE,
    adult_content_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    country_code VARCHAR(2) NOT NULL DEFAULT 'US',
    status user_status NOT NULL DEFAULT 'active',
    bio TEXT,
    avatar_url TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS user_identities (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    provider auth_provider NOT NULL,
    provider_sub_id TEXT,
    password_hash TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT unique_provider_sub UNIQUE (provider, provider_sub_id)
);

CREATE TABLE IF NOT EXISTS banned_identity_hashes (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    identity_hash CHAR(64) UNIQUE NOT NULL, -- HMAC-SHA256 peppered hash
    reason TEXT NOT NULL,
    banned_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_banned_identity_hash ON banned_identity_hashes(identity_hash);

-- System Anonymous user placeholder for orphaning
INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, status)
VALUES ('00000000-0000-0000-0000-000000000000', 'Anonymous', NULL, 'reader', '2000-01-01', TRUE, FALSE, 'orphaned')
ON CONFLICT (id) DO NOTHING;

-- ============================================================================
-- 2. TAG TAXONOMY & INDEXING ENGINE
-- ============================================================================

DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'global_tag_type') THEN
        CREATE TYPE global_tag_type AS ENUM ('category', 'flavor', 'warning');
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'scoped_tag_type') THEN
        CREATE TYPE scoped_tag_type AS ENUM ('character', 'relation');
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS global_tags (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tag_type global_tag_type NOT NULL,
    name CITEXT NOT NULL,
    slug CITEXT NOT NULL,
    description TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT unique_global_tag_name_type UNIQUE (tag_type, name),
    CONSTRAINT unique_global_tag_slug UNIQUE (slug)
);

CREATE TABLE IF NOT EXISTS fandoms (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    name CITEXT UNIQUE NOT NULL,
    slug CITEXT UNIQUE NOT NULL,
    parent_fandom_id UUID REFERENCES fandoms(id) ON DELETE SET NULL,
    description TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS scoped_tags (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    fandom_id UUID NOT NULL REFERENCES fandoms(id) ON DELETE CASCADE,
    tag_type scoped_tag_type NOT NULL,
    canonical_name CITEXT NOT NULL,
    slug CITEXT NOT NULL,
    is_canonical BOOLEAN NOT NULL DEFAULT TRUE,
    canonical_tag_id UUID REFERENCES scoped_tags(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT unique_fandom_scoped_tag UNIQUE (fandom_id, tag_type, canonical_name)
);

CREATE TABLE IF NOT EXISTS tag_aliases (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    scoped_tag_id UUID NOT NULL REFERENCES scoped_tags(id) ON DELETE CASCADE,
    alias_name CITEXT NOT NULL,
    normalized_alias CITEXT UNIQUE NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_tag_aliases_normalized ON tag_aliases(normalized_alias);

-- ============================================================================
-- 3. WORKS, SERIES & COLLABORATION
-- ============================================================================

DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'content_rating') THEN
        CREATE TYPE content_rating AS ENUM ('general', 'teen', 'mature', 'explicit');
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'work_status') THEN
        CREATE TYPE work_status AS ENUM ('draft', 'published', 'held_for_review', 'archived');
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'collaboration_status') THEN
        CREATE TYPE collaboration_status AS ENUM ('pending', 'accepted', 'rejected');
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS series (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    title CITEXT NOT NULL,
    summary TEXT,
    is_multi_author BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS series_authors (
    series_id UUID NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role VARCHAR(32) NOT NULL DEFAULT 'creator',
    position INT NOT NULL DEFAULT 0,
    status collaboration_status NOT NULL DEFAULT 'pending',
    PRIMARY KEY (series_id, user_id)
);

CREATE TABLE IF NOT EXISTS works (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    title CITEXT NOT NULL,
    summary TEXT NOT NULL,
    authors_note TEXT,
    rating content_rating NOT NULL DEFAULT 'general',
    language VARCHAR(10) NOT NULL DEFAULT 'en',
    word_count INT NOT NULL DEFAULT 0,
    chapter_count INT NOT NULL DEFAULT 0,
    status work_status NOT NULL DEFAULT 'draft',
    is_locked BOOLEAN NOT NULL DEFAULT FALSE,
    cover_image_url TEXT,
    minhash_signature TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS work_authors (
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    is_owner BOOLEAN NOT NULL DEFAULT FALSE,
    status collaboration_status NOT NULL DEFAULT 'pending',
    PRIMARY KEY (work_id, user_id)
);

CREATE TABLE IF NOT EXISTS series_works (
    series_id UUID NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    sequence_number INT NOT NULL,
    PRIMARY KEY (series_id, work_id)
);

CREATE TABLE IF NOT EXISTS work_fandoms (
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    fandom_id UUID NOT NULL REFERENCES fandoms(id) ON DELETE CASCADE,
    PRIMARY KEY (work_id, fandom_id)
);

CREATE TABLE IF NOT EXISTS work_global_tags (
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    tag_id UUID NOT NULL REFERENCES global_tags(id) ON DELETE CASCADE,
    PRIMARY KEY (work_id, tag_id)
);

CREATE TABLE IF NOT EXISTS work_scoped_tags (
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    tag_id UUID NOT NULL REFERENCES scoped_tags(id) ON DELETE CASCADE,
    PRIMARY KEY (work_id, tag_id)
);

-- ============================================================================
-- 4. CHAPTERS
-- ============================================================================

CREATE TABLE IF NOT EXISTS chapters (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    sequence_number INT NOT NULL,
    title TEXT NOT NULL,
    s3_blob_path TEXT NOT NULL,
    word_count INT NOT NULL DEFAULT 0,
    authors_note_before TEXT,
    authors_note_after TEXT,
    published_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT unique_work_chapter_sequence UNIQUE (work_id, sequence_number)
);

CREATE INDEX IF NOT EXISTS idx_chapters_work_seq ON chapters(work_id, sequence_number);


-- ============================================================================
-- 5. COMMENTS, MESSAGING & SUBSCRIPTIONS
-- ============================================================================

CREATE TABLE IF NOT EXISTS comments (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    chapter_id UUID REFERENCES chapters(id) ON DELETE SET NULL,
    user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    parent_id UUID REFERENCES comments(id) ON DELETE CASCADE,
    content TEXT NOT NULL,
    is_deleted BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS conversations (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_a_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    user_b_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT unique_conversation_pair UNIQUE (user_a_id, user_b_id),
    CONSTRAINT conversation_diff_users CHECK (user_a_id < user_b_id)
);

CREATE TABLE IF NOT EXISTS direct_messages (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    conversation_id UUID NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    sender_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    recipient_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    body TEXT NOT NULL,
    read_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'subscription_target') THEN
        CREATE TYPE subscription_target AS ENUM ('work', 'series', 'author');
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS subscriptions (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    target_type subscription_target NOT NULL,
    target_id UUID NOT NULL,
    notify_email BOOLEAN NOT NULL DEFAULT TRUE,
    notify_push BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT unique_user_subscription UNIQUE (user_id, target_type, target_id)
);

-- ============================================================================
-- 6. DEVELOPER API & TOKENS
-- ============================================================================

CREATE TABLE IF NOT EXISTS personal_access_tokens (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token_hash CHAR(64) UNIQUE NOT NULL,
    scopes TEXT[] NOT NULL DEFAULT '{}',
    last_used_at TIMESTAMPTZ,
    expires_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS oauth_clients (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    client_id TEXT UNIQUE NOT NULL,
    client_secret_hash TEXT NOT NULL,
    name TEXT NOT NULL,
    redirect_uris TEXT[] NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS oauth_authorizations (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    client_id UUID NOT NULL REFERENCES oauth_clients(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    scopes TEXT[] NOT NULL DEFAULT '{}',
    authorization_code TEXT UNIQUE,
    access_token_hash CHAR(64) UNIQUE,
    refresh_token_hash CHAR(64) UNIQUE,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- ============================================================================
-- 7. MODERATION & FRAUD
-- ============================================================================

DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'report_target') THEN
        CREATE TYPE report_target AS ENUM ('work', 'chapter', 'comment', 'user');
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'report_status') THEN
        CREATE TYPE report_status AS ENUM ('pending', 'investigating', 'resolved', 'dismissed');
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS moderation_reports (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    reporter_id UUID REFERENCES users(id) ON DELETE SET NULL,
    target_type report_target NOT NULL,
    target_id UUID NOT NULL,
    reason TEXT NOT NULL,
    status report_status NOT NULL DEFAULT 'pending',
    moderator_notes TEXT,
    resolved_by UUID REFERENCES users(id) ON DELETE SET NULL,
    resolved_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS plagiarism_matches (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    matched_work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    similarity_score REAL NOT NULL,
    status VARCHAR(32) NOT NULL DEFAULT 'pending_review',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

