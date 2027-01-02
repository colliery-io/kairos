---
title: "Connect over MCP"
---

Get an agent's MCP client talking to a Kairos deployment: one streamable-HTTP session
against `/mcp`, authenticated, resolved to the right tenant, with the ninety-one
tools available.

**Before you start:** you need a bearer token for a principal that is a **member
of the tenant**. For an unattended client that means an API key — see
[Give an agent machine access](../give-an-agent-machine-access/). A human's OIDC
access token works identically for interactive use.

If your client speaks MCP streamable HTTP already, point it at
`https://<host>/mcp` with that bearer and skip to
[Tenant resolution](#tenant-resolution). The rest of this page is for wiring a
client by hand.

## Log in with OAuth

A client with OAuth needs no key. It opens the browser, and you sign in. This
works in two cases:

- The OIDC issuer has dynamic client registration.
- The deployment has `KAIROS_MCP_OAUTH` on. Then Kairos registers the client. See
  [Let MCP clients log in](../configure-an-oidc-issuer/#let-mcp-clients-log-in).

With Codex:

```sh
codex mcp add kairos --url https://<host>/mcp
codex mcp login --oauth-client-registration dcr kairos
```

With Claude Code, add the server and then run `/mcp` to log in:

```sh
claude mcp add --scope user --transport http kairos https://<host>/mcp
```

With `KAIROS_MCP_OAUTH` on, Kairos shows a page before it connects the client.
The page has the name of the app, the address that it returns to, your email,
and the organization. The app gives its own name, and Kairos does not verify it.
Select **Allow** only if you started the login.

The client gets what you can do through MCP, and nothing on `/api`. To see your
logins, send `GET /api/me/mcp-logins`. To end one, send
`DELETE /api/me/mcp-logins/<id>`. See
[REST API](../../reference/rest/machine-access/).

## The handshake

Three requests. All are `POST /mcp`; the transport is JSON-RPC over HTTP with
SSE-framed responses.

Send these headers on every request:

```text
Authorization: Bearer <token>
Accept: application/json, text/event-stream
Content-Type: application/json
```

Add `X-Tenant: <slug>` to that set now if this deployment resolves tenants by
header — check [Tenant resolution](#tenant-resolution) before you send
`initialize`, because getting it wrong fails at the first request rather than at
the first tool call.

### 1. `initialize`

```json
{"jsonrpc":"2.0","id":0,"method":"initialize","params":{
  "protocolVersion":"2025-06-18",
  "capabilities":{},
  "clientInfo":{"name":"my-agent","version":"1.0.0"}}}
```

The server keeps **no sessions**. The response has no `Mcp-Session-Id` header.
When a client sends that header, the server ignores it. Each request stands
alone, thus a restart of the server or a long idle time does not break the
connection. The result's
`serverInfo.name` is `kairos` and `serverInfo.version` is the deployment's
version — a useful assertion that you are talking to what you think you are.

Responses may arrive as plain JSON **or** as SSE framing (`data:` lines, with
priming events that carry no JSON-RPC payload). Parse both; do not assume one.

### 2. `notifications/initialized`

```json
{"jsonrpc":"2.0","method":"notifications/initialized"}
```

This answers **202**, not 200, and has no body. A client that insists on 200
will stall here.

### 3. `tools/call`

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
  "name":"whoami","arguments":{}}}
```

Tool output is **text**, in `result.content[]` entries of type `text` — short
codes, `key: value` lines, compact listings. It is not JSON to deserialize.
`whoami` returning your principal is the check that the whole chain works.

`tools/list` returns one profile of the ninety-one tools, frozen by name and
shape. Each one's arguments, defaults and refusals are in
[MCP tools](../../reference/mcp-tools/).

`/mcp` lists the work profile (59 tools). For the administration tools, add
`?profile=admin` to the URL, or `?profile=all` for each tool. See
[Profiles](../../reference/mcp-tools/#profiles).

The profile changes only the list. Kairos runs a call to a tool that the
profile does not list, with the usual checks of the rights. A client that
calls only the listed tools needs the URL of the right profile.

`uat/surfaces/mcp.ts` in the repository is a complete working client in about a
hundred lines — session handling, SSE parsing and tool-error handling included.
Copy from it rather than from this page if you are writing the transport
yourself.

## Tenant resolution

**There is no tenant argument on any tool.** The tenant comes from the
connection, and which mechanism applies depends on how the deployment was
configured ([Configuration → Tenant
resolution](../../reference/configuration/#tenant-resolution)):

- **An API key carries its own tenant.** Send nothing; it resolves itself. This
  is the case for most agents, and the reason a key is simpler than a token.
- **Subdomain tenancy** (`KAIROS_BASE_DOMAIN`): connect to
  `https://acme.<base-domain>/mcp` and the `Host` header resolves the tenant.
- **Single-tenant** (`KAIROS_SINGLE_TENANT`): the tenant is pinned and both
  subdomain and header resolution are skipped. Send nothing; an `X-Tenant`
  header is ignored.
- **Neither variable set**: send `X-Tenant: acme` alongside the bearer. This is
  the only case where the header does anything.

## Errors the client must handle

Two levels, and they are easy to conflate:

**Transport and auth errors** are HTTP statuses on the POST:

| Status | Meaning |
|---|---|
| `401` | No token, or an invalid one. The response carries an RFC 9728 `WWW-Authenticate` challenge whose `resource_metadata=` points at `/.well-known/oauth-protected-resource/mcp`, which an OAuth-capable client can follow to discover the authorization server: the issuer, or Kairos with `KAIROS_MCP_OAUTH` on. |
| `403` | Authenticated, but not a member of the resolved tenant — `MEMBERSHIP_REQUIRED`. Authenticating is not the same as belonging; add the principal to the organization. |

`/mcp` sits behind the same auth and tenant middleware as `/api`, so these are
the same failures with the same causes.

**Tool refusals** come back as `200` with `result.isError` set and the reason in
the text content. Treat those as data, not as transport failures — the text
carries the same stable codes the REST API uses (`FORBIDDEN` naming the missing
capability, `INVALID_TRANSITION` enumerating the allowed columns,
`RESTORE_BLOCKED`, and the rest). An agent that
retries a `FORBIDDEN` forever is the failure mode to design against; the
refusals are listed in [MCP tools → Refusal
codes](../../reference/mcp-tools/#refusal-codes) and
[Errors](../../reference/errors/).

Expect a live agent to meet `FORBIDDEN` on work it can see: a capability lost
to a reorg leaves the queue query working and every write refused
([Move work between boards](../move-work-between-boards/#agents-that-work-the-old-board)).

## Open each session with `whoami`

Call `whoami` and `my_boards` at the start of every session, and do not cache
the result across runs — capabilities change underneath a long-lived agent. Then
scope the work with `list_repositories` and
`board_items {board, repository}`. With the board of the agent's team, that is
the queue for one checkout
([Repositories as execution
scope](../../explanation/repositories-as-execution-scope/#the-agents-frame-is-the-checkout)).

The result of `board_items` has 200 items at most. A result can be a part of
the board. Then its first lines give the `offset` of the next part. Call the
tool again with that `offset`.

## Related

- [MCP tools](../../reference/mcp-tools/) — all ninety-one, with arguments and
  refusals
- [Give an agent machine access](../give-an-agent-machine-access/)
- [Connect the Claude Desktop app](../connect-claude-desktop/) — the same
  endpoint from the Desktop app, with a connector or a bridge
- [Capabilities and access](../../explanation/capabilities-and-access/)
- [Capabilities](../../reference/capabilities/)
