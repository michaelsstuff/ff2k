-- Auth Upgrade: Email Verification, Password Reset, Email Change & OAuth Identities

ALTER TABLE users
    ADD COLUMN IF NOT EXISTS email_verified_at TIMESTAMPTZ;

-- Preserve login for existing & pre-seeded users with email addresses
UPDATE users
SET email_verified_at = created_at
WHERE email IS NOT NULL
  AND email_verified_at IS NULL
  AND status != 'orphaned';

-- Track provider-reported email (e.g. Google email or Apple Hide My Email relay)
ALTER TABLE user_identities
    ADD COLUMN IF NOT EXISTS provider_email CITEXT;

-- Ensure at most one identity per provider per user
DO $$ BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint
        WHERE conname = 'unique_user_provider'
    ) THEN
        ALTER TABLE user_identities
            ADD CONSTRAINT unique_user_provider UNIQUE (user_id, provider);
    END IF;
END $$;

-- Unified single-use hashed action tokens (email verification, password reset, email change)
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'auth_token_purpose') THEN
        CREATE TYPE auth_token_purpose AS ENUM ('email_verification', 'password_reset', 'email_change');
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS auth_action_tokens (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    purpose auth_token_purpose NOT NULL,
    token_hash CHAR(64) UNIQUE NOT NULL,
    target_email CITEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_auth_action_tokens_user_purpose
    ON auth_action_tokens(user_id, purpose)
    WHERE consumed_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_auth_action_tokens_expires
    ON auth_action_tokens(expires_at);
