# RL Platform Overlay architecture

This document describes the current runtime architecture, data flow, concurrency model, persistence, and platform-specific window behavior.

## System overview

RL Platform Overlay is an out-of-process Rust desktop application. It does not inject code, read Rocket League process memory, or hook the game's renderer. Instead, it configures Rocket League's built-in local Stats API and connects to its loopback endpoint at `127.0.0.1:49123`. The app renders its own transparent, click-through HUD with `eframe`/`egui` and can open a separate second-monitor dashboard.

The local Stats API is the sole source of live game telemetry. A separate
read-only `Launch.log` reader can supplement account and playlist identification.
BakkesMod is not required.

```mermaid
flowchart LR
    RL[Rocket League Stats API<br/>127.0.0.1:49123]
    Transport[WebSocket / raw TCP transport]
    Parser[JSON framing and event parsing]
    Session[Session and lobby state]
    UI[egui overlay and dashboard]
    History[(SQLite history)]
    MMR[MMR provider]
    Ballchasing[ballchasing.com]
    Input[Keyboard and controller input]
    GameLog[Launch.log metadata]

    RL --> Transport --> Parser --> Session
    Session --> UI
    Session --> History
    Session --> MMR
    Input --> Session
    GameLog --> Session
    Ballchasing <--> Session
```

This out-of-process design avoids invasive integration with Rocket League and
uses a game-provided local API. It is not a guarantee about future game or
anti-cheat policy.

## Startup and runtime lifecycle

[`src/main.rs`](../src/main.rs) creates the Tokio runtime and calls `run` in [`src/lib.rs`](../src/lib.rs). Startup proceeds in this order:

1. Initialize application logging and create the shared [`AppState`](../src/state.rs).
2. Load `config.toml`, migrate legacy replay-upload membership into `replays.sqlite3`, start the asynchronous config writer, and initialize or recover `history.sqlite3`.
3. Inspect the Rocket League installation and, when configured, enable or repair `DefaultStatsAPI.ini` through [`src/setup.rs`](../src/setup.rs).
4. Load history totals and refresh the cached local player's rank when an identity is available.
5. Start the Stats API network task, default MMR-provider worker, keyboard/controller listeners, release check, and initial replay scan.
6. Enter the `eframe` event loop and render either the settings window, in-game overlay, second-monitor dashboard, or a combination of them.

Most long-running I/O uses Tokio tasks. Global keyboard and controller listeners and the config writer use dedicated OS threads because their libraries or blocking behavior are better isolated there.

## Replay library and downloads

Local scans and cloud sync build the merged library on blocking workers.
Publication checks both source snapshots under the replay publication lock.
Changing the trimmed API key advances the account generation, discards the
cloud listing and makes the next automatic sync eligible. Only an accepted
sync consumes that attempt. An obsolete sync stops paging and cannot publish
cloud metadata. The SQLite upload ledger remains device-wide for duplicate
detection. A sync checks its generation again before committing remote rows.
Library rows are cached against the actual ledger and metadata snapshots.

Replay validation, hashing and ledger queries run off the async executor.
The ledger writer keeps the per-content claim through the database write,
including when the awaiting task is cancelled.

### Downloads

Single and batch downloads share a worker, a maintenance read lock and an
in-memory request history. The worker spaces requests by at least 1.1 seconds,
allows 200 per rolling hour and honors HTTP 429 cooldowns. The limits are
conservative across [Ballchasing account tiers](https://ballchasing.com/doc/_api).
A file request has a 180-second total timeout and a 60-second read timeout.
The worker compares the content hashes of invalid local files before quarantine.
An unreadable, oversized or changed destination stops the batch. The worker
validates the downloaded replay, publishes it without overwriting a new file,
and records the remote content hash for upload deduplication. A changed key
or destination stops the batch. Retry state is local to the running app.

### File replacement

Hoops repair and restore stage a unique file beside the replay, flush it and
check the current contents against the expected input before replacement.
Only restore can recreate a missing file. The [item swap transaction](../src/item_swapper/transaction.rs)
checks each target again before installation and rollback. An existing
`upk.swap-previous` recovery file blocks installation and stays intact.

## Local replay dashboard

The viewer decodes replay data on its background thread. Each frame references
an immutable scoreboard built from recorded team, player and boost updates.
Unchanged frames share the same scoreboard. The follow camera links recreated
player records by account within the replay. When an ID is missing, it falls
back to matching full names on compatible teams during non-overlapping intervals.
The dropdown numbers matching labels so simultaneous namesakes remain selectable.

The library and the optional deferred replay viewport share one viewer in egui
context data. Only its current host advances playback. The root registers the
detached window independently of the active settings tab. Closing the window docks the viewer
and preserves the camera and playhead. The integrated roster and optional
**Dashboard** use the latest recorded frame at or before the playback time.
A docked viewer stops supplying the dashboard when its library page is hidden. This leaves the live dashboard
snapshot, Stats API parser, account selection, session counters and history untouched.

## Live telemetry pipeline

### Stats API configuration

[`src/setup.rs`](../src/setup.rs) reads and updates:

```text
TAGame/Config/DefaultStatsAPI.ini
```

The relevant section is `TAGame.MatchStatsExporter_TA`. The app preserves an existing positive packet rate, can write a selected rate, requires and repairs the port to `49123` to match the network client, and creates a backup before changing an existing file. Rocket League must be restarted after a configuration change.

### Transport and framing

[`src/network/transport.rs`](../src/network/transport.rs) continuously reconnects to the loopback
endpoint, then passes complete JSON values to the event router in
[`src/network.rs`](../src/network.rs):

- It first attempts `ws://127.0.0.1:49123` with `tokio-tungstenite`.
- If the handshake indicates raw TCP instead of WebSocket, it reconnects with `tokio::net::TcpStream`.
- Raw TCP bytes pass through `TcpJsonSplitter` in [`src/stats_api.rs`](../src/stats_api.rs), which separates complete JSON values while handling strings, escapes, and fragmented reads.
- Connection state, transport type, errors, and the most recent event name are published as diagnostics.
- A bounded in-memory diagnostic buffer retains up to approximately two minutes of recent Stats API payloads. It is written to disk only after an explicit support action and warning because payloads can contain player and match identifiers.

The end-user collection and privacy workflow is documented in
[Support and troubleshooting](support.md).

### Parsing and state transitions

[`src/launch_log.rs`](../src/launch_log.rs) reads bounded increments on a dedicated
thread, retaining only allowlisted account and map/playlist metadata. It requires
one identifiable running game process and a log modified since that process
started. Multiple plausible logs require an explicit selection in Setup. Missing,
unreadable, rotated, truncated or incomplete logs fall back to Stats API detection.
The account lock remains authoritative. Explicit live account data takes priority;
an account switch invalidates previous local rank requests and cached results.

Log playlist evidence requires an arena match, a current reader snapshot and a
map-load generation that has not been associated with another Stats API match
GUID. Menu, offline and replay map loads discard pending playlist information.
Stats API playlist IDs and playlist metadata take precedence over log evidence.
This metadata source can be disabled in Setup. It does not inspect process memory
or extract authentication tokens. Reading logs is not a guarantee of anti-cheat
approval.

[`src/game_paths.rs`](../src/game_paths.rs) discovers Steam libraries, arbitrary
Proton prefix IDs, Heroic per-game prefixes, common Windows Documents locations
and the optional `RL_OVERLAY_WINE_PREFIX` override. Discovery is refreshed in the
background. Setup and replay settings consume immutable candidate lists; ambiguous
installations/replay folders require selection rather than choosing a newest file.

[`src/stats_api_parser.rs`](../src/stats_api_parser.rs) converts loosely shaped JSON into typed parsing results and signatures. It is responsible for:

- normalizing event envelopes and nested `Data` values;
- parsing players, platforms, teams, local-player hints, scores, and match GUIDs;
- inferring session mode with an associated evidence source;
- producing roster, score, mode, and result signatures used for deduplication and diagnostics.

[`src/network.rs`](../src/network.rs) routes parsed events and publishes resulting state. [`src/session.rs`](../src/session.rs) owns session-oriented rules such as match start/reset, clock and score updates, mode records, streaks, early leaves, results, and replay exclusion.

The [lobby rank scheduler](../src/mmr/lobby.rs) owns cache expiry, batch
selection and retries. Batch and individual lookups share a one-minute
cooldown for HTTP 401, 403 and 429 responses. A partial batch allows individual
lookups and delays another batch for 30 seconds. Provider selection stays
explicit. The [ranked playlist table](../src/rank_playlists.rs) maps provider
IDs to names and canonical live modes, including legacy ratings that have no
live selection.

The Session page reads an in-memory match list shared across session snapshots.
The network handler appends one anonymous result when the HUD match counter
advances. Personal stats come from the matching retained roster only. The tab
does not read SQLite or change history preferences. Local rank refreshes retain
the first and latest ratings per playlist and season. After a result in a mode
with a ranked playlist, the network handler schedules a refresh after 20 seconds
through the existing account, rank setting, cooldown and single-flight checks.
Hosted local refreshes request `progress=1` on the single-player route. The gateway
caches these results separately for 15 seconds because batch snapshots omit
season rewards. The Session tab reads the latest account snapshot for reward
level, qualifying wins and per-playlist Sigma (stored in thousandths). Absent
counters mean unavailable, even if the player has a current competitive rank.
No match results are used to infer missing progress.


Completed matches can update SQLite history, trigger post-match automation, and schedule replay upload
work. [`src/network/touch_tracking.rs`](../src/network/touch_tracking.rs) maintains touch debouncing,
replay touch offsets, and teammate-bump estimates. Event processing also maintains a stable match
roster and a coherent `DashboardMatchSnapshot` for completed-match display.

[`src/match_events.rs`](../src/match_events.rs) retains up to 64 received live
goals, saves and demos, with scorer/assister and match-clock information where
available. It excludes replay playback and goal replay events, suppresses
duplicate event signatures, and resets on a new match. The dashboard shows the
latest eight events for its displayed match. Goal-speed payload values are retained
without conversion; unit validation against an actual game display is still needed
before exposing converted speeds.

## Shared state and concurrency

The process shares a single `Arc<AppState>` across the UI, Tokio tasks, and input/config threads. `AppState` groups state by domain:

| Domain | Main responsibilities |
| --- | --- |
| `flags` | Overlay launch, HUD/settings visibility, connection, replay, and exit flags |
| `hotkeys` | Recording state and keyboard/controller edge tracking |
| `game` | Players, local identity/team, session, match roster, touch state, and dashboard match snapshot |
| `system` | Configuration, setup/update status, HTTP clients, and automation coordination |
| `diagnostics` | Privacy-aware support reports, developer captures, and recent Stats API events |
| `mmr` | Provider selection, MMR cache, local refresh coordination, and debug status |
| `history` | SQLite connection, encounter summaries, totals, and refresh state |
| `replays` | Ballchasing status, SQLite upload ledger, SHA-256 upload coordination, sync/download work, and metadata caches |
| `boost` / `hoops_fixer` | Local tool status and background-work guards |

The synchronization strategy matches the data shape:

- Atomic booleans and integers represent small flags and counters.
- `ArcSwap<T>` publishes immutable, read-heavy snapshots such as configuration, players, session state, MMR results, and progress models.
- Mutexes protect compound mutable coordinators, queues, SQLite ownership, bounded logs, and status text.
- Settings rendering edits a draft without holding a lock. At commit, edited
  fields override the latest values and untouched fields retain concurrent
  changes. Directory checks run in the background with one outstanding check
  per field and a ten-second cache for the same path.
- Lobby history queries capture both a request generation and a database
  revision. A newer request, a lobby reset or a visibility setting change
  invalidates older results.
- Configuration changes are serialized by `config_update_mutex`, published through `ArcSwap`, assigned a revision, and sent to a dedicated writer thread. The writer coalesces pending revisions and atomically replaces the TOML file using a flushed temporary file.

The UI must not perform network or long-running filesystem work in the render loop. UI actions publish configuration or start background work, and completion is returned through state snapshots/status values.

## UI and window model

[`src/ui/app.rs`](../src/ui/app.rs) owns the primary `eframe` window. It has two main modes:

- **Stopped/settings mode:** a decorated-in-egui application surface with a custom title bar.
- **Launched overlay mode:** a transparent, always-on-top surface that draws the lobby, session, and teammate-boost HUDs. It becomes mouse-passthrough when settings and layout mode are closed.

The second-monitor dashboard is a separate deferred egui viewport implemented in [`src/ui/dashboard.rs`](../src/ui/dashboard.rs). [`src/ui/monitor.rs`](../src/ui/monitor.rs) selects a monitor and computes fullscreen or centered windowed placement. Dashboard visibility is independent of whether the in-game overlay remains enabled.

The UI module is split by responsibility:

```text
src/ui/app.rs                 application/viewport lifecycle
src/ui/lobby_overlay.rs       lobby and player HUD
src/ui/session_hud.rs         session overlay
src/ui/boost_hud.rs           teammate boost HUD
src/ui/dashboard.rs           second-monitor dashboard
src/ui/settings/              settings and support tabs
src/ui/monitor.rs             monitor enumeration and placement
src/ui/layout.rs              interactive HUD arrangement
src/ui/debug.rs               debug-only inspection UI
```

## Linux Wayland layer-shell HUD

On Linux, [`src/ui/wayland_overlay.rs`](../src/ui/wayland_overlay.rs) attempts
`zwlr_layer_shell_v1` when `WAYLAND_DISPLAY` is set, unless
`RL_OVERLAY_WAYLAND_LAYER_SHELL=0`. It uses a separate Wayland connection and EGL
context on a dedicated thread, reusing the existing lobby, session, boost, and
encounter-notice renderers with its own egui context. No game surface is read.
The worker reads the existing state snapshots and atomic flags; it does not
replace the primary eframe repaint binding or own settings state.

The surface uses `Layer::Overlay`, all four output anchors, exclusive zone `-1`,
keyboard interactivity `None`, and an empty pointer input region. The compositor
chooses the output unless `RL_OVERLAY_WAYLAND_OUTPUT` names an available connector.
Compositor configure events determine logical size; integer surface scale determines
buffer size. Regular updates run at up to roughly 30 Hz. Keyboard and controller
HUD events wake the Wayland event loop directly. A change in lobby visibility
bypasses the regular frame interval. All draws still wait for compositor frame
callbacks. Settings, layout mode, stop, and dashboard-only mode destroy the EGL
resources and layer surface. Recreating the surface also creates a fresh egui
context so its texture atlas is uploaded to the new painter.

While this backend is available, eframe keeps an ordinary settings/launcher
window. Arrange HUD uses the existing interactive fullscreen eframe surface.
The primary app owns a stop/join handle for worker shutdown. Missing protocol,
invalid output selection, compositor closure, or EGL errors log a reason and
return the app to its ordinary window backend. That fallback does not establish
Wayland fullscreen overlay support. Layer-shell does not implement global
shortcuts; the existing input backend's limitations still apply.

An opt-in live compositor test uses temporary AppState paths and no game install:

```bash
RL_OVERLAY_WAYLAND_SMOKE=1 cargo test --locked --lib live_layer_shell_smoke -- --ignored --nocapture
```

It checks EGL presentation and surface recreation across a settings transition.
It does not establish visibility above Rocket League, pointer delivery to the
game, fractional-scale quality, hotplug behavior, or Windows behavior.

## Windows transparency and borderless behavior

Windows needs additional handling beyond `ViewportBuilder::with_transparent(true)`:

1. **Layered DWM surface:** while launched, `set_window_transparency` applies `WS_EX_LAYERED`, sets full alpha, and extends the DWM frame through the client area. Clear egui pixels then remain transparent. The style and margins are removed again in stopped mode.
2. **One-pixel-short overlay:** the primary overlay is placed at the nearest monitor origin and sized to the monitor width and one logical pixel less than its height. Avoiding an exact monitor-sized borderless surface keeps Windows composition behavior compatible with transparency on affected systems.
3. **Mouse passthrough:** egui's `ViewportCommand::MousePassthrough` is enabled only when the overlay is launched and neither settings nor layout mode needs pointer input.
4. **Borderless style enforcement:** every frame, `enforce_borderless_style` removes caption, system-menu, thick-frame, minimize, and maximize styles that Windows/winit can reapply during viewport changes.
5. **Custom dragging:** in stopped mode, dragging the custom title-bar region sends `ViewportCommand::StartDrag`; close and minimize controls remain excluded from that drag region.

On non-Windows systems, the launched primary viewport uses the platform's fullscreen behavior rather than the Win32 layered-window path.

## Persistence and external services

### Local persistence

- `config.toml` stores user settings, cached local identity, replay settings, and integration credentials. On Unix it is created and repaired with owner-only permissions.
- Named HUD profiles in the config use an explicit versioned presentation schema
  (`hud_profiles.rs`). Copy/import includes HUD appearance and positions only;
  it excludes credentials, account IDs, paths, hotkeys and game-file actions.
  Imports validate size, schema version, finite scales and positions before
  application. An import adds a saved profile; applying it is a separate action.
- `history.sqlite3` stores optional match/player encounter history and uses versioned migrations plus corruption recovery.
  The History page loads full player notes. When lobby notes are enabled, the
  background lobby query also loads notes for roster accounts and collapses
  whitespace for single-line display. The local SQLite table links each
  note to a player row with cascading deletion. A background transaction checks
  the account, row ID and prior text before applying an edit.
- `replays.sqlite3` stores normalized replay upload membership, content hashes, remote IDs, file fingerprints, and timestamps. Automatic and bulk uploads share a content-keyed coordinator and publish a revisioned in-memory ledger snapshot for the UI.
- [`src/replays/cloud_sync.rs`](../src/replays/cloud_sync.rs) owns Ballchasing replay-list synchronization, constrained pagination, cloud metadata parsing, and merged-cache publication.
- [`src/replays/download.rs`](../src/replays/download.rs) owns replay downloads, including replay-ID normalization, strict payload validation, quarantine of invalid local copies, and atomic replacement.
- Replay files and backups remain in user-selected Rocket League/replay directories.
- Item Swapper caches the fetched catalog and stores a versioned manifest plus SHA-addressed pristine package backups under the application data directory.
- Selected appearance previews use a separate read-only UPK/texture decoder in
  `src/upk_swap/thumbnail.rs`. It follows inventory thumbnail object references,
  supports legacy inventory packages independently of the mutation parser, and
  bounds compressed data, mip dimensions and decoded allocations. The decoder
  reads `.tfc` texture caches only when referenced by a supported mip.
- `src/item_thumbnails.rs` owns a lazy worker with a four-job queue, a 64-entry
  memory cache, and a disk cache capped at 128 PNG/metadata pairs under
  `cache/ItemThumbnails`. Disk keys include package bytes, key, asset identity and
  decoder version; referenced texture caches are checked by size and modification
  time. Catalog refresh invalidates in-memory successes and failures. The UI
  retains only the two selected preview textures and falls back to text selection
  when extraction fails. No preview operation writes game packages or texture caches.
- Diagnostic logs or support exports are created only by the relevant enabled or explicit user action; recent raw Stats API events are otherwise memory-only.

The application data directory is `%APPDATA%/RL-Platform-Overlay` on Windows and `$XDG_CONFIG_HOME/rl-platform-overlay` or `~/.config/rl-platform-overlay` on other supported systems.

### Lobby ranks

The hosted provider sends up to eight distinct uncached remote player IDs to
`POST /get-skills-batch`. The gateway shares its per-player cache with
`GET /get-skills` and sends new misses in one PsyNet request. The overlay
matches results by ID. Missing or malformed rows fall back to paced individual
lookups. Authorization and rate-limit errors trigger a cooldown. Local refreshes,
single misses and provider overrides continue to use individual lookups.
Ranked tiers Bronze I through Grand Champion III display API divisions 0–3
as I–IV. Missing divisions are omitted.

### Tournament schedule

A single Tokio worker in [tournaments.rs](../src/tournaments.rs) coalesces
refresh requests and publishes immutable regional schedules through AppState.
It uses the rank service installation credential for `GET /get-tournaments`
with an optional `region` query and no player ID. Each tournament's StartTime
takes priority over the parent schedule time so Second Chance entries stay
separate. A response for a previous selection is discarded. Refresh errors
preserve the last schedule for that region and pause HUD notices.
The native and Wayland HUDs use the same time windows and never send game input.

### External network boundaries

| Destination | Purpose | Trigger |
| --- | --- | --- |
| Rocket League loopback endpoint | Live match telemetry | Continuous reconnect while the app runs |
| files.pengo.me/api/rl-mmr/v1 | Rank/MMR and tournament schedules | Installation registration on first lookup, authenticated ranks, schedule checks while Tournaments is open or reminders are enabled |
| api.tracker.gg | Optional rank/MMR provider | Explicit `RL_OVERLAY_MMR_PROVIDER=tracker` override or live diagnostics |
| Configured `RL_OVERLAY_MMR_API_URL` | Optional rank/MMR provider | Explicit endpoint override |
| ballchasing.com | Replay upload, listing/sync, metadata, and download | User enables/configures the integration or starts an action |
| GitHub Releases | Version metadata and release assets | Startup version check or user-approved update |
| Toga Files on GitHub | Current Rocket League package catalog and AES keys | Opening or refreshing Item Swapper, or applying the Gold Rush preset |

The shared HTTP clients have 15-second timeouts. The Ballchasing client disables redirects; pagination URLs are separately constrained to the expected HTTPS host. No code in the current architecture sends required first-party usage telemetry.

## Updates and distribution variants

Non-Microsoft-Store builds use [`src/update.rs`](../src/update.rs) to inspect GitHub Releases. A Windows update is accepted only after both its SHA-256 checksum and Ed25519 signature verify against the embedded release public key. The replacement is staged under the app config directory and launched through a generated update script.

The `microsoft-store` Cargo feature removes self-update, post-match input automation, and the game-file swap controls that are inappropriate for the Store package. CI validates normal Linux/Windows builds and the Microsoft Store/MSIX feature combination.

## Architectural boundaries to preserve

- Keep all game access out-of-process and limited to local files and the loopback Stats API.
- Keep Stats API parsing deterministic and independently testable from transport I/O.
- Never block the egui render loop on HTTP, replay scans, database work, or file modification.
- Publish compound read-heavy state as immutable snapshots instead of exposing partially mutated values.
- Keep external integrations optional, bounded, and explicit about the data they transmit.
- Preserve update signature verification in addition to checksum validation.
- Treat exported raw Stats API events, player/account identifiers, replay tokens, configuration, and local paths as sensitive data.
