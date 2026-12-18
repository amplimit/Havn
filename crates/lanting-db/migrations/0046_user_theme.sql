-- lanting — the theme each user sees the dashboard in (issue #497):
-- `light` or `dark`. NULL: they have not chosen, and the system's decides.
ALTER TABLE users ADD COLUMN theme TEXT;
