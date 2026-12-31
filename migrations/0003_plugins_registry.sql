ALTER TABLE plugins ADD COLUMN permissions_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE plugins ADD COLUMN last_error TEXT;
