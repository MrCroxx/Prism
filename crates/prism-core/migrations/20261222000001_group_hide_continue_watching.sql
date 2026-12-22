-- Allow per-group opt-out from the Home Page "Continue Watching" strip
-- while still preserving individual watch progress and resume playback.

ALTER TABLE media_groups
ADD COLUMN hide_from_continue_watching INTEGER NOT NULL DEFAULT 0;
