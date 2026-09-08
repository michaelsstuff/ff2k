-- Many-to-Many Relationship Characters Model

CREATE TABLE IF NOT EXISTS relationship_characters (
    relationship_id UUID NOT NULL REFERENCES scoped_tags(id) ON DELETE CASCADE,
    character_id UUID NOT NULL REFERENCES scoped_tags(id) ON DELETE CASCADE,
    position INT NOT NULL DEFAULT 0,
    PRIMARY KEY (relationship_id, character_id)
);

CREATE INDEX IF NOT EXISTS idx_rel_chars_char ON relationship_characters(character_id);
CREATE INDEX IF NOT EXISTS idx_rel_chars_rel ON relationship_characters(relationship_id);

-- ============================================================================
-- 1. BACKFILL SEEDED RELATIONSHIPS
-- ============================================================================

INSERT INTO relationship_characters (relationship_id, character_id, position)
SELECT v.rel_id, v.char_id, v.pos
FROM (VALUES
    ('10000000-0000-0000-0000-000000000010'::uuid, '10000000-0000-0000-0000-000000000004'::uuid, 0),
    ('10000000-0000-0000-0000-000000000010'::uuid, '10000000-0000-0000-0000-000000000005'::uuid, 1),
    ('10000000-0000-0000-0000-000000000011'::uuid, '10000000-0000-0000-0000-000000000003'::uuid, 0),
    ('10000000-0000-0000-0000-000000000011'::uuid, '10000000-0000-0000-0000-000000000002'::uuid, 1),
    ('20000000-0000-0000-0000-000000000011'::uuid, '20000000-0000-0000-0000-000000000003'::uuid, 0),
    ('20000000-0000-0000-0000-000000000011'::uuid, '20000000-0000-0000-0000-000000000002'::uuid, 1)
) AS v(rel_id, char_id, pos)
JOIN scoped_tags r ON r.id = v.rel_id
JOIN scoped_tags c ON c.id = v.char_id
ON CONFLICT DO NOTHING;
