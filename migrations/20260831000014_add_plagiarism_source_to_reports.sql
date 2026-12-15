-- Migration: Add optional plagiarism source references to user_reports
-- Allows storing either a reference to an original work hosted on FF2K (plagiarism_source_work_id)
-- and/or a direct URL to the original work (plagiarism_source_url) for helpdesk tickets.

ALTER TABLE user_reports
ADD COLUMN IF NOT EXISTS plagiarism_source_work_id UUID REFERENCES works(id) ON DELETE SET NULL,
ADD COLUMN IF NOT EXISTS plagiarism_source_url TEXT;

