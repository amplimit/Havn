-- havn — the language each user reads the dashboard in (issue #423):
-- `en` or `zh`. NULL: they have not chosen, and the browser's decides.
-- Apart from an agent's `config.language`, which sets what Havn writes for
-- the agent.
ALTER TABLE users ADD COLUMN language TEXT;
