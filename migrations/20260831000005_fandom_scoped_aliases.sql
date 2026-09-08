-- Allow character aliases with the same name across different fandoms

-- Drop global unique constraint on normalized_alias
ALTER TABLE tag_aliases DROP CONSTRAINT IF EXISTS tag_aliases_normalized_alias_key;
DROP INDEX IF EXISTS idx_tag_aliases_normalized;

-- Add composite unique constraint scoped to the tag itself
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'unique_scoped_tag_alias') THEN
        ALTER TABLE tag_aliases ADD CONSTRAINT unique_scoped_tag_alias UNIQUE (scoped_tag_id, normalized_alias);
    END IF;
END $$;

-- Create index on normalized_alias for fast join lookups
CREATE INDEX IF NOT EXISTS idx_tag_aliases_scoped_norm ON tag_aliases(normalized_alias);
