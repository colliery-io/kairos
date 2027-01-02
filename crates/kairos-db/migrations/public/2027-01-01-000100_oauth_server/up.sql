-- #459: Kairos as the OAuth authorization server of /mcp (KAIROS_MCP_OAUTH).
--
-- PUBLIC, not one set of tables in each tenant schema: a client registers and
-- a browser starts a login before Kairos knows the person. A login names its
-- organization in organization_id.
--
-- No secret is here. Each token, code, cookie and form token is stored as the
-- SHA-256 (hex) of its value. The exceptions are upstream_nonce and
-- upstream_verifier: Kairos sends or compares the values, they live for 10
-- minutes, and they are of no use without the code of the issuer.
-- Re-runnable.

-- An MCP client that registered itself (RFC 7591).
CREATE TABLE IF NOT EXISTS oauth_clients (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    -- The name that the client gave. Kairos does not verify it.
    name           TEXT NOT NULL,
    redirect_uris  TEXT[] NOT NULL,
    -- The SHA-256 of the address that registered it, for the limit of an hour.
    source_hash    TEXT,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at   TIMESTAMPTZ,
    expires_at     TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS oauth_clients_created ON oauth_clients (created_at);
CREATE INDEX IF NOT EXISTS oauth_clients_expires ON oauth_clients (expires_at);

-- One login of a person with one client.
CREATE TABLE IF NOT EXISTS oauth_grants (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    client_id        UUID NOT NULL REFERENCES oauth_clients (id) ON DELETE CASCADE,
    user_id          UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    organization_id  UUID NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    resource         TEXT NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at       TIMESTAMPTZ NOT NULL,
    last_used_at     TIMESTAMPTZ,
    revoked_at       TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS oauth_grants_user ON oauth_grants (user_id, organization_id);
CREATE INDEX IF NOT EXISTS oauth_grants_client ON oauth_grants (client_id);
CREATE INDEX IF NOT EXISTS oauth_grants_expires ON oauth_grants (expires_at);

-- One authorization request: from /oauth/authorize to the use of its code.
CREATE TABLE IF NOT EXISTS oauth_authorizations (
    id                   UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    client_id            UUID NOT NULL REFERENCES oauth_clients (id) ON DELETE CASCADE,
    redirect_uri         TEXT NOT NULL,
    client_state         TEXT,
    code_challenge       TEXT NOT NULL,
    resource             TEXT NOT NULL,
    browser_hash         TEXT NOT NULL,
    -- The round trip to the OIDC issuer. NULL after the return.
    upstream_state_hash  TEXT UNIQUE,
    upstream_nonce       TEXT,
    upstream_verifier    TEXT,
    -- The person and the organization, after the sign-in: the first sign-in
    -- of a deployment can make the organization.
    user_id              UUID REFERENCES users (id) ON DELETE CASCADE,
    organization_id      UUID REFERENCES organizations (id) ON DELETE CASCADE,
    form_hash            TEXT,
    code_hash            TEXT UNIQUE,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at           TIMESTAMPTZ NOT NULL,
    used_at              TIMESTAMPTZ,
    grant_id             UUID REFERENCES oauth_grants (id) ON DELETE SET NULL
);
CREATE INDEX IF NOT EXISTS oauth_authorizations_client ON oauth_authorizations (client_id);
CREATE INDEX IF NOT EXISTS oauth_authorizations_expires ON oauth_authorizations (expires_at);

CREATE TABLE IF NOT EXISTS oauth_tokens (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    grant_id     UUID NOT NULL REFERENCES oauth_grants (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('access', 'refresh')),
    token_hash   TEXT NOT NULL UNIQUE,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at   TIMESTAMPTZ NOT NULL,
    -- When a newer refresh token took the place of this one. The row stays
    -- until it expires: its use after that time is the sign of a theft.
    replaced_at  TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS oauth_tokens_grant ON oauth_tokens (grant_id);
CREATE INDEX IF NOT EXISTS oauth_tokens_expires ON oauth_tokens (expires_at);
