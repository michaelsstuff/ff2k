-- Migration: Add ban_and_nuke_user to moderation_action_type enum
-- Separates standard account ban ('ban_user') from destructive ban + content quarantine ('ban_and_nuke_user').

ALTER TYPE moderation_action_type ADD VALUE IF NOT EXISTS 'ban_and_nuke_user';

