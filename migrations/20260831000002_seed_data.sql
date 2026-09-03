-- Clean test artifacts and seed canonical taxonomy data

-- Clean up any generated test fandoms
DELETE FROM fandoms WHERE name LIKE 'Star Wars %';

-- ============================================================================
-- 1. CANONICAL FANDOMS
-- ============================================================================

INSERT INTO fandoms (id, name, slug, description) VALUES
('11111111-1111-1111-1111-111111111111', 'Star Wars', 'star-wars', 'The expansive space opera saga across the Galactic Republic, Empire, and Rebellion.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

INSERT INTO fandoms (id, name, slug, description) VALUES
('22222222-2222-2222-2222-222222222222', 'Harry Potter', 'harry-potter', 'The magical wizarding world of Hogwarts, witchcraft, and wizardry.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

INSERT INTO fandoms (id, name, slug, description) VALUES
('33333333-3333-3333-3333-333333333333', 'The Lord of the Rings', 'lord-of-the-rings', 'J.R.R. Tolkien''s legendary high-fantasy universe of Middle-earth.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

INSERT INTO fandoms (id, name, slug, description) VALUES
('44444444-4444-4444-4444-444444444444', 'Marvel Cinematic Universe', 'marvel-cinematic-universe', 'The superhero multiverse of the Avengers, Guardians, and cosmic defenders.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

INSERT INTO fandoms (id, name, slug, description) VALUES
('55555555-5555-5555-5555-555555555555', 'DC Universe', 'dc-universe', 'The iconic universe of Batman, Superman, Wonder Woman, and the Justice League.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

INSERT INTO fandoms (id, name, slug, description) VALUES
('66666666-6666-6666-6666-666666666666', 'Doctor Who', 'doctor-who', 'BBC''s long-running time-travel science fiction universe spanning space and time.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

INSERT INTO fandoms (id, name, slug, description) VALUES
('77777777-7777-7777-7777-777777777777', 'Star Trek', 'star-trek', 'Gene Roddenberry''s visionary sci-fi universe exploring the final frontier.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

INSERT INTO fandoms (id, name, slug, description) VALUES
('88888888-8888-8888-8888-888888888888', 'Percy Jackson & The Olympians', 'percy-jackson', 'Rick Riordan''s modern mythological world of Greek and Roman demigods.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

INSERT INTO fandoms (id, name, slug, description) VALUES
('99999999-9999-9999-9999-999999999999', 'Avatar: The Last Airbender', 'avatar-the-last-airbender', 'The elemental martial arts fantasy universe of the Four Nations.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

INSERT INTO fandoms (id, name, slug, description) VALUES
('aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa', 'Anime & Manga', 'anime-manga', 'Stories spanning Shonen, Shojo, Seinen, and popular Japanese animation worlds.')
ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description;

-- ============================================================================
-- 2. GLOBAL CURATED TAGS (Categories, Flavors, Warnings)
-- ============================================================================

-- Categories
INSERT INTO global_tags (tag_type, name, slug, description) VALUES
('category', 'Gen', 'gen', 'General fiction with no romantic relationships or where romance is not the main focus.'),
('category', 'F/M', 'f-m', 'Female / Male romantic or sexual relationship.'),
('category', 'M/M', 'm-m', 'Male / Male romantic or sexual relationship.'),
('category', 'F/F', 'f-f', 'Female / Female romantic or sexual relationship.'),
('category', 'Multi', 'multi', 'Multiple or polyamorous romantic relationships.')
ON CONFLICT (slug) DO NOTHING;

-- Flavors (Tropes/Tones)
INSERT INTO global_tags (tag_type, name, slug, description) VALUES
('flavor', 'Angst', 'angst', 'Emotional turmoil and serious tension.'),
('flavor', 'Fluff', 'fluff', 'Feel-good, sweet, and heartwarming themes.'),
('flavor', 'Hurt/Comfort', 'hurt-comfort', 'Physical or emotional recovery with comfort from others.'),
('flavor', 'Alternate Universe', 'alternate-universe', 'Set in a setting differing significantly from canon.'),
('flavor', 'Slow Burn', 'slow-burn', 'Romance developing slowly over extended chapters.'),
('flavor', 'Found Family', 'found-family', 'Characters forming deep, familial bonds.')
ON CONFLICT (slug) DO NOTHING;

-- Warnings
INSERT INTO global_tags (tag_type, name, slug, description) VALUES
('warning', 'Major Character Death', 'major-character-death', 'Story features the permanent death of a primary character.'),
('warning', 'Graphic Depictions of Violence', 'graphic-violence', 'Explicit and visceral descriptions of physical harm.'),
('warning', 'No Archive Warnings Apply', 'no-warnings-apply', 'Story does not contain any mandatory archive warning triggers.')
ON CONFLICT (slug) DO NOTHING;
