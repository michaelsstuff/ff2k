-- Work Likes and User Favorites Migration

ALTER TABLE works ADD COLUMN IF NOT EXISTS likes_count INT NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN IF NOT EXISTS likes_list_public BOOLEAN NOT NULL DEFAULT FALSE;

CREATE TABLE IF NOT EXISTS work_likes (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    work_id UUID NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT unique_user_work_like UNIQUE (work_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_work_likes_user ON work_likes(user_id);
CREATE INDEX IF NOT EXISTS idx_work_likes_work ON work_likes(work_id);
