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

-- Anakin Skywalker / Padmé Amidala ('10000000-0000-0000-0000-000000000010') -> Anakin ('...0004'), Padmé ('...0005')
INSERT INTO relationship_characters (relationship_id, character_id, position) VALUES
('10000000-0000-0000-0000-000000000010', '10000000-0000-0000-0000-000000000004', 0),
('10000000-0000-0000-0000-000000000010', '10000000-0000-0000-0000-000000000005', 1)
ON CONFLICT DO NOTHING;

-- Han Solo / Leia Organa ('10000000-0000-0000-0000-000000000011') -> Han ('...0003'), Leia ('...0002')
INSERT INTO relationship_characters (relationship_id, character_id, position) VALUES
('10000000-0000-0000-0000-000000000011', '10000000-0000-0000-0000-000000000003', 0),
('10000000-0000-0000-0000-000000000011', '10000000-0000-0000-0000-000000000002', 1)
ON CONFLICT DO NOTHING;

-- Ron Weasley / Hermione Granger ('20000000-0000-0000-0000-000000000011') -> Ron ('...0003'), Hermione ('...0002')
INSERT INTO relationship_characters (relationship_id, character_id, position) VALUES
('20000000-0000-0000-0000-000000000011', '20000000-0000-0000-0000-000000000003', 0),
('20000000-0000-0000-0000-000000000011', '20000000-0000-0000-0000-000000000002', 1)
ON CONFLICT DO NOTHING;
