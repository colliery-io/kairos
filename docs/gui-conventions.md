# Kairos GUI conventions (`crates/kairos-web`)

Established by KAIROS-T-0039; **binding for the GUI fan-out tasks
(KAIROS-T-0040 boards, T-0041 item detail, T-0042 search, T-0043 admin,
T-0044 activity) and everything after them.** Architecture decisions come
from KAIROS-A-0015 (Leptos CSR, Aurora, served at `/`), A-0010
(PKCE), and A-0013 (single artifact); this document is the how.

The design rules come from the Kairos document KAIROS-D-0024. Section 2
gives each rule in one line and the look, "Signal" (KAIROS-A-0092).
Section 7 names the components that each page uses. When this file and
KAIROS-D-0024 do not agree, KAIROS-D-0024 is correct: change this file.

Read Aurora's `PATTERNS.md` (rustdoc: `cargo doc -p
colliery-io-aurora`; source repo: github.com/colliery-io/aurora-dark)
before building a screen — it is the pick-by-intent component guide this
document builds on.

---

## 1. Build and serve

- **Toolchain: trunk** (`Trunk.toml` in the crate). Chosen over
  cargo-leptos deliberately: cargo-leptos earns its keep for SSR/hydrate
  dual-target builds; A-0015 fixes CSR-only, for which trunk is the
  standard Leptos 0.8 path (the aurora gallery uses it too). Entry point:

  ```
  angreal web build            # dev bundle → crates/kairos-web/dist/
  angreal web build --release  # the wasm-release profile (opt-level z, LTO) + wasm-opt
  ```

  The task provisions the `wasm32-unknown-unknown` target and trunk
  itself (pinned `cargo install` into `target/tools/` if not on PATH —
  never Homebrew).

- **Serving** (`kairos-server::web`, mounted as the router fallback):
  - **dev**: `KAIROS_WEB_DIST=crates/kairos-web/dist` on the server env.
    Iterate with `trunk watch` in `crates/kairos-web/` + a running
    server; reload the browser. (`trunk serve` is NOT the flow — the SPA
    needs its same-origin `/api`.)
  - **release (what ships, A-0013)**: assets are **embedded in the
    binary** via the server's off-by-default `embed-web` cargo feature:
    `angreal web build --release`, then `cargo build -p kairos-server
    --release --features embed-web`. Plain `cargo build` never needs
    wasm tooling; without dist/embed the server serves a placeholder
    page at `/` that says how to build the GUI.
  - SPA fallback semantics: asset paths serve the asset; route-like
    paths serve `index.html`; `/api`, `/mcp`, `/scim`, `/ws`,
    `/healthz`, `/readyz`, `/metrics`, `/.well-known` are **reserved**
    and 404 with the S-0005 envelope. Trunk content-hashes asset names,
    so assets ship `Cache-Control: immutable`; `index.html` is
    `no-cache`.

- **The Markdown editor is vendored** (KAIROS-T-0903). Its source is
  `crates/kairos-web/editor`, and the built files are in
  `crates/kairos-web/vendor/editor`. A build of Kairos needs no npm.

  ```
  angreal web editor           # build the vendored files again
  angreal web editor --check   # fail when they are not what the source gives
  angreal test editor          # the tests, in Node and in Chromium
  ```

  `KairosEditor.mount(element, options)` gives `get`, `set`,
  `setReadonly` and `destroy`; `editor/src/index.js` describes them.
  `get()` gives `{ text, sure, reason }`. When `sure` is false, show the
  changes before a save: text can be different that the person did not
  touch.

  After a build, write the new file names in `index.html`. A unit test in
  `src/app.rs` fails until they match `vendor/editor`.

- **The content editor has three modes** (KAIROS-T-0904,
  `pages/editor.rs`). Write is the vendored editor in place
  (`pages/editor/write.rs`). Markdown is the text area. Preview is the
  rendered text. The modes edit one text, the signal `content`, so the
  draft and the conflict dialog are the same in each. The browser keeps
  the choice (`kairos.editorMode`). The files load when a person edits.
  When they do not load, the Markdown mode opens with a message.
  - Call `Writer::pull` before you read or replace the text: the editor
    tells of an edit a short time after it.
  - `unsure` goes with the text. A save of an unsure text shows its
    changes and asks. Each save goes through `save_as`, which asks.
  - The editor and the renderer read the documents in
    `crates/kairos-markdown/tests/documents`. The browser test
    `editor/test/browser/reader.test.mjs` compares the two and lists each
    difference.
  - "/", "@", images and the paste (KAIROS-T-0905) are in the bundle of
    the editor, in `editor/src/insert`, so the `.wasm` stays small. The
    page gives the editor its services (`pages/editor/services.rs`): the
    requests, the people of the board, the place of the template and the
    upload. Put a new insert there, and add it to the random edits in
    `editor/test/browser/page.js`: they prove that no other text changes.

- **Host builds stay green**: the whole app lives in the crate's lib
  target, so `cargo build/clippy/test --workspace` compiles it natively
  (browser APIs are compile-time fine, runtime-wasm-only). Pure helpers
  (encoders, mirrors) get host unit tests.

### Dev loop against the compose stack

```sh
angreal services up                      # postgres + dex
angreal web build                        # or: trunk watch, in a second shell
angreal db seed                          # demo tenant fixture
DATABASE_URL=postgres://kairos:kairos@localhost:41432/kairos \
  OIDC_ISSUER_URL=http://localhost:41558/dex \
  OIDC_AUDIENCE=kairos-web \
  KAIROS_SINGLE_TENANT=demo \
  KAIROS_WEB_DIST=crates/kairos-web/dist \
  KAIROS_LOG_FORMAT=pretty \
  cargo run -p kairos-server -- serve
# → http://localhost:41080  (alice@kairos.test / alice-password)
```

Two dev-stack facts worth knowing (both are deployment config, not code):

- **`OIDC_AUDIENCE=kairos-web` for GUI work.** Dex stamps `aud` with the
  requesting client id, and the GUI's client is `kairos-web`
  (`.angreal/dex/config.yaml`). Browse via `localhost`, not `127.0.0.1`.
  API/CLI-focused work uses `kairos-cli` tokens instead — a server
  accepts one audience, pick per what you're exercising. Production IdPs
  put one deployment-wide audience on all first-party clients (A-0010),
  so this fork is dev-only.
- **Any localhost port 8080–8099 works for PKCE (KAIROS-T-0050).** The
  `kairos-web` client registers `http://localhost:{8080..8099}/callback`,
  so several `kairos-server` instances can each do a real browser PKCE
  login on their own port concurrently. Dex v2.43.1 exact-matches the
  redirect URI (verified: an out-of-range port is rejected at the
  approval step, not at authorize), so stay inside the range. This
  retires the old CDP Fetch-interception / port-queue workarounds the
  early GUI wave needed; use a real login on a port in the range. Note:
  the shared dev Dex must be restarted (`angreal services reset`) after
  a config change for a new range to take effect.
- **`KAIROS_SINGLE_TENANT=demo`** pins the tenant — a browser on
  `localhost` has no tenant subdomain and sends no `X-Tenant`.

## 2. Design system: Aurora, tokens only

### The design rules (KAIROS-D-0024)

Each page obeys these rules:

- **The title first.** On a card and on a page, the title is the first
  and the strongest text.
- **A page does not repeat itself.** A card shows only the facts that
  its page does not give.
- **Read first.** Content shows as a page. The edit controls show after
  the person asks to edit.
- **One primary action.** A page has one filled button: the most likely
  next step. The other moves are in its menu. Rare and dangerous actions
  are in a More menu.
- **Empty is closed.** A thing with no value is one "Add" line, not an
  open form.
- **Settings are not chrome.** The theme, the code preview, the agent
  keys, the admin pages, the docs sites and the log out are in the user
  menu.
- **One name, one place.** The name of a team opens the page of the
  team, from each place.
- **Text does not explain a control.** A page has at most one line
  below its title. A panel has no caption. A control that needs a sentence
  gets a better label. A fact that a person needs goes to "About" or to a
  confirmation.
- **A delete asks.** The dialog says what goes with the thing, and when
  Kairos refuses. The same rule is for an action that takes a right away.

### The look: Signal (KAIROS-A-0092)

Signal is the look of Kairos in each theme. It is not a choice in the
theme menu.

- Signal is a set of token overrides. The `:root` block at the top of
  `app.css` sets the text sizes (`--fs-*`), the spacing (`--space-*`),
  the control heights (`--h-*`) and the corners (`--radius-*`).
- Since Aurora 0.7.3 the components take their padding, their gap and
  their font size from tokens (`--pad-*`, `--gap-*`, `--fs-*`). The
  same block sets the ones that Signal changes: the button, the input,
  the pill, the chip, the panel, the card, the nav link, the table, the
  tabs, the menu, the modal and the shell (KAIROS-T-0856). A token that
  the block does not set keeps the default of Aurora.
- Signal changes no colour. The light, the dark and the hyper theme
  keep the colours of Aurora.
- The typeface stays IBM Plex Sans, with IBM Plex Mono for codes.
- A component of Aurora that reads a token follows Signal. A component
  of Aurora with a fixed size keeps that size. Do not restyle `.cl-*`
  to correct it: send a pull request to Aurora.

### Aurora

Aurora (it was "Aurora Dark"; crates.io: `colliery-io-aurora` 0.7, the
workspace key is still `aurora-dark`, so the code imports `aurora_dark`)
is the design system. The stylesheet is a linked file: the trunk
`pre_build` hook (`Trunk.toml`) runs `crates/kairos-web-css`. The hook
writes `crates/kairos-web/style/kairos.css`: the Aurora stylesheet, then
`app.css`. Git ignores the `style/` folder. `index.html` links this one
file, so the page has the styles at its first paint (KAIROS-T-0326,
KAIROS-T-0605).

The hook also writes the hyper theme as `style/hyper-<hash>.css`. The
server sends each asset as immutable, so the name holds a hash of the
content. Trunk copies the file with no link. A script in `index.html`
loads it only for `data-theme="hyper"` (KAIROS-T-0397, KAIROS-T-0605).
After an Aurora upgrade, write the new name in `index.html`. A unit test
in `crates/kairos-web-css` gives the name.

Aurora takes the IBM Plex fonts from `fonts.gstatic.com`. `index.html`
has a `preconnect` to that host, so the connection opens early. The fonts
are not in the repository (KAIROS-T-0605).

**Light, dark and hyper (COLLIERY-T-1836, KAIROS-T-0397).** Aurora has a
light and a dark theme, and the opt-in hyper theme (neon on a dark base,
`style/hyper.css`). With no choice, the page follows the operating system
(`prefers-color-scheme`). The Theme entry of the user menu
(`pages/shell.rs`) offers Light, Dark, Hyper and System. It sets
`data-theme="light"`, `"dark"` or `"hyper"` on `<html>` and stores the
choice in the browser (`aurora-theme`); "System" removes it. `index.html` has
Aurora's `THEME_INIT_SCRIPT` in the `<head>`, before the stylesheet, so
the first paint has the stored theme (a unit test in `app.rs` compares it
with the crate constant). With a stored "hyper", the script of `index.html`
writes the hyper link before the first paint. When the toggle sets
"hyper", the script adds the link. `e2e/tests/theme.spec.ts` checks the
toggle, the reload (of dark and of hyper), the hyper link, and the main
pages in light and dark.

**The token rule.** No raw color literals anywhere in this crate — not
in Rust, not in CSS, not in inline `style=`, not in SVG. Color arrives
two ways only:

- Rust props / data-driven color: `aurora_dark::tokens::token::*`
  constants (`token::ICE`, …) and `status_color(...)`. Since Aurora 0.4
  each constant is a CSS variable (`token::ICE` is `"var(--ice)"`), so
  an inline style follows the theme. Do not add text to a token (a hex
  alpha such as `format!("{}1c", token::ICE)` makes an invalid colour);
  use `tint(token::ICE, 12)`, `fill_for` or `pill_bg`;
- CSS (including inline styles and SVG): `var(--ice)`, `var(--panel)`,
  … For SVG, put the var in `style="stroke:var(--ice);"` — presentation
  attributes don't resolve CSS variables. Each token has a value in
  each theme; for text on a status fill use `--x-fg` on `--x-bg`.

Mechanized as **`angreal web lint`** (a CI gate): greps
`crates/kairos-web` (`src/**/*.rs`, `*.css`, `index.html`) for
`#hex` / `rgb()` / `hsl()` literals. Keep it clean; do not add an
allowlist — if a color feels missing, it's a design-token conversation,
not a literal.

Component choice: consult PATTERNS.md's "Pick by intent" table before
writing markup. The frame is `AppShell` + `SideNav`; dialogs are `Modal`
and `ConfirmDialog` (every delete or cascade asks first); a short notice
after a mutation is a toast (`use_toaster()`); a list of pages uses
`Pagination`; a time uses `RelativeTime`; a field is `TextInput`,
`Select` (`option_pairs` when the label is not the value), `Textarea` or
`Button` with the reactive `disabled` / `loading` props, never raw
`cl-*` markup; the graph is `Dag`. Kairos-only chrome (the kanban board
and its drag and drop, the item cards, the markdown editor and preview,
the history diff, the badges of Kairos states) lives in `app.css`, uses
`.kairos-*` class names, and consumes tokens. `app.css` does not restyle
`.cl-*` classes (one exception: the height of the card in a
`.kairos-board-tile`; a `Group` that holds a field and a button uses
`align="end"`).

## 3. Module layout and routes

```
crates/kairos-web/
  index.html        trunk target (stylesheet link, hyper loader; wasm-opt config)
  app.css           Kairos-specific layout chrome (tokens only)
  src/
    main.rs         wasm entry (mounts App; keep 5 lines)
    lib.rs          module map
    app.rs          router, protected Shell, nav, whoami, guard
    auth.rs         PKCE + session (owned by T-0039; extend, don't fork)
    api.rs          fetch layer + mirror DTOs
    pages.rs        the module map of the pages, and their exports
    pages/
      shell.rs        the user menu, the links to the level boards
      card.rs         the parts of a card: code, initials, age
      level_mark.rs   the flight-level square
      team_tabs.rs    the tabs of a team page, and the mark of the nav
      for_me.rs       For me: one board of the work of the person
      boards.rs       a board, and the directory "All teams"
      teams.rs        the About and the Docs tab of a team
      item.rs, item/  the item page: header, content, notes, rail
      standup.rs, standup_groups.rs   the stand-up, the Stand-ups page
      editor.rs       the markdown editor and its preview
      search.rs, activity.rs, notifications.rs, agent_keys.rs,
      repositories.rs, admin.rs      one file or folder for each area
```

The side nav, in order: For me, Initiatives, Strategy, Stand-ups, the
teams of the person, All teams. The top bar has the search, the inbox
and the user menu.

The main routes:

| Path | Page |
|---|---|
| `/` | For me |
| `/boards/:board` | a board: the Board tab of its team |
| `/teams`, `/boards` | All teams: the directory |
| `/teams/:slug` | the About tab of a team |
| `/teams/:slug/board` | goes to the board of the team |
| `/teams/:slug/docs` | the Docs tab of a team |
| `/teams/:slug/standup` | the stand-up of a team |
| `/streams/:slug/standup` | the stand-up of a delivery stream |
| `/standups` | the Stand-ups page |
| `/standup-groups/:id` | the stand-up of a saved group |
| `/items/:code` | the item page |

Routes (in `app.rs`): `/login` and `/callback` are public (auth). All
other routes are under the protected `Shell` `ParentRoute`. The module
doc of `app.rs` has the full route map, with search, activity,
notifications, agent keys and the admin pages.

Fan-out rules:

- Put a new page in `src/pages/<name>.rs`, and export it from
  `pages.rs`. **Keep the `pages::XxxPage` export stable**, so that `app.rs` changes
  only to add a route.
- Add sub-routes under your own path segment only (`/boards/…` belongs
  to T-0040, etc.); register them in `app.rs`'s route table and keep its
  module-doc route map current.
- Nav changes (new top-level sections) belong to the task that owns the
  section; the nav is `Shell`'s `navbar` in `app.rs` (a `NavLink`, an
  Aurora `SideNavLink`, per entry — `aria-current` styling comes free).

## 4. Data layer

**Decision (T-0039): `kairos-client` is not used in the GUI.** It does
not compile for `wasm32-unknown-unknown` (native `tokio`/
`tokio-tungstenite` transports). Per A-0015's escape hatch, the GUI
talks HTTP itself:

- **Transport: `gloo-net`** via `api::get_json` (add `post_json` /
  `patch_json` / `delete_json` siblings in `api.rs` as your task needs
  them — same shape: bearer header, envelope-aware error mapping, 401
  hook).
- **Mirror DTOs**: local serde structs with the exact wire field names,
  *partial on purpose* (declare only the fields the view reads; serde
  ignores the rest). Every mirror carries a `/// mirror of:
  `kairos_client::types::X`` doc line so drift is greppable; add a
  decode test against a realistic JSON body (see
  `api::tests::whoami_mirror_decodes_server_shape`).
- **Follow-up on record** (T-0039 status updates): extract the
  plain-serde types from `kairos-client` into a `kairos-types` crate
  both native and wasm consumers use. When that lands, mirrors get
  replaced wholesale; until then, do not "fix" kairos-client from a GUI
  task.
- **Resources**: components own no fetch logic. Wrap `api::*` calls in
  `LocalResource::new(move || { let _ = auth.token(); api::foo(auth, …) })`
  — reading `auth.token()` (or your params signal) in the closure's
  sync part is what makes the resource refetch. Server state is the
  source of truth: after a mutation, refetch (or apply the `/ws/events`
  message, T-0040); no client-side cache invalidation cleverness (A-0015).
- **Errors are `aurora_dark::tokens::ApiError`** end to end — `api.rs`
  maps the S-0005 envelope onto it in one place, and `<ErrorState/>`
  renders it. Components never inspect HTTP statuses; a 401 is handled
  globally (session cleared → login redirect).
- Live updates (T-0040+): subscribe to `/ws/events` (browser token
  handling documented in `kairos-server::ws`), re-fetch changed items on
  event — don't patch local state from event payloads. The board view
  reads the one card that an event names, and replaces that card in its
  model (KAIROS-T-0615, `BoardItemsResponse::patch_card`).

## 5. Async view states

Every async view renders all four states — the aurora shape, verbatim:

```rust
{move || match resource.get() {
    None => view! { <Loading/> }.into_any(),
    Some(Err(error)) => view! { <ErrorState error on_retry/> }.into_any(),
    Some(Ok(items)) if items.is_empty() =>
        view! { <Empty message="Nothing here yet."/> }.into_any(),
    Some(Ok(items)) => /* render */,
}}
```

- `Loading` for a page/panel; a dimmed `Text`/`Loader` for something
  inline (the whoami badge pattern in `app.rs`).
- `ErrorState` (with `on_retry` re-triggering the resource) for failed
  loads; `Alert` for section-scoped notices; `Banner` for page-level
  transient ones. Never a blank region, never a raw error string.
- `Empty` always says what would fill it ("No boards yet — create one
  from Admin"), not just "empty".

## 6. Auth (PKCE) — owned by `auth.rs`

Decisions (T-0039), with the full flow documented in `auth.rs`:

- **Discovery = `GET /api/config`** (public, same-origin; served by
  `kairos-server::web`): `{issuer, client_id, authorization_endpoint}`.
  Chosen over build-time env (one bundle must serve any deployment) and
  over RFC 9728 metadata (that answers "which authorization server",
  but not "which client id" — and the SPA still couldn't CORS-fetch the
  issuer's discovery document).
- **Token exchange goes through the same-origin relay `POST
  /api/auth/token`** (code exchange + refresh grant). IdP token
  endpoints — the dev Dex included — generally don't serve CORS to
  SPAs; the server forwards to the issuer verbatim (whitelisted params,
  configured client id) and holds no secret. PKCE protects the exchange
  end to end; A-0010's "no IdP on the request path" still holds (this
  is a login-event path only).
- The **access token** lives **in memory** (a reactive signal): no
  cookies, no localStorage (A-0015). The **refresh token** additionally
  sits in `sessionStorage` (T-0071, amending A-0015): per-tab and
  cleared on tab close, it lets a page reload restore the session via a
  silent refresh grant *before* the guard redirects — necessary because
  IdPs without an SSO session (the dev Dex password connector) turn the
  "silent" issuer redirect into a login form on every reload. Logout
  and any failed refresh remove it. The PKCE verifier/state live in
  `sessionStorage` only between redirect-out and callback.
- **The session cookie** (KAIROS-T-0327, KAIROS-T-0364): a password
  login, and right after the code exchange an OIDC login (`POST
  /api/session`), get a Kairos session. The server sets it as an
  HttpOnly cookie, and the page keeps its bearer in memory. A reload
  restores the session from the cookie (`GET /api/whoami` with no
  bearer), also where the issuer gives no refresh token (Google).
  Logout ends the session on the server and clears the cookie.
- **One whoami** (KAIROS-T-0622): the body of that probe is the first
  value of the shell's whoami resource. Every page under the shell reads
  it with `app::use_whoami()` and does not fetch whoami on its own.
- **Silent refresh**: timer at `expires_in − 60s` via the relay's
  refresh grant; failure clears the session (stored refresh token
  included).
- **Guard**: everything under `Shell` requires a session; without one it
  *redirects to the issuer* (A-0015), remembering the path. `/login`
  exists for logout landings and explicit sign-in. A 401 from any API
  call clears the session → same redirect. Logout is client-side only
  (drop tokens); no IdP logout round-trip in v1.
- The bearer sent to `/api` is the **access token** (Dex mints JWT
  access tokens with `aud`/`email`; the server validates them exactly
  like CLI tokens).

Fan-out tasks should never touch `auth.rs` beyond consuming
`use_auth()`; auth-shaped needs (e.g. roles for admin gating, T-0043)
come from `/api/whoami` data, not token introspection.

## 7. Component patterns

Use these components. Do not make a second one for the same job.

- **The card** (`pages/boards.rs` `ItemCard`, `pages/for_me.rs`
  `WorkCard`, with the parts of `pages/card.rs`). The title is the first
  line. Below it is one quiet line: the flight-level square, the code
  (`CardCode`: a click copies the full code), the initials of the person
  who has the item (`CardWho`) and the age in the column (`CardAge`). A
  card has no type pill and no repository pill when the board has one
  type and one repository.
- **The flight-level square** (`pages/level_mark.rs` `LevelMark`). It
  shows before the code of an item: violet for a strategy, blue for an
  initiative, teal for delivery work.
- **The user menu** (`pages/shell.rs` `UserMenu`). A setting of the
  person goes here, not in the top bar.
- **The tabs of a team** (`pages/team_tabs.rs` `TeamTabs`): Board,
  Stand-up, Docs, About. A page of a team shows these tabs below its
  title.
- **The mark of the nav** (`pages/team_tabs.rs` `nav_owner`). Each page
  with the tabs of a team has one owner link in the nav: the team of the
  person, the initiative or strategy board, or "All teams". The mark of a
  delivery board shows after its tabs load. A document and an ADR are on no
  board (KAIROS-A-0095).
- **The rail of the item page** (`pages/item/rail.rs` `FactList`,
  `RailSection`). The facts are a list. Each thing that the person can
  change is a closed section.
- **A narrow column** (`.kairos-board__column--narrow`). A column with
  no card in any lane of its board is narrow. The board decides for
  each column, so the columns of the lanes stay in line. For me uses
  the same class.
- **The list of notifications** (`pages/notifications/list.rs`). The page
  and the drawer of the bell show the same list. A kind that repeats is one
  row that opens.
- **The filter rail** (`pages/search/filters.rs` `FilterSection`). The
  filters of the search page are in groups beside the results. A group
  with no value is one closed line. A result is a title, then the quiet
  line of a card.
- **A thing with no value** (`pages/teams.rs` `NothingLine`). An empty
  panel of the About tab is one line, with the link or the button that
  starts it.
- **The tree of a team** (`pages/teams/tree.rs`). The documents and the ADRs
  that nobody placed are in closed groups at the end of the root.
- **The sentence of a change** (`pages/activity/sentence.rs`). The activity
  page shows who, what and when, and not the raw `details` of the log. When
  the server writes a new form of `details`, add its sentence and a line to
  the test of the module.
- **The list of an admin page** (`pages/admin/row_list.rs` `RowList`,
  `RowFilter`, `AdminRow`). Each entry is one line that opens in place. Its
  actions are in its "More" menu, and a delete asks first. A closed entry
  reads nothing. An entry with a page of its own is an `AdminLinkRow`: a
  click opens that page. `About` holds the rules of the fields of a form.
  `FormToggle` is the "New …" button of the header, and `Composer` is the form
  that it opens. An empty list of an admin page is one line of text, not an
  `Empty`: it does not need the space.
- **The graph of an item** (`pages/search/graph.rs`) is a tab of the item
  page. The page keeps the header, the tabs and the drafts when the tab
  changes. A link to it is `item::graph_href`.
- **The history of an item** (`pages/activity/history.rs`). The version list
  is beside the shown version. A diff shows with `DiffLines`. An answer of the
  server names its item, so a late one changes no other item.
- **The columns of a board** (`pages/admin/board_columns.rs`). A value edits
  in place: a click makes it a field, Enter saves and Escape cancels. A
  refused save keeps the text. A line moves by its handle, with a drag or with
  the arrow keys. The state that a person made (an open field, an open
  section) is outside the loaded data, so a save keeps it.
- **A menu for the rare actions** (Aurora `Menu` and `MenuItem`): the
  More menu of a board, of an item and of a row.

- One `#[component]` per meaningful unit; props over context, except
  the app-wide `Auth` (context via `use_auth()`).
- Inputs bind `RwSignal`s; handlers are `Callback`s (aurora components'
  own convention).
- Small closures + `view!` beats abstraction: no wrapper components
  around aurora primitives "for consistency" — the conventions grep and
  PATTERNS.md are the consistency mechanism.
- Text in views is quoted strings (`"Boards"`), not consts, until a
  string is used twice.
- `expect`/`unwrap` are forbidden in components (clippy allows them,
  reviews don't); the only sanctioned panic is `auth.rs`'s "no window"
  (impossible in a browser).

## 8. Testing and verification

- Pure logic (encoders, mirrors, guards' path math) gets host unit
  tests in-module (`cargo test -p kairos-web` runs them natively).
- Server-side serving/auth surface is covered in
  `crates/kairos-server/tests/web.rs` — extend it if you add server
  routes for your page (rare; talk to the API instead).
- Browser verification: each GUI task demonstrates its ACs against the
  compose stack (dev loop above) and records evidence in its status
  updates; the Playwright smoke tier lands with KAIROS-T-0045.
