---
title: "Install Kairos on Kubernetes with Helm"
---

Get a Kairos 0.28.0 deployment serving on a cluster you already run.

**Before you start**, have all four:

- A cluster and Helm 3.8 or newer (the chart is distributed as an OCI artifact).
- **A PostgreSQL the cluster can reach, with `pgvector` available.** The
  extension is a requirement, not an option: the first migration installs it, and
  a database that cannot is refused at startup with a message saying so. Managed
  Postgres offers pgvector on RDS, Cloud SQL and Azure; `pgvector/pgvector:pg16`
  is the upstream image with it added.

  If you are only trying Kairos out, you can skip this: the chart will stand a
  Postgres up for you. See [Trying it out without a
  database](#trying-it-out-without-a-database) — and do not use it for anything
  real.
- **An OIDC issuer with Kairos registered as an app.** The chart bundles no
  identity provider. If you have not registered the clients yet, do
  [Configure an OIDC issuer](../configure-an-oidc-issuer/) first — you need the
  issuer URL and audience before the chart will render.
- Your own OIDC `sub`, which becomes the deployment admin that provisions the
  first tenant.

Every value named below is specified in
[Configuration → Helm chart values](../../reference/configuration/#helm-chart-values).

## 1. Choose the tenancy mode

Set **exactly one** of these, and the choice drives DNS and TLS:

| Use | Set | Ingress | You need |
|---|---|---|---|
| One organization per host | `config.tenancy.baseDomain: kairos.example` — `acme.kairos.example` resolves to tenant `acme` | `ingress.tenancyMode: wildcard` routes the apex and `*.kairos.example` | Wildcard DNS and a wildcard certificate |
| A single organization | `config.tenancy.singleTenant: acme` | `ingress.tenancyMode: single` routes `ingress.host` | One A/AAAA record and one certificate |

Setting neither fails the render, and so does setting both:

```text
Error: execution error at (kairos/templates/deployment.yaml:1:4): config.tenancy:
set EXACTLY ONE of baseDomain (wildcard subdomain tenancy) or singleTenant
(single-tenant mode) — neither is set.
```

In wildcard mode, create the wildcard DNS record and issue the wildcard
certificate now — a DNS-01 cert-manager issuer, or a Secret you provide. The
rollout in step 4 will succeed without them and be unreachable.

## 2. Write a values file

Keep the database URL out of values by creating the Secret yourself:

```sh
kubectl create secret generic kairos-db \
  --from-literal=DATABASE_URL='postgres://kairos:PASSWORD@my-postgres:5432/kairos'
```

```yaml
# my-values.yaml
database:
  existingSecret: kairos-db          # the chart renders no Secret of its own
config:
  oidc:
    issuerUrl: "https://idp.example.com/"
    audience: "kairos"
  tenancy:
    baseDomain: "kairos.example"
  deploymentAdmins: "oidc-sub-of-the-first-admin"
ingress:
  enabled: true
  className: nginx
  tenancyMode: wildcard
  annotations:
    cert-manager.io/cluster-issuer: letsencrypt-prod
  tls:
    enabled: true
    secretName: kairos-tls
```

For an evaluation install, `database.url` inline and `config.tenancy.singleTenant`
are enough, and `ingress.enabled` can stay `false`.

Three values are load-bearing and the chart refuses to render without them —
each failure names itself, so you will not get a half-configured Deployment:

- `config.oidc.issuerUrl` — `config.oidc.issuerUrl is required (KAIROS-A-0016:
  bring your own OIDC issuer)`
- `config.oidc.audience` — the same, for the audience
- one of `database.url` / `database.existingSecret` — `database: set EITHER
  database.url (inline) OR database.existingSecret`

Then apply whichever of these describe your deployment:

- **Your issuer mints a distinct `aud` per OAuth client** (notably Google
  Workspace): make `config.oidc.audience` a YAML list of the client ids. A
  token matching any listed audience validates; there is no "any audience"
  mode.
- **Your GUI client is confidential** (again Google Workspace): set
  `config.webClientSecretExistingSecret` rather than `config.webClientSecret`,
  so the secret stays out of values and release history.
- **Your issuer's access token is opaque:** set `config.apiBearer: id_token`.
- **You front Kairos with your own gateway:** leave `ingress.enabled: false`
  and route to the Service yourself.
- **You want `KAIROS_PUBLIC_URL` or `KAIROS_WEBHOOK_SIGNING_KEY`** (needed for
  [Connect a git forge](../connect-a-git-forge/)): neither has a dedicated chart
  value. Set them through `extraEnv`.
- **You want a different number of replicas:** set `replicaCount` (default
  2). The pods share the background work through the job queue in the
  database, and each job runs on one pod. The `KAIROS_JOB_LIMIT_*` limits are
  for each pod. To let the cluster set the number of pods, set
  `autoscaling.enabled: true`. See [The job queue](../../explanation/job-queue/).
- **You scrape with the Prometheus Operator:** set
  `metrics.serviceMonitor.enabled: true`, which scrapes `/metrics`. Liveness
  probes go at `/healthz`, readiness at `/readyz`; the chart wires both already.

Leave `image.tag` empty so it tracks the chart's `appVersion`. Do not pin
`latest`; the chart never resolves it. Leave `config.devUi` at `false` — it
mounts the Swagger UI at `/api/docs`.

## 3. Install

```sh
helm install kairos oci://ghcr.io/colliery-io/charts/kairos \
  --version 0.28.0 -f my-values.yaml
```

`--version` is not optional in practice: the chart publishes no floating tag.

## 4. Wait for the rollout

```sh
kubectl rollout status deploy/kairos
```

The container applies pending **public** migrations on boot, before it binds,
so there is no migration Job to run and no ordering for you to arrange. While
they are outstanding `/readyz` answers 503 with `not ready: pending database
migrations`.

The startup probe covers that window. If a first boot against a large database
outlasts it, the pod is killed before it ever reports ready — raise
`startupProbe.failureThreshold`
([Probes](../../reference/configuration/#probes)).

## 5. Confirm the release

```sh
helm test kairos          # runs a Pod that curls /healthz
```

## 6. Provision the first tenant

A fresh install has no organizations. Log in through your issuer, then follow
[Provision a tenant](../provision-a-tenant/) — the `config.deploymentAdmins`
value from step 2 is what grants you the cross-tenant admin routes.

## Upgrading and rolling back

```sh
helm upgrade kairos oci://ghcr.io/colliery-io/charts/kairos \
  --version <new> -f my-values.yaml
helm rollback kairos
```

`helm rollback` rolls the process back, not the database: migrations are
forward-only. Take a dump before every upgrade, and roll the database back with
it — see [Back up and restore](../back-up-and-restore/).

Before it serves, the server applies the new public migrations and the new
tenant migrations of each organization. An upgrade thus needs no migration
step. The replicas take turns: a database lock lets one migrate at a
time. A failed migration of one organization does not stop
the server. That organization answers 503 `TENANT_NOT_READY`, and the server
log has the error. Repair the
schema and run `kubectl exec deploy/kairos -- kairos-server migrate-tenants`;
the organization serves again within 30 seconds.

One query finds the organizations with a pending tenant migration. The
server migrates only those organizations. A restart with no new migration
thus waits for one query, not one for each organization.

A migration waits for a table lock for 5 seconds at most. Then it fails,
and the log names the migration. Run `migrate-tenants` again when the
database is less busy. A migration with `CONCURRENTLY` can fail after it
starts the index. Postgres then keeps an INVALID index, and the next run
stops at that index. Drop it with `DROP INDEX CONCURRENTLY org_<slug>.<index>`,
then run `migrate-tenants`.

### The upgrade notes of a release

Each section below has the same form. Copy this form for a new release:

```md
### From 0.X to 0.Y

These changes of 0.Y show after the upgrade. They apply to Compose too.

- N migrations run: `name` (what it does), `name` (what it does).
- Locks: each migration that locks a large table, with the table, the lock
  and the time. Write "No migration locks a large table" when none does.
- Scans: each VALIDATE CONSTRAINT and each CONCURRENTLY index, with its
  table. Writes to the table continue during the scan.
- Each other change that an operator sees after the upgrade.
```

### From 0.12 to 0.13

Three changes of 0.13 show after the upgrade. They apply to Compose too.

- The migration `team_scaffold_removed` deletes the seed folders of a team
  that nobody edited. It has no down.
- The code index has a new schema. Every repository gets a full build after
  the upgrade, one at a time. Until the build of a repository ends,
  `kairos index update` on that repository fails with a schema-version error:
  wait for the build.
- Every repository follows the default branch of its forge now. The next
  fetch replaces a branch that a person set by hand in 0.12. Set it again
  with `kairos repos update <slug> --default-branch <branch>`.

### From 0.13 to 0.14

These changes of 0.14 show after the upgrade. They apply to Compose too.

- Six migrations run. One gives each tenant a "Forge" system user. The
  others add forge filters, forge refs, issue intake and two run columns.
- The forge webhook records every branch and pull request now, also with no
  short code. Set a filter on a repository to record fewer.
- To take issues, add the Issues event to the GitHub webhook. On GitLab, add
  Issue events. The import of open issues needs Issues: read on the read
  token. On GitLab it needs `read_api`.
- The code index builder downloads the SCIP tools of Go, TypeScript and
  Python when a repository first needs them. Each language takes a few
  hundred MB in `KAIROS_CODE_INDEX_DIR/tools/`.
- The dependency caches grow to `KAIROS_CODE_INDEX_DEPS_CAP_MB` (10 GiB by
  default). On a small disk, set a lower cap before the upgrade.
- `concurrency` of the summary model is now one limit for each server, not
  for each build. A rate limit makes a build wait, and a missing summary
  does not stop the build.
- After login, the browser opens the "For me" page at `/`. The boards are at
  `/boards`.

### From 0.14 to 0.15

These changes of 0.15 show after the upgrade. They apply to Compose too.

- Two migrations run: `item_external_refs` (a link from an item to a URI)
  and `task_state` (the live state of a task).
- Each note gets an id in its heading, like `n-3`. An old note gets one by
  its position when the server reads it. `append_note` returns the id.
- The MCP server has three more operations: `promote_note`, `set_state`,
  and `relationship: external` on `link_items`. The tool count is 70.
- The plugin has three new hooks: a question before a push, merge, rebase,
  tag or release; the Kairos rules once per session; and a reminder on a
  write to local memory. Update the plugin with `/plugin` to get them.

### From 0.15.0 to 0.15.1

A point release with fixes. No migration runs.

- The Compose file passes every documented setting to the containers. A
  local override for a setting of 0.14 can go.
- Drag-and-drop in the tree of the team pages works again in Chromium. It
  did not work from 0.13.0 to 0.15.0.
- The plugin tells you when the `kairos` CLI is older than the plugin or
  the server. Run `kairos self-update`.

### From 0.15.1 to 0.16.0

These changes of 0.16 show after the upgrade. They apply to Compose too.

Before the upgrade:

- Stop every old server before a new one serves. Do not run 0.15 and 0.16
  at the same time. A 0.15 server drops the new event batches of the outbox.
  Its write-back can also fail on the new unique indexes.
- Take a dump. The migrations below change data, and they have no down for
  the data.
- Look at the repositories that have a write token. After the upgrade,
  Kairos comments on the issue of each done or cancelled task, and closes
  it. This includes old tasks.

25 migrations run, 5 public and 20 for each tenant:

- Public:
  - `local_sessions_expires_at`: an index.
  - `event_outbox`: a new table for the events.
  - `writeback_jobs_dedupe`: it ends the duplicate queued write-back jobs.
    The oldest job stays.
  - `writeback_jobs_pr_key`, `writeback_jobs_issue_key`: a unique index on
    the queued jobs.
- Tenant, data: `item_notes` moves each note out of the content into a row
  of its own. `one_parent` keeps the oldest `parent` edge of an item. It
  removes each other one, and writes an `activity_log` row for each.
  `retention_more` fills in the item of the old relationship rows of
  `activity_log`. `embedding_dirty` marks each item, so the embedding sweep
  reads each item one time.
- Tenant, schema only:
  - `blocked_claims`, `board_parent_gate`, `board_owner_gate`,
    `board_blockers_gate`, `notification_reads`, `indexes`,
    `issue_writeback`, `api_key_scope`, `history_diffs`.
  - `item_search`: a stored tsvector for each item. Triggers write it.
  - A new kind of notification: `blocked_again_notification`,
    `blocker_cancelled_notification`, `claim_dropped_and_stale`,
    `key_expiring`, `proposal_decided`, `proposal_decided_validate`.

Locks and scans:

- `writeback_jobs_pr_key` and `writeback_jobs_issue_key` build their index
  with `CONCURRENTLY` on `public.jobs`. Writes to `jobs` continue. If one of
  them stops at the lock timeout, drop the INVALID index and migrate again
  (see above).
- `proposal_decided_validate` reads each row of `notifications` to validate
  its CHECK. Writes continue.
- `history_diffs` adds its CHECK `NOT VALID`. It reads no row.
- `indexes`, `retention_more` and `item_search` build plain indexes on
  `activity_log`, `notifications`, `webhook_deliveries` and the item
  tables. Writes to a table wait while its index builds. Reads continue.

Changes that people and agents see:

- A task starts in the entry column of its board. A create into another
  column gets 422. Move the task after the create.
- A note is a row of its own. `get_item` shows the notes after the content,
  and `append_note` writes no version of the content. History keeps a diff,
  with a full row every 10 versions.
- An edit or a move on a strategy board or an initiative board needs the
  `member` grant. Give `member` to each person who needs it.
- Only a person with the `approve_proposals` grant on the board of one end,
  or an organization admin, confirms or rejects a proposal. At first, only
  organization admins have it. The error `PERSON_DECIDES` is gone.
- A `blocks` edge needs the right to edit the blocked item. With rights on
  the source only, the call makes a proposal.
- An agent key can have a scope. A key from before the upgrade keeps all the
  rights of its person. A new agent key gets each capability except `purge`
  and `manage_structure`, so it does no administration of the organization. A refusal has
  the code `KEY_SCOPE`.
- The details of an error name the input with the key `field`. The key
  `argument` is gone.
- The REST lists of team pages have no content. Page history and
  announcements answer a list with `limit` and `offset` (default 50, at most
  200). CLI `--json` lists answer one envelope with `next_offset`.
- Retention deletes unread notifications after 180 days, and keeps 5 code
  indexes for each repository and ref. It keeps the `transition`, `cancel`
  and `board_move` rows of `activity_log` at every age.
- Each server holds one more database connection, for the event emitter.
- The MCP server has 78 tools. The CLI has new verbs, and each verb takes a
  name or a slug. Run `kairos self-update` and update the plugin with
  `/plugin`.

### From 0.16.0 to 0.16.1

These changes of 0.16.1 show after the upgrade. They apply to Compose too.

Before the upgrade, stop every 0.16.0 server before a new one serves, as
for 0.16. No test runs 0.16.0 servers and a 0.16.1 server together.

1 migration runs, for each tenant: `issue_sync`. It adds the table
`forge_issue_sync`. It adds one nullable column to `repositories` and one to
`item_links`. It lets `item_links.connection_id` be empty. It rewrites no
row, and every repository keeps the new import interval off.

- Locks: `repositories` and `item_links` are small tables. The CHECK and the
  FOREIGN KEY take a short lock. No migration locks a large table.
- Scans: no migration validates a constraint or builds an index with
  `CONCURRENTLY`.

Changes that people and agents see:

- A repository can import its open issues on an interval, with no webhook.
  An organization admin sets it: `kairos repos update --import-interval 15m`,
  the MCP tool `update_repository`, or the Admin page Repositories. The
  default is `off`. The shortest interval is 1 minute and the longest is 30
  days. The import and the interval need only the read token of the
  repository. They need no `KAIROS_PUBLIC_URL` and no webhook connection.
  `kairos repos import-status` shows the last run.
- The retention archive can go to a bucket. Set `KAIROS_ARCHIVE_TARGET` to
  `s3://bucket/prefix`. Credentials come from the AWS chain. Two optional
  settings, `KAIROS_ARCHIVE_S3_ENDPOINT` and `KAIROS_ARCHIVE_S3_REGION`, are
  for an S3-compatible store. The Helm values are
  `config.retention.archiveS3Endpoint` and `config.retention.archiveS3Region`.
  An `s3://` value with no bucket stops the server at start. Before this
  release, an `s3://` target made each retention pass fail.
- The code index of a Go project no longer fails with "The file go.mod
  changed after the build of the structure". The builder restores the Go
  files after each Go step. When another file changes, the builder builds the
  structure again once.
- A Python project can ask for another Python or another uv than the pinned
  ones. Set `KAIROS_CODE_INDEX_TOOL_DOWNLOADS=true`, and the builder fetches
  them from the internet. The default is off, and the builder fetches nothing. A failed
  `uv sync` now says what the project asks for.
- A repository shows each language whose edges are by name: `kairos repos
  show`, the MCP tool `get_repository`, and the field
  `code_index_scip_warnings` of `GET /api/repositories/{slug}`.
- JavaScript with `.mjs` or `.cjs` files, or with a `tsconfig.json` that has
  no `allowJs`, gets a SCIP index.
- The image build of a release no longer fails on a race in its smoke test.

### From 0.16.1 to 0.17.0

These changes of 0.17.0 show after the upgrade. They apply to Compose too.

Before the upgrade, stop every 0.16.1 server before a new one serves, as
for 0.16. No test runs 0.16.1 servers and a 0.17.0 server together.

2 migrations run, for each tenant:

- `initiative_cancel_mark` removes the foreign key from
  `task_cancellations.task_id` to `tasks`. The table now holds the cancel
  mark of a task or of an initiative. It changes no row.
- `request_keys` adds the empty table `request_keys` and 2 indexes on it.
  It reads and changes no row of another table.

- Locks: `task_cancellations` is a small table. The drop of the constraint
  takes a short lock. No migration locks a large table.
- Scans: no migration validates a constraint or builds an index with
  `CONCURRENTLY`.

Changes that people and agents see:

- `cancel_item` cancels an initiative, as it cancels a task. The initiative
  goes to the done column of its board with the mark "cancelled", and the
  card shows the mark. The tool refuses a strategy, an ADR or a document. The
  refusal names the route to retire it (KAIROS-A-0067).
- `transition_item` takes `claim: true`. For an initiative with no owner,
  the call makes you the owner and moves it in one step (KAIROS-A-0066).
- A refused move names the full path to the target column, for example
  "Discovery → Design → Decompose → Ready → Active". From a done column the
  refusal names `reopen_item`.
- 14 MCP write tools take an optional `request_key`. A second call with the
  same key in 24 hours writes nothing and returns the first answer. For the
  same key with other arguments, the tool refuses the call with
  `REQUEST_KEY_REUSED` (KAIROS-A-0065). The retention pass deletes the keys after 24 hours.
- The MCP tools accept a fixed list of aliases for some arguments, for
  example `query` for `q` and `id` for `short_code`. The schema of each tool
  lists them. Each other unknown argument is still refused.
- A wrong type of argument names the field and the type, for example
  `filter.entity_type must be a list of strings`.
- The `link_items` description has the table of the allowed source and
  target types. When the rules let the edge go in the other direction, the
  refusal says to swap source and target.
- When `add_team_member` or a grant cannot find a person, the refusal names
  how a person becomes a member of the organization on this deployment.
- `get_events` takes `unread: true`. A failed `edit_item` search that differs
  only in whitespace quotes the exact text to send. An unknown team lists
  the team slugs.
- `kairos mcp-proxy` takes `--profile admin` or `--profile all`. To get the
  admin tools in Claude Code, add a second server:
  `claude mcp add --scope user kairos-admin -- kairos mcp-proxy --profile admin`.
- The `kairos` MCP server of the plugin is now `kairos mcp-proxy`, so it
  needs the `kairos` CLI on the PATH. The proxy has timeouts (connect 5 s,
  request 60 s, `KAIROS_TIMEOUT`). It retries a read 2 times. It does not
  retry a write. A 502, 503 or 504, a timeout or a reset gives a short
  message with no HTML. The message says whether the server can have the write.
- `config.toml` in the config folder binds a repository to a deployment and
  its boards. `kairos config show`, `kairos config project` and
  `kairos config path` read and write it.
- `set_complexity` changes the complexity of an initiative after it is
  created.
- A code index session that starts in a folder above several checkouts lists
  them and keeps several open. A `checkout` argument picks one for each
  call.

### From 0.17.0 to 0.18.0

These changes of 0.18.0 show after the upgrade. They apply to Compose too.

Before the upgrade, stop every 0.17.0 server before a new one serves, as
for 0.16. No test runs 0.17.0 servers and a 0.18.0 server together.

4 migrations run, for each tenant:

- `code_index_citations` adds the empty table `code_index_citations`. It
  holds the ADR codes that the code of an index cites.
- `amends_relationship` replaces the CHECK constraint of
  `item_relationships.relationship` so that it accepts `amends`.
- `tool_refusals` adds the empty table `tool_refusals` and 1 index. It
  holds one row for each refused MCP call, with no argument values.
- `adr_revisit_metadata` adds 3 system metadata definitions for ADRs:
  `revisit_when`, `revisit_on` and `accepted_commit`.

- Locks: the new CHECK on `item_relationships` reads the table under a
  lock. The table is small (about 5000 rows on a large tenant), so the lock
  is short. No migration locks a large table.
- Scans: no migration builds an index with `CONCURRENTLY`.

The code index has a new schema (version 8). Every repository gets a full
build after the upgrade, one at a time. Until its build ends, the code
tools of a repository say that it has no index.

Changes that people and agents see:

- The local code index is no longer in the checkout. It is in
  `~/.cache/kairos/index/` (or `$XDG_CACHE_HOME/kairos/index/`, or
  `KAIROS_INDEX_DIR`). The CLI moves an old `.kairos/index.db` there on the
  first open, and writes no git exclude line. You can delete an empty
  `.kairos/` folder after the move.
- `.claude/kairos.local.md` gives a warning. Run `kairos config migrate` to
  write its values to a `[[project]]` of `config.toml`. The next release
  does not read the file. A board folder, or a checkout with no remote,
  gets a `[[project]]` with `path`. A session in a subfolder of a checkout
  uses the binding of the checkout.
- When the `kairos` server of the plugin has no login, no URL for its key,
  two logins, or a `config.toml` that does not parse, it starts with no
  tools. Its instructions give the reason and the command to run.
- `link_items` takes `amends`, from an ADR to an ADR: a new ADR that
  changes part of an old one. `get_item` of an ADR shows "Amended by" and
  "Amends" (KAIROS-A-0069).
- `kairos adrs check` reads the ADR codes that a tree cites. It fails on a
  missing or archived ADR, and it warns on a superseded one. Before an edit,
  the plugin shows the ADRs that the file cites. ADRs take `revisit_when`,
  `revisit_on` and `accepted_commit` (KAIROS-A-0070).
- The code index finds ADR citations. The `references` code tool takes an
  ADR code, and `get_repository` lists the ADRs that the code cites.
- The REST write routes take an `Idempotency-Key` header. A replay gives
  the first answer with `Idempotent-Replayed: true`.
- `mcp-proxy` retries a write that carries `request_key`, and the
  idempotent writes.
- The admin MCP tool `refusal_counts` gives the refused MCP calls by tool
  and code. The retention pass deletes the rows after 90 days.
- More refusals name their field: `details.field`, `parameter` or `header`.
  No refusal shows the text of a library.
- Some MCP arguments have new names, and the old names stay as aliases:
  `set_transition` takes `from_column` and `to_column`, `my_boards` takes
  `board_level`, and the metadata definition is `definition`. A reference
  of a person accepts `me` in more tools.

### From 0.18.0 to 0.18.1

0.18.1 repairs the release of 0.18.0. It has no migration and no new
setting. A 0.18.0 server and a 0.18.1 server can serve together.

- The CLI of 0.18.0 did not build for Intel macOS, so the release has no
  CLI tarballs and `kairos self-update` cannot install 0.18.0. 0.18.1 has
  all four tarballs again. The image of 0.18.1 is the same code as 0.18.0.

### From 0.18.1 to 0.19.0

These changes of 0.19.0 show after the upgrade. They apply to Compose too.

Before the upgrade, stop every 0.18.1 server before a new one serves. No
test runs 0.18.1 servers and a 0.19.0 server together.

9 migrations run, for each tenant:

- `template_sections` adds the empty table `template_sections`: the typed
  sections of a template.
- `notices` adds the empty tables `notices` and `notice_mutes`, the column
  `notifications.agent_key_id`, and the kind `notice` to the CHECK of the
  kind of the notification tables. `notices_validate` validates that CHECK.
- `item_watches` adds the empty table `item_watches` and the kind `watch`
  to the same CHECK. `item_watches_validate` validates it.
- `dictionary_template` adds the system template "Dictionary".
- `section_checks` adds the empty table `section_checks` and its foreign
  key to `documents`. `section_checks_validate` validates the key.
- `section_type_ears` lets a typed section have the type `ears`.

- Locks: `notifications` can be large, so the migration adds its new
  CHECK `NOT VALID`, and the next migration validates it. A validate reads each
  row and does not block a write. The other changes touch new or small
  tables. No migration builds an index with `CONCURRENTLY`.
- After the upgrade, a pass named `section-checks` checks the documents
  whose template has typed sections, up to 500 in each run of 60 s.

1 new setting:

- `KAIROS_NOTICE_LIMIT_PER_HOUR`: the notices that one agent key, or one
  person with no key, can send in one hour. The default is 20. 0 turns the
  limit off.

Changes that people and agents see:

- A team has a stand-up page: open it from the team page or the delivery
  board. It goes around the people of the team, then the tasks that no one
  claims.
- A template can name typed sections: `free`, `plain` (the plain-language
  checker and its word list) or `ears` (each list item is an EARS
  requirement). Kairos refuses an MCP write of a document that does not
  pass its typed sections, and saves nothing. Kairos saves a web write, and
  the document shows that it does not pass.
- The organization has one dictionary, a document on the board `strategy`.
  `get_item` ends with the terms that the item uses, and the web links each
  term to its meaning.
- A person can watch an item, with or without its children, and can send a
  notice to a person or to a team. An agent key sends notices for its
  person.
- `.claude/kairos.local.md` is no longer read. Run `kairos config migrate`
  once in each checkout that has the file. Then remove the file.
- A `.kairos/index.db` is no longer moved. Run `kairos index update` once
  and delete the old file. The `moved_from` field of `kairos index status
  --json` is gone.
- The image holds the CLI tarballs of its version (about 60 MB). The server
  serves them at `/cli/<file>`. `kairos self-update` downloads the tarball
  and its `.sha256` from the server. An upgrade of the CLI needs no access
  to github.com.
- A CLI of 0.18 cannot read a link that is a path. When `KAIROS_PUBLIC_URL`
  is not set, run `kairos self-update --version 0.28.0` once. That command
  downloads from GitHub. The next upgrades use the server.

### From 0.19.0 to 0.19.1

These changes of 0.19.1 show after the upgrade. They apply to Compose too.

0.19.1 does not have these routes (KAIROS-T-0743):

- `PUT /api/boards/{id}/code-sequences/{item_type}`. Only the Metis
  importer used it. The importer is gone too.
- `GET /api/teams/{id}/work-documents`. The web app stopped reading it
  when the documents of a team became part of the team tree
  (`GET /api/teams/{id}/tree-items`).
- `GET /api/repositories/{slug}/site/publishes`. The repository still
  shows its live publish (`site.published` of `GET /api/repositories/{slug}`).

Other changes of 0.19.1:

- The `kairos` CLI has no feature `llama`, and the plugin does not read
  `KAIROS_INDEX_SUMMARIZE`. The summaries of the code index come from the
  pool of the Kairos server (KAIROS-T-0743).
- The code index (KAIROS-T-0746) has no migration and no new setting. The
  server reads only the code indexes of its schema version (8). A
  stored index of an older version (7, from a 0.18 worker) counts as
  missing. `fetch_index` and `kairos index update` no longer get an error
  500 for it.
- When a repository has only indexes of an older version, the nearest-index
  lookup answers "no index yet" and adds a build of the repository. The
  sweep also builds such a repository at once. When the server stores the
  new index, it deletes the indexes of the older version. You do not delete
  them by hand.
- The CLI does not build an index. The CLI has no `kairos index build` and
  no `kairos index --full` now. The server builds the index of each
  repository, and `kairos index update` takes it as its base.
- `kairos index update` has no `--rust-edges` (or `--scip`) now. It runs no
  SCIP indexer, because a SCIP run indexes the whole workspace. The changed
  code has its calls by name until the next index that the server builds.
- A deployment with no builder of the code index (no
  `KAIROS_CODE_INDEX_DIR`) cannot make the first index of a repository now.
  Set `KAIROS_CODE_INDEX_DIR` to turn on the builder.
- `kairos index update` and `fetch_index` move a local index of an older
  version aside. They rename it to `index.db.schema<N>.bak` in the same
  folder, and take a new base index from Kairos. You can delete the `.bak` file.
- With no local index and no index in Kairos, `kairos index update` builds
  nothing. It says why, and what to do.

Changes to the tools of the builder:

- The Rust toolchain of the builder changes from 1.93.0 to 1.99.0, the
  release of the std source that rust-analyzer reads. At the first start,
  the server downloads `rustc`, `cargo` and `rust-std` 1.99.0 (about
  170 MB) into `KAIROS_CODE_INDEX_DIR/tools/`. It unpacks them to
  `tools/rust-1.99.0/`. With no network, put these 3 files in `tools/`
  before the start. After the start, you can remove `tools/rust-1.93.0/`
  and the 3 archives `*-1.93.0-<target>.tar.gz`.

New settings:

- `KAIROS_CODE_INDEX_SCIP_MEMORY_MIB`: the memory in MiB that the
  rust-analyzer SCIP run needs. The default is 6144. 0 turns the check off.
  When the memory limit of the container is less, the run does not start.
  Then Rust gets its edges by name, with a warning.

What to set:

- The memory of the worker: the packaged limit is 8 GiB. Keep it, or
  increase it. The SCIP run of a repository of about 700 Rust files uses
  about 4.7 GiB.
- Builds in the API server (no worker): the Helm limit of the API pods is
  512 MiB, so the SCIP run of Rust does not start. Use a worker, or set
  `KAIROS_CODE_INDEX_SCIP_MEMORY_MIB` lower for small repositories.
- `KAIROS_CODE_INDEX_THREADS` does not change the memory of the SCIP run.
  Keep your value.

Changes that people and agents see:

- When the SCIP run of rust-analyzer fails, the warning of the build gives
  the exit status or the signal (signal 9: "out of memory?"). It also gives
  the last lines of the output and the log of rust-analyzer.
- One server does one SCIP run of rust-analyzer at a time. Other builds
  wait for it.
- The web app shows the user name (`@name`) of each person. It shows it
  in the lists of members, in the claim and next to the author of a note.
- In the note box and the content editor of an item, type `@` and some
  letters. A list shows the people of the board of the item. Use the arrow
  keys and Enter, or a click, to put `@<user name>` in the text. Escape
  closes the list.
- The REST lists of team members and board members give `user_name`. The
  claim gives `user_name`, and each note gives `author_user_name`. An older
  client ignores these fields.
- `kairos config migrate` also moves the file of a folder with no origin
  remote, such as a board folder. It writes a `[[project]]` with `path`,
  as `kairos config project` does. `--path` names the folder by its path
  also when it has an origin remote. 0.19.0 refused these folders.

### From 0.19.1 to 0.20.0

These changes of 0.20.0 show after the upgrade. They apply to Compose too.

- The code index builder indexes the head of each open pull request and
  each tag, not only the default branch (KAIROS-T-0750). The first sweep
  after the upgrade adds a build job for each repository with a new target.
  A target is a tag or a pull request head in the window of
  `KAIROS_CODE_INDEX_REF_DAYS` (30 days). One job builds at most 4 targets.
  The next sweeps build the rest. Set `KAIROS_CODE_INDEX_REF_DAYS=0` to
  index each tag and each open pull request, or a smaller number to index
  fewer.
- The retention of the code indexes is by the kind of the ref
  (KAIROS-T-0751). The default of `KAIROS_CODE_INDEX_KEEP` is 10, not 5. A
  deployment that set `KAIROS_CODE_INDEX_KEEP` keeps its value: it applies
  to the default branch and the other branches. The index of a pull request
  goes `KAIROS_CODE_INDEX_PR_DAYS` (7) days after the builder last saw it as
  a target. A commit that a tag points at stays.
- The list of the indexes shows each ref of a commit with its kind. That is
  `kairos repos indexes`, the GUI and the API field `refs`.

### From 0.26.0 to 0.27.0

A team or the organization owns each document and each ADR (KAIROS-A-0094).
These changes show after the upgrade. They apply to Compose too.

- Upgrade the server, the CLI and the plugin together. The old names have no
  shim. An old CLI or an old plugin sends `board` for a document, and the
  server refuses it. The refusal says what to send.
- These things go: the board of a document (`board_id`), the route
  `PATCH /api/documents/{short_code}/board`, and the capabilities
  `manage_documents` and `manage_adrs` on a board. The owner takes their place:
  `team` or `organization: true`, and the route
  `PATCH /api/documents/{short_code}/owner`.
- A person who wrote documents or ADRs only through a grant on a board cannot
  write them now. Add the person to the owner team. Only an organization admin
  writes the documents and the ADRs of the organization.
- 5 tenant migrations run:
  - `doc_owner_team` gives each document and each ADR the team of its board. A
    document of a strategy board and an ADR with no team get the organization.
    Each code stays. `doc_owner_team_validate` validates the foreign keys.
  - `write_docs_capability` gives `write_docs` to each agent key that had one of
    the two capabilities. It deletes the grants of the two on the boards.
  - `documents_have_no_board` removes the column `documents.board_id`.
  - `dictionary_of_the_organization` changes one line of the template
    `dictionary`. A public migration does the same for new tenants.
- `write_docs_capability` writes a WARNING for each deleted grant, with the
  board, the id of the user and the capability. Each WARNING is in the log of
  Postgres, not in the output of Kairos. Keep it: it is the list of the people to
  add to a team.
- A WARNING with `ONLY GRANT` names a person who has no other grant on a strategy
  or initiative board. That person cannot own an item of the board now. Grant
  `member` on the board to a person who must own its items.
- Locks: `doc_owner_team` writes each row of `documents` and `adrs` one time and
  builds an index on each. Writes to the two tables wait until it ends.
  `documents_have_no_board` locks `documents` for a short time.
- Scans: `doc_owner_team_validate` reads `documents` and `adrs`. Writes continue
  during the scan.
- A dictionary of the organization stays. A dictionary that a team owns cannot
  come back from the archive.

An ADR has no board now. It has one of three states: draft, decided or superseded
(KAIROS-A-0095). These changes show too:

- These things go: the ADR boards, the board level `adr`, the move of an ADR
  (`POST /api/adrs/{short_code}/transition`), and the argument `adr_board` of
  `create_team`. An ADR names its owner in the create: `team` or
  `organization: true`.
- These things come: `POST /api/adrs/{short_code}/decide` and `/reopen`,
  `PATCH /api/adrs/{short_code}/decision` and `/owner`, the MCP tool
  `set_adr_state`, and `kairos adrs decide`, `reopen`, `decision` and `move`.
- 3 migrations run. `adr_state` gives each ADR a state from its column:

  | Column | State |
  |---|---|
  | Draft, Discussion | `draft` |
  | Decided | `decided` |
  | Superseded | `superseded` |
  | A different name | `decided` in a done column, else `draft`. A WARNING names it. |

- `adr_state` then marks a draft as decided when it has a decision maker **and** a
  decision date. A WARNING names each one. To keep a draft, run
  `kairos adrs reopen` after the upgrade. A draft with a date and
  no name stays a draft, and a WARNING names it.
- `adr_state` makes an ADR superseded when a decided ADR has a `supersedes` edge to
  it, also when its card was in a different column. A WARNING names each one. An ADR
  in the column Superseded with no such edge stays superseded, with a WARNING.
- `adrs_have_no_board` deletes the ADR boards, with their transitions and grants.
  The rows of the boards stay, so the old activity keeps its names. A link to an
  old ADR board opens the list of the ADRs of its owner.
- `adrs_have_no_board` writes a WARNING for each deleted grant and for each
  dispatch target on an ADR board. It writes one for each agent key with a list
  of boards that has an ADR board. Such a key writes no ADR through it. It needs
  `write_docs` and the delivery board of the owner team.
- A key with `write_docs` and a list of boards that has a delivery board can write
  the ADRs of that team now.
- A person who had `approve_proposals` on an ADR board only cannot decide the
  proposals of its ADRs now. Grant it on the delivery board of the owner team.
- Remove `adr_board` from `config.toml`. The CLI ignores it.

An item can show images now (KAIROS-A-0091). These changes show too:

- 4 migrations add the empty tables `images`, `image_bytes`, `image_uses` and
  `image_removals`, and the triggers that fill `image_uses`. No row changes.
- Kairos keeps the images in Postgres. Set `KAIROS_IMAGES_STORE=s3` to keep each
  new image in a bucket. The page
  [Configuration](../../reference/configuration/) gives the variables.
- 2 migrations change one sentence of the template `support`: one for each tenant,
  and one for new tenants. A template that you changed keeps its text.

### From 0.27.0 to 0.27.1

0.27.1 has no migration, no new setting and no breaking change. These changes
show after the upgrade. They apply to Compose too.

- No migration locks a large table, and no scan runs.
- Upgrade the server before the CLI. A 0.27.0 server refuses `--keep-state`,
  `--stream` and `kairos boards move-tasks`, because it does not know the fields.
- The Stand-ups page shows one more section: the stand-up of each delivery stream
  that has a team of the person. Kairos computes it from the teams, so there is
  nothing to set.
- The boards of initiatives and strategies have a stream filter and lanes by team.
- A move to a different board does the same as before. With `keep_state`, the task
  keeps its column, its claim and its dates.
- `kairos boards move-tasks` moves each live task of a board to a different board.
  The two move dialogs of the web have the switch "Keep the state", off at first.

### From 0.27.1 to 0.28.0

0.28.0 has 2 migrations, no new setting and no breaking change. These changes
show after the upgrade. They apply to Compose too.

- 1 migration adds the empty table `reminders` and the notification kind
  `reminder`. The next one validates the check of the kind. No row changes.
- The validation reads each row of `notifications`. It does not block a write.
- A person or an agent can set a reminder on an item. The pages
  [Read your notifications](../read-your-notifications/#reminders) and
  [MCP tools](../../reference/mcp-tools/#set_reminder) tell you how.
- A new periodic pass, `reminders`, runs each 60 seconds on the servers of the
  API.
- `KAIROS_NOTICE_LIMIT_PER_HOUR` limits reminders too, with a separate count.
- A due reminder puts its item on the **For me** page, with a **Done** button.
- The work profile of MCP has 59 tools. 5 of them are new.

### Which CLI and plugin work with a server

The server and the web GUI have one version. The CLI and the plugin have
their own. The server states the oldest CLI and the oldest plugin that it
accepts, on `GET /version`. The CLI and the plugin state the oldest server
that they work with.

| Part | Oldest that works |
|---|---|
| CLI | 0.27.0 |
| Plugin | 0.27.0 |
| Server, for a CLI or a plugin | 0.27.0 |

A part below a minimum must update. A part above it does not. A minimum goes
up only for a change that breaks the part.

## Trying it out without a database

`helm install` with nothing but the two OIDC values works, because the chart
stands a PostgreSQL up inside the release:

```sh
helm install kairos oci://ghcr.io/colliery-io/charts/kairos \
  -n kairos --create-namespace \
  --set config.oidc.issuerUrl=https://idp.example.com/ \
  --set config.oidc.audience=kairos \
  --set config.tenancy.singleTenant=demo
```

That exists because Kairos requires `pgvector`, and asking someone to find a
Postgres with a particular extension before they can see the product is a poor
first afternoon.

**Do not run it in production.** One replica, one PVC, no backups, no failover,
and a password that sits in your values and your release history. When you are
past evaluating, turn it off and point at a managed instance:

```yaml
postgresql:
  enabled: false
database:
  url: "postgres://kairos:PASSWORD@my-postgres:5432/kairos"
```

You do not have to remember to do both. `postgresql.enabled` is **unset** by
default, which means *on unless you name a database* — so adding `database.url`
is enough, and every release that already exists keeps the database it has
through an upgrade without any edit. Setting `postgresql.enabled: true` *and* a
`database.url` is refused when the chart renders, because that is asking for two
databases and picking one for you would either abandon yours or quietly stand a
second up beside it.

## Evaluating without an identity provider

Kairos requires an OIDC issuer, which for an evaluator means running Dex by hand or
standing up a cloud OAuth client before seeing the product at all. So the chart can
stand a Dex up inside the release, the same way it can stand up a PostgreSQL.

You need three things: an ingress, an email, and a bcrypt hash.

```sh
# The chart ships NO default password. Generate one — nothing to install:
HASH=$(docker run --rm httpd:2.4 htpasswd -bnBC 10 "" 'your-password' | tr -d ':\n')

helm install kairos oci://ghcr.io/colliery-io/charts/kairos \
  -n kairos --create-namespace \
  --set ingress.enabled=true \
  --set ingress.tenancyMode=single \
  --set ingress.host=kairos.example.com \
  --set config.tenancy.singleTenant=demo \
  --set dex.adminEmail=you@example.com \
  --set-string dex.adminPasswordHash="$HASH"
```

No `config.oidc.issuerUrl` and no `config.oidc.audience`: both are derived from the
bundled Dex. You get a PostgreSQL too, since naming neither gets you both.

**Do not run it in production, and mean it more than you did for the database.** One
replica, **in-memory storage — so every restart rotates the signing keys and
invalidates every token in flight** — one static user, and a password hash in your
values and your release history. There is no user lifecycle, no password reset, no
MFA, and no audit trail. Point `config.oidc.issuerUrl` at a real issuer before
anybody who is not you logs in:

```yaml
config:
  oidc:
    issuerUrl: https://idp.example.com/
    audience: kairos
```

As with the database you do not have to remember to turn the bundle off.
`dex.enabled` is **unset** by default, meaning *on unless you name an issuer* — so
adding `issuerUrl` is enough, and every release that already exists keeps its issuer
through an upgrade without any edit. Setting `dex.enabled: true` *and* an
`issuerUrl` is refused at render time, because that is asking for two issuers.

### Why this one needs an ingress

The bundled PostgreSQL does not, and the difference is worth understanding rather
than working around.

An OIDC issuer URL is not just an address to fetch from — it is an **identity**. Dex
stamps it into the `iss` claim of every token it mints, and Kairos rejects a token
whose `iss` is not the issuer it was configured with. So the URL has to be the same
string in two places that see the cluster differently: the browser being redirected
to log in, and the server validating the token afterwards.

An in-cluster Service name like `http://kairos-dex:5556/dex` cannot be that string,
because a browser cannot resolve it. So the chart routes Dex at `/dex` on your
ingress and uses that public URL for both sides. The server then reaches its own
issuer by hairpinning out through the ingress and back — which works, and is another
reason this is for evaluation rather than production.

If TLS is not enabled on the ingress the issuer is `http://`, which browsers
increasingly dislike for a login form. Enable `ingress.tls` for anything beyond a
first look.

## Using a hosted embedding model

Retrieval works out of the box: the model ships inside the image and needs no
configuration. To use an OpenAI-compatible endpoint instead:

```yaml
embeddings:
  url: "https://api.openai.com/v1"
  model: "text-embedding-3-small"
  existingSecret: "kairos-embed"      # holding KAIROS_EMBED_API_KEY
```

The key follows the same pattern as `database.url` — inline as `embeddings.apiKey`
or from a Secret you already keep. A local Ollama needs no key at all. Setting
`embeddings.provider: none` turns embeddings off entirely; search still works,
from text alone.

## Related

- [Configuration](../../reference/configuration/) — every value and variable
- [Configure an OIDC issuer](../configure-an-oidc-issuer/)
- [Provision a tenant](../provision-a-tenant/)
- [Back up and restore](../back-up-and-restore/)
