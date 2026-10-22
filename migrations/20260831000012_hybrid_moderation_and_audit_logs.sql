-- Migration: Hybrid Moderation & Administration Architecture
-- Adds user_reports (local persistence + immutable snapshot + external ticket reference),
-- moderation_audit_logs (append-only immutable audit trail), and author moderation notices.

DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'report_category') THEN
        CREATE TYPE report_category AS ENUM (
            'spam',
            'plagiarism',
            'harassment',
            'rating_violation',
            'other'
        );
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'user_report_status') THEN
        CREATE TYPE user_report_status AS ENUM (
            'open',
            'resolved',
            'dismissed'
        );
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'moderation_action_type') THEN
        CREATE TYPE moderation_action_type AS ENUM (
            'dismiss_report',
            'quarantine_work',
            'ban_user',
            'unban_user',
            'role_change'
        );
    END IF;
END $$;

-- 1. User Reports (Local State + Immutable Content Snapshot)
CREATE TABLE IF NOT EXISTS user_reports (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    reporter_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    target_type report_target NOT NULL,
    target_entity_id UUID NOT NULL,
    category report_category NOT NULL,
    details TEXT,
    content_snapshot TEXT NOT NULL DEFAULT '',
    status user_report_status NOT NULL DEFAULT 'open',
    external_ticket_id TEXT,
    resolved_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Prevent duplicate open reports from the same reporter for the same target entity
CREATE UNIQUE INDEX IF NOT EXISTS idx_user_reports_unique_open
    ON user_reports (reporter_id, target_type, target_entity_id)
    WHERE status = 'open';

CREATE INDEX IF NOT EXISTS idx_user_reports_reporter
    ON user_reports (reporter_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_user_reports_target
    ON user_reports (target_type, target_entity_id);

CREATE INDEX IF NOT EXISTS idx_user_reports_status
    ON user_reports (status);

-- 2. Append-Only Moderation Audit Logs
CREATE TABLE IF NOT EXISTS moderation_audit_logs (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    actor_id UUID NOT NULL REFERENCES users(id),
    target_user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    target_entity_id UUID,
    action_type moderation_action_type NOT NULL,
    reason TEXT NOT NULL,
    ticket_reference TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_moderation_audit_logs_created_at
    ON moderation_audit_logs (created_at DESC);

CREATE INDEX IF NOT EXISTS idx_moderation_audit_logs_actor
    ON moderation_audit_logs (actor_id);

CREATE INDEX IF NOT EXISTS idx_moderation_audit_logs_action_type
    ON moderation_audit_logs (action_type);

-- Enforce strict append-only immutability on moderation_audit_logs
CREATE OR REPLACE FUNCTION prevent_moderation_audit_logs_mutation()
RETURNS TRIGGER AS $$
BEGIN
    RAISE EXCEPTION 'moderation_audit_logs is append-only and cannot be updated or deleted';
END;
$$ LANGUAGE plpgsql;

DO $$ BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger WHERE tgname = 'trg_moderation_audit_logs_immutable'
    ) THEN
        CREATE TRIGGER trg_moderation_audit_logs_immutable
            BEFORE UPDATE OR DELETE ON moderation_audit_logs
            FOR EACH ROW
            EXECUTE FUNCTION prevent_moderation_audit_logs_mutation();
    END IF;
END $$;

-- 3. Quarantine Flag on Chapters & Author Moderation Notices
ALTER TABLE chapters
ADD COLUMN IF NOT EXISTS is_quarantined BOOLEAN NOT NULL DEFAULT FALSE;

CREATE TABLE IF NOT EXISTS author_moderation_notices (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    author_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    target_type report_target NOT NULL,
    target_entity_id UUID NOT NULL,
    reason TEXT NOT NULL,
    ticket_reference TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_author_moderation_notices_author
    ON author_moderation_notices (author_id, created_at DESC);
