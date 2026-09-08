-- Add slug column to works table
ALTER TABLE works ADD COLUMN IF NOT EXISTS slug CITEXT;

-- Generate default slugs for any existing works
UPDATE works
SET slug = LOWER(REGEXP_REPLACE(title, '[^a-zA-Z0-9]+', '-', 'g'))
WHERE slug IS NULL;

-- Ensure non-null and uniqueness
ALTER TABLE works ALTER COLUMN slug SET NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_works_slug ON works(slug);

-- Ensure unique indexes for scoped tags and tag aliases
CREATE UNIQUE INDEX IF NOT EXISTS idx_scoped_tags_fandom_type_name ON scoped_tags(fandom_id, tag_type, canonical_name);
CREATE UNIQUE INDEX IF NOT EXISTS idx_tag_aliases_normalized ON tag_aliases(normalized_alias);

-- ============================================================================
-- 1. SEED CANONICAL CHARACTERS & RELATIONSHIPS
-- ============================================================================

-- Star Wars Characters
INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical) VALUES
('10000000-0000-0000-0000-000000000001', '11111111-1111-1111-1111-111111111111', 'character', 'Luke Skywalker', 'luke-skywalker', TRUE),
('10000000-0000-0000-0000-000000000002', '11111111-1111-1111-1111-111111111111', 'character', 'Leia Organa', 'leia-organa', TRUE),
('10000000-0000-0000-0000-000000000003', '11111111-1111-1111-1111-111111111111', 'character', 'Han Solo', 'han-solo', TRUE),
('10000000-0000-0000-0000-000000000004', '11111111-1111-1111-1111-111111111111', 'character', 'Anakin Skywalker', 'anakin-skywalker', TRUE),
('10000000-0000-0000-0000-000000000005', '11111111-1111-1111-1111-111111111111', 'character', 'Padmé Amidala', 'padme-amidala', TRUE),
('10000000-0000-0000-0000-000000000006', '11111111-1111-1111-1111-111111111111', 'character', 'Obi-Wan Kenobi', 'obi-wan-kenobi', TRUE),
('10000000-0000-0000-0000-000000000007', '11111111-1111-1111-1111-111111111111', 'character', 'Ahsoka Tano', 'ahsoka-tano', TRUE)
ON CONFLICT DO NOTHING;

-- Star Wars Relationships
INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical) VALUES
('10000000-0000-0000-0000-000000000010', '11111111-1111-1111-1111-111111111111', 'relation', 'Anakin Skywalker / Padmé Amidala', 'anakin-padme', TRUE),
('10000000-0000-0000-0000-000000000011', '11111111-1111-1111-1111-111111111111', 'relation', 'Han Solo / Leia Organa', 'han-leia', TRUE)
ON CONFLICT DO NOTHING;

-- Aliases for auto-resolution
INSERT INTO tag_aliases (scoped_tag_id, alias_name, normalized_alias)
SELECT a.scoped_tag_id, a.alias_name, a.normalized_alias
FROM (VALUES
    ('10000000-0000-0000-0000-000000000010'::uuid, 'Ani/Padme'::citext, 'ani/padme'::citext),
    ('10000000-0000-0000-0000-000000000010'::uuid, 'Anidala'::citext, 'anidala'::citext),
    ('10000000-0000-0000-0000-000000000005'::uuid, 'Padme'::citext, 'padme'::citext),
    ('10000000-0000-0000-0000-000000000004'::uuid, 'Anakin'::citext, 'anakin'::citext)
) AS a(scoped_tag_id, alias_name, normalized_alias)
JOIN scoped_tags st ON st.id = a.scoped_tag_id
ON CONFLICT DO NOTHING;

-- Harry Potter Characters & Relations
INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical) VALUES
('20000000-0000-0000-0000-000000000001', '22222222-2222-2222-2222-222222222222', 'character', 'Harry Potter', 'harry-potter', TRUE),
('20000000-0000-0000-0000-000000000002', '22222222-2222-2222-2222-222222222222', 'character', 'Hermione Granger', 'hermione-granger', TRUE),
('20000000-0000-0000-0000-000000000003', '22222222-2222-2222-2222-222222222222', 'character', 'Ron Weasley', 'ron-weasley', TRUE),
('20000000-0000-0000-0000-000000000010', '22222222-2222-2222-2222-222222222222', 'relation', 'Harry Potter / Ginny Weasley', 'harry-ginny', TRUE),
('20000000-0000-0000-0000-000000000011', '22222222-2222-2222-2222-222222222222', 'relation', 'Ron Weasley / Hermione Granger', 'ron-hermione', TRUE)
ON CONFLICT DO NOTHING;

-- Link existing sample work to canonical Star Wars tags
INSERT INTO work_scoped_tags (work_id, tag_id)
SELECT w.id, st.id
FROM works w, scoped_tags st
WHERE w.slug = 'stars-of-naboo' AND st.id IN ('10000000-0000-0000-0000-000000000004', '10000000-0000-0000-0000-000000000005', '10000000-0000-0000-0000-000000000010')
ON CONFLICT DO NOTHING;

INSERT INTO work_global_tags (work_id, tag_id)
SELECT w.id, gt.id
FROM works w, global_tags gt
WHERE w.slug = 'stars-of-naboo' AND gt.slug IN ('gen', 'fluff', 'no-warnings-apply')
ON CONFLICT DO NOTHING;
