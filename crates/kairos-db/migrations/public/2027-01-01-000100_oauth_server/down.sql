-- Reverse of #459: removes the clients, the logins and the tokens of MCP
-- clients. Each MCP client must log in again.
DROP TABLE IF EXISTS oauth_tokens;
DROP TABLE IF EXISTS oauth_authorizations;
DROP TABLE IF EXISTS oauth_grants;
DROP TABLE IF EXISTS oauth_clients;
