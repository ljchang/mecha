# Live dashboards — design

**2026-10-09.** What is being designed: a dashboard the model writes as a
**spec**, drawn by a **Svelte renderer** we write once, over **datasets** that
**loaders** refresh on a schedule with no model in the loop — served first on
the tailnet by `mecha serve`, then published to the factory as a live
publication whose data moves while its code does not.

**Not built.** The evidence and the argument are
[`LIVE-DASHBOARD-RESEARCH.md`](LIVE-DASHBOARD-RESEARCH.md); where this file and
that one disagree, this one wins. It extends
[`PUBLIC-SURFACE-DESIGN.md`](PUBLIC-SURFACE-DESIGN.md) — §5's planned
`dashboard/` template (built here as `hud/`, R15), §5.2's Svelte rule, §14.3's publication/instrument split
— and does not restate it.

---

## 0. Rulings

Taken by the owner on 2026-10-09, in the session that produced the research.
Not to be re-asked.

| # | Ruling |
|---|---|
| R1 | **The model writes a spec; a hand-written Svelte renderer draws it.** No model-authored script in a dashboard. |
| R2 | **Vega-Lite is the chart grammar** — **confirmed by step 0** on 2026-10-09 (§8.1: 15 of 22 charts right and 5 partly, against ECharts' 0 and 2). Whether charts render through Vega or our own components is open beneath it (§4.2). |
| R3 | **Source data lives at home or in a cloud database mecha reaches — never on the factory.** The factory holds **snapshots**: the latest dataset each published page shows. |
| R4 | **A loader is reviewed once.** Refreshes then run the reviewed loader with no model and no further review. |
| R5 | **Periodic polling**, the way drains and poll sweeps already run. No push channel in v1. |
| R6 | **Private by default**, with invites to specific people, or published. |
| R7 | **The tailnet first.** Dashboards run on `mecha serve` before anything is published to the factory. |
| R8 | Sources are open: SQLite, DuckDB, Postgres, Firebase/PocketBase and others are all in bounds (§3.1 orders them). |
| R9 | **DuckDB runs as a pinned binary**, not the crate (§3.4). |
| R10 | **Google Sheets is a source**, through mecha-docs' existing `sheets_read` (§3.1). |
| R11 | **Serving the web UI from the factory is deferred** — not designed here, not to be re-pitched as part of this arc. |
| R12 | **The tailnet is a prototype, not a destination.** Move to the factory as soon as rung 1 works, because the factory's constraints — CSP classes, grants, the vendor gate, pushes — are different and must be met early (§8). |
| R13 | **The first dashboard is the host's load** — RAM, storage, GPU, processes — **with no detail about any process beyond a generic category** such as voice, imagegen or OCR (§11). |
| R14 | **The host dashboard may be made public — later.** For now it is private, with invites (R6); publishing it is an owner act at a time of the owner's choosing, and when it happens its factory datasets are coarsened as §11.4 says. (Ruled 2026-10-09.) |
| R15 | **The name is `hud`.** `mecha serve` already calls its whole web surface "the dashboard", so every identifier this feature owns is `hud`: the CLI (`mecha hud …`), the route (`#hud/<id>`, `/api/hud`), the store (`~/.mecha/hud/`), the module (`mecha_core::hud`), the tool (`hud_preview`), the spec file (`hud.json`) and the factory template (`hud/`). "Dashboard" stays the plain-English noun in prose. (Ruled 2026-10-09.) |
| R16 | **A private page that outlives its grant asks for sign-in again.** The factory's view grant covers `/b/{id}/data/` as well as the version the page loaded; when it expires the page keeps the last numbers, marks them stale and says "sign in again". No refresh path and no new token type: a shared link never outlives its 60 minutes (§6.4, §10 item 2). (Ruled 2026-10-11.) |
| R17 | **The web outbox previews a dashboard publish in this arc** — §6.5's separate preview origin and sandboxed frame are built with step 5, not deferred, so a release can be reviewed from the phone. (Ruled 2026-10-11.) |
| R18 | **A conversation drafts a board with tools that work in a read-only chat.** The draft is the tools' *input* — the spec and each loader's TOML — never files in a workspace: `hud_sources` (each registered source's tables, a few recent rows of each, the boards, and the drafting guide; with a query, its rows), `hud_preview` (every check, and every loader run once, returning row counts, shapes and first rows), and `hud_propose` (stages the draft for the owner's one-tap install on the Dashboards page, on `persona_propose`'s footing). The screenshot preview of §5.3 follows as its own PR. The owner: "the whole point of this feature is that there is a tool for the agent to draft boards itself." (Ruled 2026-10-12; amends §5.3.) |

---

## 1. The shape

```
 ~/.mecha/hud/boards/<id>/
   hud.json ── the spec (model-written, validated)        ┐
   loaders/<name>.toml ── a source, a query, a schema, a cron   │ reviewed together
                                                                ┘
        │ mecha hud refresh --due  (timer; no model)
        ▼
   data/<name>.json ── latest dataset + generated_at + digest
        │
        ├─ rung 1 ─▶ mecha serve  GET /api/hud/<id>/data/<name>  (tailnet)
        │                 └─ #hud/<id> ─ Svelte renderer polls it
        │
        └─ rung 3 ─▶ factory  PUT /v1/bundles/<id>/datasets/<name>      (push)
                          └─ bundle page ─ the same renderer polls /b/<id>/data/<name>.json
```

Three objects, and the line between them is the whole design:

- **The spec** says what to draw. Data, not code (§2).
- **The loader** says where numbers come from. It is the only part that
  touches a source, and it runs without a model (§3).
- **The renderer** is code, ours, written once, vendored into every bundle
  (§4).

A **dataset** is a loader's output: one table, latest only. Datasets are what
moves; the spec and the renderer are what was reviewed.

Dashboards live in `~/.mecha/hud/`, beside triggers and skills and for
their reason: a loader is a cron slot that reads private data, and **a cloned
repository must not be able to bring one into a trusted session**. Never in
layered config, never in a project's `mecha.toml`. Installed dashboards sit one
level down, in `boards/<id>/`, so an id can never collide with the store's
fixed entries (`sources.toml`, `themes/`). The host board's data is not one of
them: since S0 of `SYSTEM-STATE-DESIGN.md` it lives in `~/.mecha/system/`.

---

## 2. The spec

### 2.1 Format

`hud.json`, JSON because its chart leaves are Vega-Lite and a second
syntax around them buys nothing. Illustrative, not final:

```json
{
  "version": 1,
  "title": "Lab week",
  "theme": "default",
  "datasets": ["visits_by_day", "instruments"],
  "filters": [
    { "id": "site", "label": "Site", "dataset": "visits_by_day", "field": "site" }
  ],
  "panels": [
    { "type": "kpi", "title": "Visits this week", "dataset": "visits_by_day",
      "value": { "op": "sum", "field": "visits" } },
    { "type": "chart", "title": "Visits per day", "span": 2,
      "vegalite": {
        "data": { "name": "visits_by_day" },
        "mark": "bar",
        "encoding": {
          "x": { "field": "day", "type": "temporal" },
          "y": { "field": "visits", "type": "quantitative" }
        }
      } },
    { "type": "table", "title": "Instrument hours", "dataset": "instruments",
      "columns": ["instrument", "hours"] },
    { "type": "text", "markdown": "Pilot sessions are excluded." }
  ]
}
```

Four panel types in v1: `kpi`, `chart`, `table`, `text`. A layout is a
responsive grid; `span` is the only layout knob. **Colours, type and spacing
are not in the spec** — the spec names a `theme`, the owner owns the theme
(§4.4), and a model choosing hex values is how every generated dashboard ends
up looking the same.

### 2.2 The Vega-Lite subset — no destinations

The rule is the egress rule restated for a spec: **Blind is earned by a schema
with no destination** (`EGRESS-DESIGN.md`). A chart leaf may not name anywhere
data could come from or go to:

| Vega-Lite feature | v1 | Why |
|---|---|---|
| `data: {name}` | **only form allowed** | binds to a dataset the dashboard declared |
| `data.url`, `data.values` | refused | a fetch the spec chooses; inline values bypass the loader's reviewed schema. (Mind the name: the *dashboard* spec's top-level `datasets` is a list of declared names and is required (§2.1); a *chart's* `datasets` is Vega-Lite's inline data map and is refused — the renderer alone fills that map, §4.2.) |
| `href` channel, `image` mark, `url` fields | refused | a navigation or fetch to a data-derived address. One exception, outside Vega-Lite: a table column may be a **typed reference** whose address our code builds from validated fields — `github` only, ruled 2026-11-18 (`GITHUB-DASHBOARD-DESIGN.md` §4, G7) |
| `usermeta`, `config` | refused | config comes from the theme, not the spec |
| `transform`: `filter`, `calculate`, `aggregate`, `joinaggregate`, `fold`, `window`, `bin`, `timeUnit`, `stack`, `flatten`, `pivot`, `density`, `regression`, `loess`, `quantile`, `impute`, `extent`, `sample` | allowed, **each with its own option keys** — an unknown sibling beside a known operation is refused, because Vega-Lite tells transforms apart by which key is present | pure data transforms, no destination; expressions run in Vega's interpreter (§4.2), bounded length |
| `params` with `select` (`point`, `interval`) | allowed | this is where in-chart reactivity comes from — brushing, cross-filtering |
| `params` with a `name` and a `value` (a variable) | allowed | a constant or a computed value inside one chart; dashboard filters do **not** arrive this way — the host applies them to rows (§2.3), so no chart depends on referencing one |
| `params` with `bind` | refused — input elements, and in v1 `bind: "scales"` too | inputs belong to the dashboard's `filters`, rendered by us; scale-bound pan and zoom is left out of v1 for simplicity, while an interval selection's `translate`/`zoom` events (the expression note below) stay |
| `layer`, `concat`, `facet`, `repeat` | allowed | composition, no new surface |

**Validation is an allowlist walk in Rust**, not a JSON Schema check: Vega-Lite's
published schema is enormous and permissive, and the question here is not "is
this valid Vega-Lite" but "does this use only what we allow". The allowlist
covers the *structure* — a view's keys, the data reference, mark types,
encoding channels, a field definition's keys, transform operations, a
parameter's keys — and unknown keys there are refused, so a Vega-Lite release
adding a destination-bearing field to any of them cannot slip through. The
*style* objects beneath (`axis`, `legend`, `scale`, a mark's properties) run to
hundreds of presentational keys; allowlisting them would be a copy of the
schema that drifts, so they are **screened** instead — any key naming a link,
URL, source or loader is refused at any depth. And every string in the whole
spec, chart or not, is refused if it is an address — the one exception being
Vega-Lite's own `$schema` marker at a chart's top level, which vega-embed reads
to pick a parser and never fetches, and which must have the marker's exact
shape (proposed in #621). The exception is kept rather than removed (the
renderer could pass vega-embed an explicit `mode` instead): models write
`$schema` by habit on nearly every chart, and refusing it would cost a retry
each time for no safety gained, since the exact-shape match leaves the marker
nothing to name but Vega-Lite's own schema. Between the two, a style
object can change how a chart looks and cannot make it fetch or navigate.

**Expressions live in named places only** — a `filter` or `calculate`
transform, a parameter's `expr`, a condition's `test`, and the event-stream
filters inside a parameter's `select` (`on`, `clear`, `translate`, `zoom`),
which are screened as style. **In v1 those four take the string form only**:
Vega-Lite's object form for an event stream legitimately carries a `source`
key (`"view"`, `"window"`), which the style screen would refuse, and the
string form says everything a dashboard's brushing needs. Every expression is
bounded in length, and all are evaluated by the same interpreter, whose
language cannot fetch or navigate. Vega-Lite also accepts `{"expr": ...}` for almost any presentational
property, and some take a bare expression under a key ending in `Expr`
(`axis.labelExpr`); both pass the screens, so inside a style object an `expr`
key and any key ending in `Expr` are refused — and so are Vega's own spelling,
`signal`, and `encode`, the block through which an axis or legend passes Vega
through unchanged; likewise `formatType`, a custom formatter, at every depth,
not only on a field definition (proposed in #621). Data-dependent styling goes through an encoding's `condition`, and the
rest comes from the theme. Without this, R1's "no model-authored script" would
erode through the one region no allowlist walks.

**Two spellings are refused as syntax rather than chased one at a time.** No
spec string may contain a character reference (`&#106;`, `&amp;`) — CommonMark
decodes them in a link destination, so one can spell any letter of a scheme,
and JSON carries every character directly. And a text panel may not contain
link syntax at all — inline, image (`![alt](dest)`), autolink or reference
definition — which is also
what keeps a *relative* destination (`/outbox/approve/…`, on the origin that
holds that button) from becoming one, since no scheme test can see it. Raw
HTML is the fourth way to write a link, and the one that carries a relative
destination or a handler past the others (`<a href="/x">`, `<img onerror=…>`),
so a text panel may not contain an HTML tag start at all — which also refuses
prose written as `x<y` (with a space, `x < y` stays prose), a small cost named
here rather than discovered; and no spec string
may contain CSS `url(`, a fetch whether relative or not.
(Proposed in #621: the walker in `mecha-core/src/hud/vegalite.rs`, the
string and link-syntax rules in `spec.rs`.) The renderer re-checks on load — the server check is the control, the
browser one a convenience, the same split as the form evaluator in `PUBLIC-SURFACE-DESIGN.md` §5.1.

Every refusal names the field and the rule, because the reader of the error is
a 27B model that will retry; "invalid spec" teaches it nothing.

### 2.3 Reactivity

Two kinds, both in v1:

- **Data reactivity** — a dataset changes, the panels bound to it redraw.
  Polling (R5, §4.3).
- **View reactivity** — the reader filters, brushes, or hovers, and linked
  panels follow. **A dashboard filter is applied by the host, to rows**: the
  spec's `filters` render as our own controls bound to a Svelte store, and the
  renderer narrows each bound dataset's rows before handing them to a chart,
  table or KPI. A chart therefore needs no reference to the filter to obey it
  — the alternative, a Vega signal the spec must read, would no-op silently
  whenever the model left the reference out. Vega-Lite `select` params give
  in-chart brushing on top of the filtered rows. Nothing round-trips to a
  server.

---

## 3. Loaders

### 3.1 Sources, in build order

A loader names a **source** the owner registered, never a connection string:

```toml
# ~/.mecha/hud/sources.toml — owner-written; the model can only name these
[source.lab]
kind = "sqlite"
path = "~/data/lab.sqlite"     # illustrative
content = "owner"            # owner | third-party — who wrote the values

[source.archive]
kind = "postgres"
url_env = "ARCHIVE_PG_URL"   # the *name* of an environment variable, never the value
# no `content` line: a remote kind is always external, and writing one is a
# parse error rather than a line that silently does nothing
```

A credential is named the way mecha already names one — an environment
variable, as `api_key_env` does for providers — and never written into a
dashboard file. That collides on purpose with the sandbox's rule: a confined
subprocess starts from a **cleared environment** with an allowlist, because
`Command::envs()` inherits. So the DuckDB runner (§3.4) receives exactly the
one variable its source names, re-exported under a fixed name the runner
reads, and nothing else — a hole in the allowlist that is one variable wide,
decided here rather than discovered at step 7.

| Order | Kind | How it runs |
|---|---|---|
| v1 | `sqlite` | in process, `rusqlite` (already a mecha-core dependency), opened read-only — and **confined to its one file**: a read-only open bounds writes, not reach, and `ATTACH DATABASE '<any path>'` is a read-only statement that would let a model-drafted query read any SQLite file on the host, a path from tool input that never met `ToolCtx::resolve`. `VACUUM INTO '<path>'` is the same hazard in the write direction: measured on 2026-10-09 against the *system* SQLite (3.45.1, through Python's `sqlite3`) — not the engine mecha links, which is whatever `libsqlite3-sys` bundles, so step 2 re-runs the same probe against that — it **writes a file at the query's chosen path through a `mode=ro` connection**. It runs internally as an `ATTACH`, so the controls below refuse it (both the limit and the authorizer did, and no file was written) — named here so nobody relies on that by accident. So the connection sets `SQLITE_LIMIT_ATTACHED` to 0 and installs an **allowlist** authorizer — `SELECT`, `READ`, `FUNCTION` and `RECURSIVE` (so `WITH RECURSIVE` works) only, everything else denied, which needs no knowledge of how a given statement is implemented — rather than a list of refusals (`ATTACH`, `DETACH`, `PRAGMA` are all outside it). **Extension loading is not an action code**: `load_extension()` arrives as `SQLITE_FUNCTION`, which the allowlist admits, so it is closed by three things that are the real control and are named as such — the connection's `SQLITE_DBCONFIG_ENABLE_LOAD_EXTENSION` stays off (SQLite's default; nothing calls `enable_load_extension`), rusqlite's `load_extension` feature is not enabled, and the authorizer's `FUNCTION` arm refuses `load_extension` — and its sibling `fts3_tokenizer`, which takes a pointer and arrives the same way — by name besides, and runs exactly one prepared statement per loader (never `execute_batch`, whose tail would run a second). The limit and the authorizer are **deliberately redundant** — remove neither as dead. Both APIs sit behind rusqlite cargo features this workspace does not enable (`limits`, `hooks`; read in rusqlite 0.37's `lib.rs`), so step 2 adds them to the dependency; a missing method is not a reason to fall back to checking the query's text |
| v1, after `sqlite` | `mecha` | one of a **closed set of read-only readouts, enumerated in code** (`learning-report`, `sessions health`, …) — never an argv. The mecha CLI also releases outbox drafts and accepts harness candidates, so a free-form command run unattended would be a model-drafted cron slot with side effects; a readout name that is not in the enum is a parse error, and adding one is a code change a review sees. A readout is often an object, not a table, so each enum variant carries its own fixed projection to rows, in code beside it. **Not in step 2a**: the host dashboard needs only `sqlite`, so `mecha` arrives with a later step and is refused by name until then. |
| v2 | `duckdb` — and through it Postgres, MySQL, CSV, Parquet, JSON, S3 | a pinned DuckDB binary as a confined subprocess (§3.4) |
| v2 | `sheets` (R10) | mecha-docs' `sheets_read` with a fixed `file_id` and range; the first row is the header; the table lands in DuckDB and the query runs over it |
| later | `mcp` (any fixed read-only tool call), Firestore, PocketBase | the same adapter shape as `sheets` |

Firebase and PocketBase are application backends — store, auth and realtime
together. For a read-only dashboard they are sources like any other, and no
part of this design needs one as its own store.

**A Sheets source is registered by picking the sheet.** mecha-docs holds only
the `drive.file` scope, deliberately — it reads files it created or that the
owner picked through its picker, and widening the scope is "a different
project" by that module's own account. So registering a sheet is the picker,
once, which is the owner's act this design wants anyway. A sheet other people
edit carries their text; as a remote source it is external regardless (below).

**One axis, named for what it answers.** Every source here is private data —
that is why `hud_preview` declares `private_data` always — so the field
is not "private or untrusted", which would put two axes in one enum and let a
source that is both (a table of mail subjects) pick one. It is `content`: who
wrote the values, `owner` or `third-party`.

**The source's kind decides `external`; `content` only tightens it.** Any
source that reaches a network — Postgres, Sheets, anything remote — yields
datasets that are `.from_outside()` whatever its `content` says, because that
is what `external` means everywhere else in the tree, and a line in
owner-written TOML cannot earn back what crossing a network costs (the same
reason `Blind` is earned in code, never granted in TOML). For a local source,
`content` decides, fail-closed: unset, or `content = "third-party"`, marks its
datasets as carrying text other people wrote. Either way it matters in §5.3 and
is never a reason to refuse.

### 3.2 The loader file

```toml
# ~/.mecha/hud/boards/<id>/loaders/visits_by_day.toml
source = "lab"
schedule = "*/15 * * * *"         # cron.rs, five fields
timezone = "America/New_York"     # IANA, never an offset
max_rows = 5000
query = """
SELECT date(started_at) AS day, site, count(*) AS visits
FROM visits WHERE started_at > date('now', '-30 days')
GROUP BY 1, 2
"""

[[column]]
name = "day"
type = "date"
[[column]]
name = "site"
type = "string"
[[column]]
name = "visits"
type = "integer"
```

The declared columns are the loader's **shape**, and the shape is what review
approves (§5). A query is a string; the reviewer reads it.

### 3.3 Refresh

`mecha hud refresh --due` runs every loader whose cron slot has passed,
on a user systemd timer — the `mecha-slots.timer` precedent, which already
pushes booking availability every two minutes with no model in it. Due-ness is
computed backwards from a ledger, as for triggers, so a machine asleep for a
week wakes owing one refresh per loader, not hundreds.

A refresh:

1. Runs the query with a timeout and `max_rows + 1` as the fetch limit.
2. **Checks the result against the declared shape** — the same column names,
   types that coerce, a row count within `max_rows`. A mismatch **refuses the
   dataset** and records why; the previous dataset stays and the page shows it
   as stale (§4.3). A query that has started returning a different shape is a
   different loader.
3. Writes `data/<name>.json` atomically: rows, `generated_at`, the loader's
   digest, and a monotonic generation.
4. If the dashboard is published (rung 3), pushes it (§6.2).

`generated_at` is the moment the query ran, not the moment it was pushed or
fetched — the freshness every surface shows comes from it.

### 3.4 Confinement

v1 SQLite loaders open the file read-only in process; there is nothing to
confine beyond the open flags and the authorizer (§3.1). A v1 `mecha` loader
also runs **in process**: each readout in the closed enum calls the core
function behind its CLI command directly, so no `mecha` binary is exec'd and
no argv exists to confine. The DuckDB runner (v2) is a subprocess through
`sandbox.rs` with the source file bound read-only and **no network unless the
source kind needs it** (Postgres does). DuckDB downloads extensions at runtime
by default; the runner disables autoload and ships the pinned extensions with
the binary, fetched like the llama.cpp engine (`fetch.rs`, sha256-pinned).

---

## 4. The renderer

### 4.1 One source, two builds

`web/src/lib/hud/` — Svelte 5 components (`Dashboard`, `Kpi`, `Chart`,
`Table`, `Text`, `Filters`) used twice:

- **inside the web app** at `#hud/<id>` (rung 1), behind a dynamic
  import on that route — Vega is hundreds of KB, and the rest of a phone-first
  app should not carry it;
- **as a standalone bundle** — a second Vite entry building a self-contained
  `hud.js` + `hud.css`, which the factory's `hud` template
  vendors into each publish (rung 3).

The renderer is ours, so it obeys the house rules a model would not:

- **No `{@html}`** anywhere — the construct §5.2's "nothing agent-authored
  executes" actually rests on — **and no `innerHTML`**. Gated, not only
  stated: the renderer's source is scanned for both at build, beside the
  `style=` scan below, and a hit fails step 3.
- **Text panels render no links.** Markdown goes through a renderer with raw
  HTML off and links off — a link's text renders as text and its destination
  is dropped — so a scheme the server screen missed (an entity-encoded colon
  the renderer decodes, say) has nowhere to land. This is the second layer
  behind the spec's own refusal of link syntax and character references
  (§2.2; proposed in #621, `spec.rs`), not a replacement for it.
- **`vega-embed` runs with `actions: false`, always.** Its default actions
  menu is a destination the renderer would otherwise ship: *Open in Vega
  Editor* `window.open`s `vega.github.io/editor` and `postMessage`s it the
  spec — and §4.2 puts the dataset rows inside that spec. Neither CSP class
  governs `window.open` or a cross-window `postMessage`, so the only control
  is not drawing the menu. The export items go with it; a download is a
  separate, deliberate feature if it is ever wanted. The step-5 probe checks
  the rendered page has no actions menu.
- **CSS extracted to a file** (§5.2 of the public-surface design), so the
  strictest `style-src` holds — **and no inline `style=` attribute either.**
  The `interactive` class blocks those too, and this repo's own Svelte writes
  them; a blocked attribute degrades a layout silently. Dynamic values (a
  bar's width, a colour from the theme) are set through the CSSOM —
  `element.style.setProperty`, CSS custom properties — which the CSP does not
  govern [I, believed; step 3 confirms], never as a `style=` in markup or a
  `setAttribute("style", …)`. A value that comes from a **dataset** reaches
  the CSSOM only as a number the renderer coerced (a bar's length, a
  percentage) — never a dataset string, since a property like
  `background-image` would take `url(...)`; colours always come from the
  theme. Gate: the renderer's source is scanned for both
  spellings, and the step-5 browser probe loads **the renderer**, not only
  the vendored libraries step 0 measured.
- **A rate over nothing is `null` and renders as a dash** —
  `LearningCharts.svelte`'s rule, kept.
- **Dataset values reach the DOM only as text.** A dataset may be
  third-party text (§3.1), so every place a value is drawn — table cells,
  KPI figures, chart labels, tooltips — sets text, never HTML. Axis and legend
  labels are SVG text nodes already; the one HTML path in the chart chain is
  `vega-tooltip`'s default handler, which assigns an HTML string. Whether it
  escapes is **unverified**, so tooltips use our own handler that writes text
  nodes, and the question does not need answering.

### 4.2 Charts

Vega-Lite leaves render through `vega-embed` with the **`vega-interpreter`
plug-in** (`ast: true`, `expr: expressionInterpreter`). Without it Vega compiles
expressions with the `Function` constructor, which both CSPs here forbid. Pinned
and vendored; never from a CDN. **Settled by step 0:** `vega-embed` 7.3.0
bundles the interpreter, and `ast: true` alone turns it on; across all 22
renders under the factory's exact `interactive` CSP there were **zero**
`script-src` violations, sort cases included, and the negative control —
the same render without `ast` — hit `script-src eval` and threw.

**Data goes in before compile, through the top-level `datasets` map.**
Inserting rows with `view.data()` after `vegaEmbed` broke facet layout in step 0
(tiny single panels); supplying them as `datasets` before compile drew both
correctly. That map is **host-only**: the renderer fills it from the loaders'
datasets, and a model-written `datasets` stays refused (§2.2).

**The two CSPs differ on `style-src`, and Vega's chain uses exactly that
directive.** The tailnet allows `'unsafe-inline'` styles; the factory's
`interactive` class is `style-src 'self'` only. `vega-embed` (its actions
menu) and `vega-tooltip` inject `<style>` elements at runtime, which a
build-time CSS extraction cannot reach. Under the tailnet that passes
silently; under `interactive` the styles are blocked and charts render
unthemed. Step 0 measured it: the one violation in all 22 renders was
`style-src-elem` from `vega-embed` injecting a `<style>` — **even with
`defaultStyle: false`**. With the actions menu off (§4.1) what that style
serves is not drawn; it is cosmetic either way, so the renderer ships any CSS
it needs itself in the extracted file, and the violation is the one
§6.1's gate names and accounts for. Our own tooltip handler (§4.1) has no
style of its own to inject.

**Owning the chart components is a later swap, not a v1 choice.** The spec is
the durable part. If Vega's weight (hundreds of KB) or its tooltip surface
proves a problem, common shapes — bar, line, area, point — can be drawn by our
own SVG components, the way `LearningCharts.svelte` already draws two, with
no published spec changing. The subset in §2.2 is chosen so that swap stays
possible.

### 4.3 Polling and freshness

- Each dataset is fetched with `If-None-Match`; a `304` costs nothing.
- The interval comes from the loader's schedule (five-field cron, so a
  minute at the shortest), floored at **30 seconds** — no page polls faster
  than that whatever its schedule says. The floor binds nothing today, since
  cron cannot express less than a minute; it is there for a future
  sub-minute schedule kind. And
  **polling stops while the tab is hidden** — a phone left open on a dashboard
  must not poll all night.
- **Freshness is shown from `generated_at`, never the viewer's clock.** A
  dataset older than two of its loader's periods carries a stale badge naming
  its age. A refused refresh (§3.3 step 2) shows as stale with the reason, on
  the owner's surfaces only.
- An empty dataset says so. A chart drawn from zero rows is a chart of
  nothing, and "nothing happened" and "nothing went wrong" are opposite
  findings.
- **A panel that fails renders its error in place**; one bad chart never
  blanks the dashboard.

### 4.4 Theme

`~/.mecha/hud/themes/<name>.toml`: a palette (named categorical,
sequential and diverging ramps), a type scale, spacing — rendered both as CSS
custom properties and as a Vega `config`, with light and dark. Owner-written.
The model picks a theme name; it never writes a colour. The name is
model-supplied and becomes a path, so it is checked before the join —
`[a-z0-9-]`, at most 40 characters, no separator and no dot (proposed in #621)
— and a name with no file under `themes/` is a refusal at preview and at
install, never a silent fall back to `default`: a dashboard drawn in a theme
nobody wrote is a mistake to name, not to paper over.

---

## 5. Rung 1 — the tailnet

### 5.1 Routes

On `mecha serve`, under the existing owner check:

| Route | Returns |
|---|---|
| `GET /api/hud` | id, title, datasets with their `generated_at` and stale state |
| `GET /api/hud/{id}` | the validated spec and the theme |
| `GET /api/hud/{id}/data/{name}` | the dataset, with an `ETag` |

The page is `#hud/<id>` in the existing hash router, with a list at
`#hud`. Read-only; writes stay in the CLI. **`{id}` and `{name}` are
checked as identifiers in the handler, before either touches a path** — `{id}`
through `Installed::load(boards, id)`, which refuses a non-identifier before
the join (#621), and `{name}` against the loaded spec's declared datasets, so
a URL segment never reaches the filesystem on the strength of a check that was
made about a *file*.

### 5.2 Why the control surface's origin is acceptable here

`PUBLIC-SURFACE-RESEARCH.md` names the hazard: agent-authored markup on the
origin that holds the outbox's approve button. **It does not arise at rung 1
because nothing agent-authored executes.** The renderer is ours; the spec is
data validated against a subset with no destinations; text panels are escaped
and carry no links or HTML; **dataset values**, which may be third-party,
reach the DOM only as text, tooltips included (§4.1); Vega runs under the
interpreter with no `Function`. The existing CSP
(`security_headers`: `script-src 'self'`, `connect-src 'self'`) needs no
change.

Which is also why **rung 1 proves less about the factory than R12 wants**: the
tailnet's policy is looser on `style-src` (§4.2), it has no short-lived grant
under a polling page (§6.4), no vendor gate, and no box-side shape check. Each
of those is first exercised at step 5, which is why step 5 comes next.

That reasoning is conditional, and the condition is written down so nobody
loses it: **the day a dashboard may carry model-written script, it moves to a
separate origin.** Not before, and not "with care" on this one.

### 5.3 Authoring, and what the model sees

The model drafts in its workspace — `hud.json`, `loaders/*.toml` — with
the ordinary file tools, and checks its work with one new tool. The draft
directory `hud_preview` is given is a model-supplied path, so it goes
through `ToolCtx::resolve` like every other: a preview reads a draft inside the
workspace jail or reads nothing. Model-supplied *names* that become paths —
the theme (§4.4), a dataset's name — are proved safe before the join instead:
each is checked against a character set with no separator and no dot.

- **`hud_preview`** — validates the spec and loaders (§2.2, §3.2), runs
  each **local** loader once against its registered source (a remote source
  shows its last scheduled dataset — see Egress below), renders the dashboard
  headless, and returns the **screenshot** plus each dataset's row count and
  shape. Errors are named field by field. This is the visual loop: write,
  preview, look, fix. The screenshot travels as `ToolOutput::image`, the
  existing vehicle `image_view` uses, and inherits its cost: a transcript
  resends every image for the rest of the conversation, so five previews are
  five resident screenshots. Preview is the loop's end, not its middle —
  §8.1's 89 s per chart is the other reason.

Capabilities, declared honestly — and statically, because
`Tool::capabilities(&self)` takes no input and the loop reads it *before* the
batch runs, when nothing yet knows which sources a spec will name:

- `private_data`: always — it is a picture of private data.
- `untrusted_input`: **always**. The capability says what the tool *can*
  return, and any source may carry third-party content, even a v1 SQLite file.
  Whether a given result actually carries third-party values is
  `.from_outside()` on that result, set when a source it read **reaches a
  network — whatever its `content`** — or is a local source whose `content` is
  `third-party` or unset (§3.1: kind decides, `content` only tightens). This flag is the
  whole control, not a refinement: the conversation's untrusted taint arms
  only on `untrusted_input && external`, so a remote row returned without it
  would reach the privileged conversation clean.
- Egress: **`None`, and it stays `None`** — because the tool never runs a
  query against a remote source. It runs local loaders (`sqlite`, `mecha`)
  itself; for a remote one (Postgres, Sheets, anything over a network) it
  shows the dataset the last *scheduled* refresh produced, or says there is
  none yet.

  The alternative was a class, and it is the wrong one. A remote preview would
  send a model-authored query (an unbounded payload) to a host the model
  selects by naming one of several registered sources — the `http_fetch`
  shape, so `Chosen`, not `Blind`: a host in owner-written TOML is
  indirection, not a schema with no destination. Declared `Chosen`, an armed
  conversation could never preview a remote source; kept local, the question
  does not arise, and "no model in the refresh path" (§9) is the one rule
  covering every remote read. `None` has a second leg — the headless render
  itself must reach nothing — which step 6 pins with a loopback-only origin
  and no other network (§8).

**How a draft actually arrives (R18, 2026-10-12).** The paragraphs above
assumed the model writes `hud.json` and `loaders/` with the file tools. A web
chat then started read-only, where `fs_write` is refused, and the first attempt on
2026-10-12 also had no way to learn a source's tables: it spent its whole
budget searching the web for a table that exists only on this machine. So the
draft is the tools' input instead, and three read-only tools carry it
(`mecha-core/src/tool/hud.rs`):

- **`hud_sources`** — each registered source's tables, as SQLite keeps their
  `CREATE` text, with each table's two newest rows (the cheapest way to show a
  format, such as `at` being `YYYY-MM-DD HH:MM:SS`); the boards installed and
  proposed; and the drafting guide (`hud/authoring.md`, whose worked example a
  test checks and runs). With `source` and `query`, one query's first 20 rows.
- **`hud_preview`** — `id`, `spec` and `loaders`, written to a scratch
  directory under the store and checked by `Installed::load_dir`, the same
  path an installed board takes; then each loader runs once through
  `draft::fetch`, which is the refresh's own path, refactored out of it. It
  returns every refusal by name, or each dataset's row count, columns and
  first rows, with a warning for an empty dataset or an all-NULL column. With
  `id` alone it returns that board's current files — a waiting proposal first,
  else the installed board — so a conversation can revise one.
- **`hud_propose`** — the same input; it must preview clean. It stages the
  draft in `~/.mecha/hud/proposals/<id>/` with each dataset's rows at that
  moment and `proposal.json` (when, the conversation's recorded taint as an
  `Origin`, and the draft's digest). The same id again revises it, and at most
  `draft::MAX_PENDING` wait. An installed board's id proposes a replacement.

**The picture (step 6, 2026-10-12).** `hud_preview` with `look: true` also
draws a clean draft and attaches the screenshot as an image block, capped at
the door as `image_view`'s are. It is offered only to a model that can see:
`with_look` is called at registration on `image_view`'s rule, and to any
other model the schema has no `look`. The render (`hud::render`) assembles
the draft as a publish does — the vendored renderer and the checked spec —
with the preview's rows as `./data/`. It runs the browser inside
`bwrap --unshare-all`: no network but the sandbox's own loopback. Of the
home it binds only four paths: the browser's own directory, the bundle
read-only, one output directory, and this binary. Nothing else, so no
`~/.mecha` as a whole, no keys and no transcripts.
Inside, the hidden `mecha hud render-inside` serves the bundle on that
loopback under the interactive CSP (`publish::interactive_csp`, the one
definition the outbox's preview origin also uses) and runs
`chrome-headless-shell` at it. Chromium's own sandbox is off inside
(`--no-sandbox`), because this machine's AppArmor refuses it user
namespaces; bwrap is the boundary instead, the one the shell sandbox
already trusts. That is what "a browser with no other network" (step 6)
rests on, rather than browser flags. The blank below the last panel is
cropped. With no browser, no `bwrap` or no built renderer, the result says
so and stays a text preview; it never falls back to an unconfined browser.
Measured 2026-10-12: about 2 s a render on the GB10.

`hud_sources` and `hud_preview` declare `private` and `untrusted` and mark a
result `from_outside` when a source it read is external; egress stays `None`
because every runnable source is a local file. `hud_propose` returns nothing
read from a source: a staged draft is named by its datasets, a refused one by
its refusals and each loader's reason, which never carry a value. So it
declares no reach. That is what keeps its record honest. The proposal's
`Origin` comes from `ToolCtx::recorded_taint`, the conversation as recorded
*before* the turn's batch, not from `ToolCtx::taint`. The latter is the
send gate's conservative union and folds in every batched tool's declared
reach, so a proposal read from it was always "untrusted" (review of #659). A
waiting proposal read back by `hud_preview` is marked `from_outside` unless
its origin is clean. None of the three is in an incognito chat's
allowlist.

**Installing is the owner's act.** `mecha hud install <dir>` copies a
draft into `~/.mecha/hud/boards/<id>/` and enables its loaders. The `<id>` is
the draft directory's own name unless the owner passes `--id`, and it is
checked as an identifier before it is joined onto `boards/` — the same rule
§5.1 applies on the read route — and an id already installed is refused rather
than overwritten; in the web UI it
is one accept on the proposals pane, as a fourth store beside the three it
already reviews. A model-drafted loader is a
model-proposed cron slot, and no lane promotes itself — the same reason
triggers are not model-installable.

**For a loader over a remote source, install is also the review.** A
scheduled refresh sends its query to that source's host, and the query was
drafted by a model — so the install surface shows each remote loader's query
and source in full, the way the outbox shows a publish, and the owner reads it
before it ever runs. Install also offers the owner **one run of each remote
loader, at their command** — no model in it, the owner watching — so a wrong
`[[column]]` surfaces as a shape refusal while the owner is looking, not at the
first scheduled refresh after review. Declining is allowed; the first refresh
then fails closed the same way, shown as stale with its reason. A `sqlite`
loader needs no more than install — a read-only
open of a file, whose data never leaves the machine at rung 1 (publishing it
at rung 3 is reviewed as §6.3 says) — and a `mecha` loader's
readout is a closed enum (§3.1), so neither has an effect to review.

The proposals pane is laid out for three stores ("short enough to sit
three-across on a phone"); a fourth means revisiting that layout, not only
adding a store. **As built (R18), a proposed board is reviewed on the
Dashboards page instead** (`#hud/proposed:<id>`), because the reviewable
object is the board itself: it is drawn there with the rows it had when
proposed, beside each query and a warning when the conversation had read
outside text, with Install (or Replace) and Reject. Install posts back the
digest the page was given, and the store recomputes it from the files, so a
proposal revised after the owner looked is refused (409) and reloaded, never
installed unseen. `mecha hud proposals` / `accept <id> --shown <digest>` /
`reject <id>` are the same from a terminal. Accepting a replacement keeps
the board's ledger, so generations keep counting for a publish's pushes, and
its publish markers; it drops the old datasets and refreshes at once. A
published board's changed loaders are not pushed until it is republished
(`Plan::LoaderChanged`, which the timer reports by name). The proposals pane, `backlog.rs` and `/queues` do not
list board proposals yet.

---

## 6. Rung 3 — the factory

### 6.1 The bundle

A `hud` template in `mecha-factory-publish`, class `interactive`: the
vendored renderer bundle, the spec, and the theme rendered to CSS. **No dataset
is inside a version.** A version is content-addressed, immutable and
addressable forever (`PUBLIC-SURFACE-DESIGN.md` §6); a snapshot baked into one
would make a data change a republish, or a push would mutate a version that was
promised never to change, and every version would keep its own snapshot for
good — three readings, each breaking a rule stated here. So datasets live
beside the versioned tree, under the bundle id (§6.2), outside the digest, and
the page fetches them on load. First paint is the renderer's empty state for
the moment that fetch takes.

The cost of taking datasets out of versions, named rather than discovered: an
older version, still addressable at `/b/{id}/v/{n}/`, reads the *current*
dataset — so after a shape-changing republish (§6.3), an old version's panels
bound to a changed column fail in place (§4.3's per-panel error) rather than
showing stale numbers. That is accepted: the alias moves to the new version,
an old version is a record of a layout rather than of numbers, and the failure
is visible, never silent.

**The control on code in the bundle is the CSP, enforced by the browser.** The
box serves `interactive` bundles without `'unsafe-eval'`, so any runtime code
construction — `new Function`, a bare `Function(`, `eval(`, `.constructor(` —
throws when it runs, whatever library carries it. The publish gate is
therefore **functional, under the real policy**: a browser load of the real
bundle under the real `interactive` CSP (`factory-publish serve --class
interactive`, then a headless load) in which **the charts render correctly and
every violation observed is accounted for** — named, with the degradation it
causes, or none. Not a zero count: §7.1 of the public-surface design measured
one violation on a working bundle (a library's `Function("")` feature probe
taking its slower path) and wrote down that "a violation appeared" and "the
page is broken" are not the same thing. A violation that changes the render —
a blocked runtime `<style>` the chart's appearance depends on, a chart that
needed the code it tried to build —
fails the gate; a probe that falls back cleanly is recorded and passes.

**The gate, as step 0 measured it, has three parts:**

1. **Our code is scanned, and the scan is a gate.** The renderer and the
   glue we write may contain none of the family — `new Function`, a bare
   `Function(`, `eval(`, `.constructor(`.
2. **Vendored libraries are pinned by sha256**, not scanned: a static scan of
   them is a report. Step 0's scan matched `vega.min.js` 7 times — four real
   `Function`-constructor sites (d3-dsv's row parser, and the expression,
   field-accessor and comparator codegens; the one `new Function` is also
   counted as a bare `Function(`) plus a method named `eval` and a
   typed-array `new x.constructor(n)` — and `echarts.min.js` 5 times, one
   real site (a GeoJSON fallback, matched twice, as `new Function` and as a
   bare `Function(`) and three `.constructor(` false positives; `vega-lite`, `vega-embed` and
   `vega-interpreter` had none. A grep gate would refuse every chart library on
   code that never runs.
3. **The runtime render decides**, under the real `interactive` CSP, by the
   one rule stated above: the charts render correctly, and every violation is
   accounted for. For `script-src` that means: a violation that changes what a
   chart shows fails the publish — a library that needs code it cannot build
   is a library this page cannot use, and the answer is a build without the
   codegen or §4.2's own SVG components, never a looser policy; a feature
   probe that is blocked and falls back cleanly (§7.1's `Function("")`) is
   named at review and passes, because nothing is lost. Step 0 measured
   **zero** `script-src` violations for Vega with `ast: true`, so today's
   bundle needs no such name. Its one violation (`vega-embed`'s injected
   `<style>`) is named in §4.2.

A new library digest is a change a review sees, which is what keeps (2) from
being an exemption that grows.

### 6.2 The dataset channel

The generalisation of `put_slots`:

| | |
|---|---|
| Push | `PUT /v1/bundles/{id}/datasets/{name}` with a new `Data` key scope; body = rows + `generated_at` + generation + loader digest + **`release`** — the publish version the push was made under, which is what makes "scoped to a release" implementable |
| Names | `{name}` is a dataset name, `[a-z][a-z0-9_]{0,63}`, and the box refuses anything else before it touches a path — the same rule the spec and loaders enforce at home (proposed in #621), restated here because this is the table a factory-side implementer reads |
| Replace | wholesale, ordered by generation. An **equal** generation whose digest and payload match what is stored returns success and changes nothing — the retry after a timeout, by `PUBLIC-SURFACE-DESIGN.md` §4's idempotency rule. A **lower** generation, or an equal one with different bytes, is refused — the out-of-order or forked push. **Generations are scoped to a release**: the box keys the channel by (bundle, `release`), a new publish (§6.3) starts it over, and a push naming a release that is no longer current is refused as **stale** — its own refusal, so home drops it rather than retrying; that is the retried push that arrives across a layout-only republish. **The publish seeds the channel**: releasing a dashboard (or republishing it) pushes each dataset's current snapshot under the new release as generation 1, so the page never opens on the empty state waiting for the next cron tick; "starts over" means a new (bundle, `release`) key with its own counter, and the previous release's stored bytes are dropped. (The two counters never disagree: home numbers each dataset's pushes monotonically, and the seed is generation 1 under a fresh release, below anything home sends next. The box's generation is therefore **channel-local** — it orders pushes within one release and does not name a home snapshot; the digest and `generated_at` do.) The owner can also reset the channel explicitly (`factory-publish dataset reset <id>`) — the recovery for a home that lost its ledger, which would otherwise be refused forever while the page silently stopped moving |
| Read | `/b/{id}/data/{name}.json` — under the bundle **id**, beside the versioned tree (`/b/{id}/v/{n}/`), never inside a version and never in its digest (§6.1). The template writes that base into the page, since a version's relative `./data/` would point inside it. The grant that admits the page must admit this path too (§10, item 2); `ETag` |
| Kept | **latest only** (R3); deleting the bundle deletes its datasets |
| Capped | a per-tenant byte budget — owed anyway (`PUBLIC-SURFACE-DESIGN.md` §14.9.3) and now urgent, since a dataset is the one thing a held key rewrites forever |

The box checks shape too, against the column list the publish declared: a push
whose columns differ from the published manifest is refused. Home's check is
the control; the box's is the backstop for a home that has lost its mind.

### 6.3 Review: the loader once (R4)

Publishing a dashboard goes through the outbox as any publish does, and the
reviewable object is **the rendered page with real numbers in it, beside each
loader's query and declared shape**. Releasing it approves both. From then:

- a refresh pushes only if the loader's digest equals the digest released;
- **changing a loader, a query, or a shape is a new publish**, back through the
  outbox;
- a loader over third-party content — any remote source, or a local one whose
  `content` is third-party or unset (§3.1) — is allowed, and the review shows that it
  is — its values are third-party text that will be published under the
  owner's name without a second look.

This is §14.6's signed-handler rule applied to data: what runs unattended is
exactly what a human released, and the machinery can refuse but not invent.

### 6.4 Who can see it (R6)

No new mechanism. A bundle's `Visibility::Private` is the default; the owner
invites people through the existing `share` grant (email-link sign-in,
per-owner daily budget); publishing is the `Public` flag. A private page's
grant is short-lived and re-checked on every fetch, so **a poll can outlive
its grant**: the page must treat a refused data fetch as "sign in again", not
as an empty dataset.

### 6.5 Out of the outbox's way

The outbox web view renders no preview for a publish today. The dashboard
publish needs one, so this arc builds it: the rendered bundle in a sandboxed
frame served from a **separate preview origin**, never by relaxing `mecha
serve`'s `frame-ancestors 'none'`. The directive that *does* change is on the
framing side: serve's CSP is `default-src 'self'` with no `frame-src`, which
refuses a cross-origin iframe, so the outbox page gains `frame-src` naming
exactly the preview origin — the directive `PUBLIC-SURFACE-DESIGN.md` §7.7
already names for this shape — and nothing broader.

---

## 7. The security reading, in one table

| Leg | Where it enters | What holds it |
|---|---|---|
| Private data | loaders | only owner-registered sources; read-only opens; the model names a source, never a credential |
| Untrusted content | any remote source, always; a local source whose `content` is third-party or unset | `.from_outside()` on preview results — decided by kind, tightened by `content` (§3.1); flagged at review |
| A way out | a remote loader's query (rung 1) | the model never runs one: preview shows the last scheduled refresh (§5.3); install shows the query and the owner reads it first |
| Effects | a `mecha` loader (rung 1) | a closed enum of read-only readouts in code, never an argv (§3.1) |
| A way out | the dataset push (rung 3) | the loader released once (R4); digest-pinned refresh; shape checked at home and on the box; no model in the refresh path |
| Code execution | the renderer | ours; no `{@html}`; Vega's interpreter; the CSP without `'unsafe-eval'`, and a functional browser probe at publish (§6.1); the spec has no destinations |
| The box lost | the factory | holds snapshots and public keys only — no database credential, no route home (R3) |

---

## 8. Build order

R12 orders this: the host dashboard (§11) goes end to end — tailnet, then
factory — before anything widens the source list or the authoring tools.
Its spec is written by hand for the prototype; the model-authoring loop comes
after the factory path is proven.

| Step | What | Where | Done when |
|---|---|---|---|
| 0 ✓ | **Measure the grammar, and the bundle.** — *done 2026-10-09, §8.1* — ~20 dashboard requests on the served model, Vega-Lite vs ECharts option JSON: valid / renders / looks right (judged from the screenshot). And the bundle-level questions §4.2 and §6.1 send here: build the real vendored bundles, scan them for runtime code construction, load them under the real `interactive` policy, and check that `vega-embed` passes `ast`/`expr` through | a scratch harness, results in this doc | a number per grammar; the CSP-violation count per bundle; the passthrough answer; **R2 confirmed or reversed** |
| 1 ⧗ | Spec types, the subset walker, loader TOML, shape check | `mecha-core/src/hud/` | unit tests refuse each forbidden field by name — proposed in #621 |
| 2 ⧗ | **Split in two PRs.** **2a** (built): `sources.toml`, the confined SQLite runner, the dataset store and ledger, `mecha hud {list, validate, install, refresh}`, `scripts/mecha-hud.timer`, the `doctor` finding. **2b** (built): the host sampler (`hud/host.rs`, `mecha hud sample`, `scripts/mecha-hud-sample.timer` — since moved to `system.rs`, `mecha system sample` and `scripts/mecha-system-sample.timer` by S0 of `SYSTEM-STATE-DESIGN.md`) and the host board (`scripts/hud/host/`, validated and run against sampler-written data in a test). The `doctor` finding also owes, once step 5 publishes, a **push the factory refused** (stale release, forked bytes, an error): home records each push's outcome, because after such a refusal the local refresh *succeeded* and a refresh-only check reads green while the published page is frozen. | core + cli | host samples accumulate; a dataset refreshes on schedule; a drifted query is refused |
| 3 ⧗ | The renderer, both builds (web app and standalone) — *built, §8.3* | `web/src/lib/hud/` | renders the host spec in light and dark; filters link panels |
| 4 ⧗ | *Routes and `#hud` built with step 3 (§8.3); the proposals store waits for authoring.* Serve routes and `#hud`; the proposals pane's fourth store and its layout (§5.3), **and the same store in `backlog.rs`'s walk** — a pending dashboard is owner-gated work, so `mecha review`, `/queues` and the backlog's readers must see it, the way every other store the pane shows is either walked or excluded there with its reason | `serve/`, `web/` | **rung 1: the host dashboard live on the tailnet**, installable from the phone |
| 5 | `hud` template, the three-part gate (§6.1), dataset channel, `Data` scope, per-tenant cap, digest-pinned push, outbox preview; **a `TRIFECTA.md` channel row** for the dataset push. It is not the first standing egress grant — `mecha-slots.timer` (§3.3) already pushes unreviewed on a schedule, and has no row either, so the row covers both. What is new is that this one's **payload shape was drafted by a model**: one review authorises every future refresh of a query a model wrote | `mecha-factory-publish`, `mecha-factory`, `serve/`, `docs/` | **rung 3: the host dashboard, private, updating on the factory** — rendering correctly under the real `interactive` policy with every CSP violation accounted for (§6.1) |
| 6 ✓ | `hud_preview` and the visual loop — *built: the text half with R18 (#659), and `look`, the headless screenshot (§5.3, "The picture")* | core tool + headless render | the model fixes its own broken chart from the screenshot; **the headless render loads the bundle under the `interactive` CSP from a loopback origin that serves only that bundle and its datasets, in a browser with no other network** — `Egress::None` (§5.3) rests on this render reaching nothing, so it is not left to §2.2's string screens alone |
| 7 | DuckDB runner (Postgres, Parquet, CSV); the one-variable environment allowlist (§3.1); install shows remote queries in full (§5.3) | core, `fetch.rs`, `sandbox.rs` (the allowlist entry is decided by the source in `sources.toml`, never a `Config` field — §1) | a Postgres loader runs confined and sees exactly one inherited variable; `hud_preview` never reaches it |
| 8 | Sheets source over `sheets_read` | core + mecha-docs | a picked sheet refreshes a dataset; `hud_preview` never reaches it |
| 9 | User docs | `website/docs/features/` | — |

Steps 1–4 are the tailnet prototype and need nothing from the factory
repository. **Rung 2 (publish with data frozen in) is skipped**: R12 moves
straight to the factory's live channel, and a frozen publish is step 5 with
the dataset channel left out, so it needs no step of its own. ✓ is done; ⧗ is built and in review (step 1, #621). Step 1 was built while step 0 ran: the spec's types, panels,
loaders and shape check are grammar-neutral, and only the Vega-Lite walker
assumed R2 — which step 0 then confirmed. Step 5 is deliberately next, not last: the factory is where this
design's untested assumptions live — the grant under a polling page (§6.4),
the CSP probe against a real Vega build, the box-side shape check — and
finding one wrong after steps 6–8 would mean redoing them.

### 8.1 Step 0: what was measured (2026-10-09)

Twenty-two dashboard chart requests over four small fictional datasets, sent
once each in each grammar to the router's loaded model,
`qwen3.6-35b-a3b-uncensored` — not `qwen3.8-27b`, which was not loaded and
was not swapped in — one at a time, each gated on no live voice call (none
was skipped). Rendered in headless Chromium under the factory's exact
`interactive` CSP (`script-src 'self'`, `style-src 'self'`, no
`unsafe-eval`), with vega 6.4.0, vega-lite 6.5.0, vega-embed 7.3.0,
vega-interpreter 2.3.2 and echarts 6.1.0. "Shows what was asked" was judged by
looking at each screenshot.

| | Vega-Lite | ECharts |
|---|---|---|
| Parses as JSON, no fences or prose | 22/22 | 22/22 |
| Renders under the CSP without throwing | 22/22 | 11/22 |
| Every referenced field exists | 22/22 | 19/22 |
| Shows what was asked (yes / partly / no) | **15 / 5 / 2** | **0 / 2 / 20** |
| Median latency per chart | 89 s (2,346 tokens) | 156 s (4,285 tokens) |

Latency is inflated — another session's image job shared the GPU throughout —
but the order of magnitude is the planning fact: authoring a five-chart
dashboard is minutes of model time, which is why the visual loop (§5.3)
previews and does not regenerate.

**Which parts of this carry to another model.** The measured model is a
3B-active mixture of experts, not the 27B dense `qwen3.8-27b` the research
framed; the numbers — 15/22, 89 s — are that model's and would move with a
swap. The reason for the ruling would not: ECharts' failure is a missing
feature of its grammar, and Vega-Lite's commonest failure is caught by the
walker whatever model makes it. R2 rests on the structural half.

**ECharts' failure is structural**: its option grammar has no aggregation, so
the model invented an `aggregate` transform or reached for ecStat, and renders
that succeeded drew raw rows or nothing.

**Vega-Lite's commonest failure is the walker's best argument.** Five of its
seven imperfect charts used another grammar's syntax — Vega's
`{"type": "aggregate", ...}` transforms, Vega-Lite v4's removed `selection`
key — which Vega-Lite **ignores silently**, drawing an empty or unfiltered
chart with no error. §2.2's refusal of unknown keys turns every one of those
into a named refusal the model can fix. **The subset walker is the main
correctness check, not only a security one**; it is what turns "renders wrong
and says nothing" into "refused, here is why".

The rest of step 0's findings are in place: §4.2 (the interpreter passthrough,
data before compile, the injected `<style>`) and §6.1 (the gate's three
parts). Raw outputs, screenshots and the harness were kept in the session's
scratch space, not the repository.

### 8.2 It is a feature, in the registry

HUD is an optional part of mecha, so it is an entry in `feature.rs`'s closed
registry, and its parts ask the registry rather than deciding for themselves:
`hud_preview` is registered (step 6), the serve routes answer (step 4) and the
proposals pane shows its store only when the feature is switched on — the pane
already gates a store this way. The pinned DuckDB binary (step 7) is a
sidecar the registry knows about, so `features --probe` and onboarding report
whether it is present instead of a loader discovering its absence at
refresh. The registry is a wire format; the id, once shipped, is `hud`.

### 8.3 Steps 3 and 4: what was built, and what waits (2026-10-11)

Built together, as the MVP the owner asked for ("the schema and svelte
builder and database integration is the core"): the renderer
(`web/src/lib/hud/`: `Dashboard`, `Chart`, `Table`, `Text`, `Filters`, the
pure `hud.js` and `theme.js`), the standalone build (`npm run build` runs it after the app,
`vite.hud.config.js`), the three read-only routes (`serve/hud.rs`) and
`#hud` / `#hud/<id>` in the app.

**Measured, headless Chromium, 2026-10-11.** Both builds were rendered under
the factory's strict policy (`script-src 'self'; style-src 'self';
connect-src 'self'`): the host board over its live datasets and a made-up
board with a filter, each in light and dark, at desktop and phone widths.
- Zero CSP violations and zero console errors in all eight renders.
- Every chart drew, no anchor reached the page (a text panel's markdown
  link rendered as its words), and choosing a filter value moved the bound
  KPI (250 → 108) and redrew the chart.
- **Step 0's one `style-src-elem` violation did not recur.** That run
  injected a `<style>` even with `defaultStyle: false`; with
  `actions: false` as well there is no menu to style, and nothing was
  injected. Step 5's probe still counts it, against the real template.
- On a phone a legend wraps into columns and a time axis asks for fewer
  ticks; both came from the screenshots. Since 2026-10-12 (#664) a
  one-column chart or figure on a phone sits two to a row. A table, a text
  panel and anything wider take the row, so a row of dials is not a long
  scroll. A text figure wraps rather than spilling. Every chart's text marks
  take the scheme's text colour, because Vega's default near-black was
  unreadable on the dark page.

**What waits, and why:**
- **Owner-written themes** (§4.4). One built-in `default`, light and dark,
  draws every spec for now; the theme store and the refusal of an unknown
  name come with the authoring loop.
- **The registry entry** (§8.2). The routes are `Owner::Core` until `hud` is
  a feature; with nothing installed they answer an empty list.
- **The proposals pane's store** (step 4's second half). A pending
  dashboard exists only once a model drafts one (step 6); viewing an
  installed board needs none of it.
- **The standalone build trusts the spec beside it.** It reads `hud.json` off
  the page's own origin, so there `chartRefusal` is the only check in the
  browser, not the second behind `vegalite.rs`. No producer ships that path
  yet; whatever does (step 5's publish) must write only a spec that passed
  the server's walker.
- **Polling period from the loader.** The page polls every minute (never
  under the 30 s floor); reading each loader's schedule waits for a route
  that carries it.

### 8.4 Step 5: what was built (2026-10-11)

In two repositories, split where the trust boundary is:

- **The box** (mecha-factory, its PR #24): `PUT /v1/bundles/{id}/datasets/
  {name}` behind a new `data` key scope, with §6.2's rules. A push names
  its release or is `stale`. Its columns and loader digest must equal the
  release's `datasets.json`. Generations order pushes within a release, an
  equal one with the same bytes is an idempotent success, and the rest are
  refused by code (`order`, `forked`, `loader`, `shape`, `undeclared`,
  `size`, `budget`). It is read at `/b/{id}/data/{name}.json`, and at
  `/g/{cap}/data/{name}.json` under the grant that opened the page (R16),
  with an `ETag`. The client gained `factory-publish dataset push|reset`, and
  an interactive bundle's `renderer/` is pinned by digest. The real renderer
  is refused by the blunt script scan on Svelte's error-doc and Vega's issue
  links, which nothing fetches.
- **Home** (this repository): `mecha hud publish <id> [--public]` assembles
  the bundle (`hud::publish::assemble`) into `~/.mecha/hud/staged/`, outside
  every run's workspace, so nothing but the owner can change it before release, and stages `factory__bundle_publish`
  in the outbox, authored by the harness, with that directory as the item's
  workspace: a release runs the tool under the item's workspace, and the
  factory's server reads nothing outside its root. Without it the first real
  release (2026-10-11) ran under serve's `work/web` and was refused. Each `mecha hud refresh` then
  pushes the published boards' datasets (`hud::publish::plan`) through
  `factory-publish dataset push`, reading what was released from the
  factory client's local store and never asking the box. The standalone page
  finds its data from its own path, and a page outliving its grant keeps its
  numbers and says to sign in again (R16). `npm run build` now builds the
  renderer into `dist/hud-renderer/`, so the one rsync that deploys the app
  deploys what a publish vendors.

- **The preview** (R17, §6.5): `mecha serve` binds a second listener when
  `[web] preview_port` and `preview_origin` are both set. `tailscale serve`
  exposes it as its own origin. It serves only a pending dashboard publish's
  bundle and the board's current rows, owner-checked, under the
  interactive class's CSP with `frame-ancestors` naming this machine's doors.
  The app's CSP gains `frame-src` naming exactly that origin. The outbox
  detail frames the page (`sandbox="allow-scripts allow-same-origin"`, safe
  because the origin is not the app's) beside each loader's query, flagging
  one changed since staging.

**Still owed for step 5:** §6.1's runtime gate run against the box's real
policy on the first real publish.

## 9. Deliberately not in scope

- Model-authored script, Svelte components included. If it ever comes, it comes
  with its own origin (§5.2).
- A push channel (SSE, WebSocket). Polling is ruled (R5); the cost of adding
  SSE later is one endpoint and a renderer option.
- Dashboards over data the box already holds — instrument submissions, poll
  tallies — which research Part 8 noted need no push at all. Not in v1: every
  v1 dataset comes from home through a reviewed loader, so there is one data
  path to secure; a box-side source is a later, separately argued addition.
- Viewer writes — annotations, inputs saved to the box. That is an instrument
  (§14.3) with a lease and a handler.
- Queries parameterised by the viewer, on any surface. Filters work over the
  dataset in the browser.
- Dataset history on the box. Latest only (R3).
- A model in the refresh path, for any reason — including "summarise this
  week's numbers" as a panel. A summary is a publish of model prose and is
  reviewed as one.
- MCP Apps packaging. The renderer could ship as a `ui://` resource later; no
  chat host is a target here.
- **The web UI served from the factory** (R11). Deferred by the owner. The
  research arm's answer stands for whoever reopens it: the full UI needs a
  route home, which the trust-direction rule forbids; read-only views pushed
  from home do not, and this design is one.

## 10. Open

1. ~~**Whether the host dashboard may ever be public** (§11.4).~~ **Ruled
   (R14):** it may, later; private for now.
2. ~~**Grant lifetime against polling**~~ **Ruled (R16): re-sign-in, and the grant covers the data path.** (§6.4) — whether the factory's private
   grant gains a refresh path for a long-open page, or the page simply asks for
   sign-in — and the grant's scope, which must cover `/b/{id}/data/` as well
   as the version the page loaded from (§6.2). A factory-side decision; it does
   not block rung 1.
3. ~~**The name.**~~ **Ruled (R15): `hud`.**

---

## 11. The first dashboard: the host's load (R13)

What the machine running mecha is doing — memory, storage, GPU, CPU, and how
many processes — broken down by **what kind of work** it is doing, and
nothing finer.

### 11.1 Privacy by construction: the sampler is the boundary

The owner's condition is absolute — no detail about any process beyond a
generic category — so it is not enforced by the loader, the spec, or review.
**It is enforced by what is ever written down.** A sampler aggregates at the
moment of sampling into a row whose type holds only numbers and closed enums;
a process name, command line, pid, path or unit name never reaches
a store, so no query, loader or publish downstream can leak one. The same
shape as `situation.rs`: a record built from closed sets only. **Amended
2026-10-12:** the owner moved model names inside the line — the series'
per-model rows name the model each server runs (`SYSTEM-STATE-DESIGN.md`
§7.4, R6).

```rust
#[repr(u8)]
enum Category {
    Other = 0, ChatModel = 1, Embeddings = 2, Ocr = 3, Voice = 4, ImageGen = 5, Mecha = 6,
}
```

**The discriminants are a wire format.** Ninety days of rollups store a
category as its number (the row has no `String` field, by design), so
reordering the variants would silently relabel history. Each variant carries
an explicit number that is never reused or reassigned, a new category takes
the next free number, and a stored number this build does not know reads back
as `None` — the repo's rule for a closed enum written to an append-only store.

- **The mapping lives in code**: mecha's own systemd units — the router and
  the on-demand servers `llama_units.rs` ships, the voice services, the image
  server, `mecha serve` and the timers — each map to one category. An owner
  file may map further units, **into the same closed set only** — not in 2b:
  every unit on this machine maps from the table in code, so the file waits
  until one does not.
- **Everything unmapped is `Other`**, and it is summed, never itemised. A new
  service shows up as a bigger `Other`, which is the right failure.
- **Measured from cgroup counters, not by inspecting processes**: systemd's
  per-unit `MemoryCurrent`, `CPUUsageNSec` and `TasksCurrent` already exist
  for every unit (read here, 2026-10-09). GPU memory per process comes from
  `nvidia-smi --query-compute-apps=pid,used_memory` (as run in §11.2); the
  pid is used in memory to find its
  cgroup, then dropped — it is never written.
- **Storage by role, not by path**: the owner labels mounts in the same
  closed-set way (`system`, `models`, `data`); unlabelled mounts sum into
  `other`. A mount path is a detail. **2b records the root filesystem only**
  (a total and a used figure, no path), and the labels arrive with the first
  machine that has a second mount worth showing.
- **On unified memory, a category's memory includes its GPU memory** (found
  on the first real run, 2026-10-10). A CUDA allocation on the GB10 is system
  RAM that is not charged to the unit's cgroup, so by cgroup alone the chat
  model read 12 GiB beside 73 GiB of "other"; counted with its GPU memory it
  read 57 GiB beside 6 GiB. The sampler adds GPU memory to a category's when
  `nvidia-smi` reports no memory total of its own, and keeps them apart on a
  discrete GPU. `Other` is a remainder clamped at zero.
- **Unknown is recorded as unknown, never as zero.** Whether memory is
  unified is remembered across samples, so one silent `nvidia-smi` cannot
  flip what a minute's memory means; on unified memory a minute whose
  per-process GPU query failed records every category's memory as `NULL`,
  drawn as a gap. A sample whose `/proc/meminfo` or cgroup tree cannot be
  read is **refused** — recorded as zeros it would draw an idle machine,
  with `Other` absorbing the whole box — so the unit fails, the `now`
  loader empties, and `mecha doctor` reports a sampler that has not written
  for ten minutes. A category number this build cannot label reads as
  `unknown` in every shipped loader rather than dropping out of the join.
- **A test pins it, on the artifact**: `no_unit_name_ever_reaches_the_database_file`
  records samples that include an invented unit name and greps the database
  file's bytes for it — and for every real unit name — finding none. The
  same check on the first real run on this machine (2026-10-10) found none of
  the running units' names either.

### 11.2 What is sampled

Every minute, one row per category plus one system row:

| Series | Source | Note |
|---|---|---|
| Memory used / available, swap | `/proc/meminfo` | |
| Memory per category | cgroup `MemoryCurrent` | summed over the category's units |
| CPU % per category, load average | cgroup `CPUUsageNSec` deltas; `/proc/loadavg` | |
| Tasks per category, total | cgroup `TasksCurrent`; `/proc` count | a count, never a list |
| GPU utilisation, temperature, power draw | `nvidia-smi --query-gpu=utilization.gpu,temperature.gpu,power.draw` | `power.limit` is `[N/A]` on the GB10 (`GOAL-SYSTEM-DESIGN.md` §4.2) |
| GPU memory per category | `nvidia-smi --query-compute-apps=pid,used_memory` → cgroup → category | read on this machine 2026-10-09: the query field `used_memory` is accepted and its CSV column prints as `used_gpu_memory [MiB]`; it **does** report per process (one process at 6081 MiB) even though `memory.used` is `[N/A]` |
| Storage used / total per role | `statvfs` | |

**The GB10 has no separate GPU memory**: `nvidia-smi` reports
`memory.used [N/A]`, because GPU and CPU share one pool. So "GPU memory" is
never a total here, only a per-category share of the system figure, and the
dashboard must not draw an empty GPU-memory gauge as if the GPU had none. A
`[N/A]` is `None`, not zero.

### 11.3 Storage and retention

`~/.mecha/system/series.sqlite` (moved from `~/.mecha/hud/host.sqlite`
before it was ever deployed: the sampler is now `mecha system`'s, and the
HUD one reader of it — `SYSTEM-STATE-DESIGN.md`, S0): one-minute rows kept
seven days, a fifteen-minute rollup kept ninety. The sampler runs on its own
user timer (`scripts/mecha-system-sample.timer`, at :30 each minute, so the
:00 refresh reads
a completed sample) and writes nothing else. The fifteen-minute rollups are written for
step 3's longer ranges and have no reader yet; every bucket a gap in sampling
straddled is still closed, so the ninety-day series never shows "nothing"
where minutes were recorded. The dashboard's loaders are ordinary SQLite loaders over
it.

**The labels live in the store, written from code.** A loader reads the rows
by SQL, so a stored category never passes back through the enum — and a
mapping from number to name written in a loader's query would be a
model-drafted `CASE WHEN`, the silent relabel the fixed discriminants exist to
prevent. So the sampler also maintains a `categories (id, label)` table,
rewritten from the enum on every run; loaders join it, and a number with no
row there is drawn as "unknown", never as a neighbour's name.

### 11.4 The one thing categories do not hide

A category's activity over time is still a record of **when** that kind of
work happened — a voice series is, in effect, a log of when calls took place.
On the tailnet that is the owner reading their own machine. Published, it is
not process detail, but it is a pattern of life. **Ruled (R14):** private,
with invites, for now; it may be made public later, at the owner's choosing.
Whenever it is published — invited or public — its factory datasets are
coarsened to fifteen-minute buckets, so the pattern is no finer than it needs
to be.
