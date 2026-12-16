-- Tokens per Turn (ADR-0093): what each model used, read from the Agent's own
-- session files after the Turn. A Turn has rows here only when all of its
-- usage could be read; `tokens_measured` says so. Turns from before this, and
-- every Turn that could not be read, stay 0: "not measured", never zero
-- tokens.

ALTER TABLE agent_turn ADD COLUMN tokens_measured INTEGER NOT NULL DEFAULT 0;

CREATE TABLE agent_turn_tokens (
    turn_id     TEXT NOT NULL REFERENCES agent_turn(id) ON DELETE CASCADE,
    model       TEXT NOT NULL,             -- as the Agent names it
    input       INTEGER NOT NULL,          -- fresh: neither read from nor written to the cache
    cache_write INTEGER NOT NULL,
    cache_read  INTEGER NOT NULL,
    output      INTEGER NOT NULL,          -- thinking included
    PRIMARY KEY (turn_id, model)
) WITHOUT ROWID;
