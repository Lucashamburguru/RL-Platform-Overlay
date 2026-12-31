# RL Platform Overlay

RL Platform Overlay shows Rocket League player names, ranks, MMR, teammate boost,
and session statistics while you play. You can see this information without
leaving the game.

The app reads the built-in Rocket League Stats API and draws panels over the
game. You can also use a larger dashboard on a second monitor.

> [!IMPORTANT]
> **Separate app:** The app runs outside Rocket League. It does not inject DLLs,
> read or change game memory, or attach to the game renderer. This design does
> not guarantee compliance with future game rules or anti-cheat policies.

## Screenshots

The GIF shows the main pages, subpages, and record details. The pages use sample data.

![App page tour with sample data](assets/page-tour.gif)

<details>
<summary>Open the static screenshots</summary>

Use the compact overlay during a match. For a larger display, keep the dashboard
open on another monitor.

![Program Preview](assets/program-preview.png)

![Overlay Preview](assets/overlay-preview-small.png)

![Dashboard Preview](assets/dashboard-preview-small.png)

</details>

---

## Quick Start

1. Open the latest version on [Releases](https://github.com/Lucashamburguru/RL-Platform-Overlay/releases). For Windows, download **rl-platform-overlay.exe** from the **Assets** list. Double-click the downloaded `.exe` file to open the app.
2. Open **Setup**. Select **Auto-detect** to find your Rocket League folder.
3. Select **30 Hz Smooth** to enable the Stats API. If Rocket League is open, restart it.
4. In **Setup**, open **Your account**. The app can detect it from the current game log. If it cannot, enter **Free Play** and select your account.
5. Select your hotkeys. Use **Arrange HUD** to put the panels in position.
6. Select **Launch Overlay**. Then start a match.

If Auto-detect cannot find the game, select the Rocket League folder manually.
You can also change `TAGame/Config/DefaultStatsAPI.ini` manually.
Set `PacketSendRate` to a value greater than `0`, for example `30.0`.

### Linux Wayland fullscreen HUD

On a Wayland session, the app automatically tries a separate layer-shell HUD.
It requests the compositor's overlay layer so it can appear above a fullscreen
game. KDE Plasma and Sway support this protocol; standard GNOME Wayland does not.
Settings show a warning if the HUD is not ready. A protocol or EGL failure is
logged in `app.log`, and the app returns to its ordinary window backend, which
cannot guarantee visibility above fullscreen games on Wayland.

The HUD has no keyboard focus and passes mouse input through to the game.
Settings stay in a normal window; you can minimize it during play and restore it
from the taskbar. Opening settings temporarily removes the HUD. **Arrange HUD**
uses the existing interactive fullscreen window, then returns to layer-shell
when you finish and close settings.

The compositor chooses the output by default. To select a display explicitly,
set its Wayland connector name before starting the app, for example:

```bash
RL_OVERLAY_WAYLAND_OUTPUT=DP-2 ./rl-platform-overlay
```

Use `wayland-info` to find connector names. To disable the layer-shell backend:

```bash
RL_OVERLAY_WAYLAND_LAYER_SHELL=0 ./rl-platform-overlay
```

Layer-shell does not provide global keyboard shortcuts. Existing keyboard
hotkeys can depend on XWayland and compositor behavior; use the settings window
or controller if they do not work while the game has focus. Fullscreen game
stacking, fractional scaling, and display changes still need testing on each
target compositor.

---

## Features

### Tournaments

Open **Tournaments** to see official start times in your local time zone,
team sizes, modes, and live countdowns. Under **Time format**, choose **12-hour**
(2:30 PM) or **24-hour** (14:30, the default). The app saves your choice.
Second Chance entries have their own
start times. Choose your schedule region to match the game. **Service default**
uses the rank service account's region and can differ from yours.

Enable **Show HUD reminders** for a 15-second notice at 15 and 5 minutes
before each start. Leave the overlay running with the lobby HUD visible and
settings closed. Reminders are off by default. The app checks the schedule
every five minutes while the tab is open or reminders are enabled. Use
**Refresh** to check sooner. Join tournaments in Rocket League.

### During a match

- **Lobby overlay:** See player names, platforms, ranks, divisions and MMR without a change
  to the active window. Compact mode shows the division as a Roman numeral next to the rank icon when available.
  A gold crown marks the highest known current MMR in the active ranked playlist
  on the HUD and dashboard. At least two human players must have comparable
  ratings. Ties share the crown. Toggle **Show MMR Crown** in the lobby settings.
  Peak ratings and ratings from other playlists do not count.
- **Teammate boost HUD:** See teammate boost. You can change the display style,
  size, and position.
- **Session** tracks completed live matches since app launch. Filter by mode,
  hover over the trend chart for match details, switch metrics, and expand
  **Match log** to review individual results. Win and loss averages use the
  local player's available stats. Unclassified results are excluded from win
  rate. Early exits follow the session HUD rules and are marked in the log.
  Results stay in memory and clear when the app closes.
- **Session MMR** compares the first and latest successful readings for each
  ranked playlist on the current account. Enable **Show Ranks & MMR** for
  automatic refresh after matches or use **Refresh MMR**. Ratings may lag
  behind results. Late baselines are labeled and reset on account or season
  changes. The HUD settings remain under **Overlay > Session**.
- **Season rewards** in **Session** shows your earned tier and qualifying
  wins toward the next tier. If the service omits the counters, it shows
  **No season reward progress reported yet**. Try **Refresh MMR** after a ranked match.
  The mode filter does not change account progress.
- **How sticky is my MMR?** in **Session** shows a level for each ranked
  playlist with a Sigma value. **High** means Sigma is at most 3.000.
  **Medium** means it is above 3.000 and at most 4.000. **Low** means it is
  above 4.000. These are estimates for the overlay. Higher stickiness usually
  means smaller rating changes. The matchup also matters. Use **Refresh MMR**
  to update the values.
- **Second-monitor dashboard:** Use a larger display of lobby and session data
  on another monitor.
- **Panel positions:** Move the panels to the positions you want. During a
  match, mouse clicks pass through the panels to the game.
- **HUD profiles:** Save named appearance and position profiles under
  **Overlay → Lobby → HUD profiles**, or copy and import them to share a layout.
- **Player notes:** Open **History**, expand a player, write a note and select
  **Save note**. Search saved text or select **With notes**. Empty the editor
  and select **Delete note** to remove a note. Notes follow the player's
  account across name changes and stay in the local History database.
  To see a one-line preview below each player in the compact or expanded lobby
  overlay, enable **History → History settings & maintenance → Show player notes in lobby**.
  This option is off by default. Anyone watching your overlay can read the preview.
  **Clear History** deletes all saved notes along with encounters.
- **Familiar-player notices:** Enable brief match-start notices in History
  settings to see players you have met in completed matches.
- **Match events:** The dashboard shows received goals, assists, saves and demos
  alongside scoreboard highlights.
- **Hotkeys:** Show or hide the HUD and settings with a keyboard or controller.

### Replays

- **Watch a replay** in **Replays > Replay Library**. In **Browse**, select a
  match by date to see its scoreboard. Filter by match type or availability,
  search for a player or date, and star matches to find them later. The library includes
  [RLStats arena screenshots](assets/arenas/README.md) for offline use. Variants
  without screenshots can use a preview of the same base arena.
  Missing team totals are recovered from consistent goal logs. A question mark
  means the score could not be verified. **Preview play** loads a local recording for scrubbing.
  Use **Dashboard** to start playback with the dashboard enabled, or
  select **Watch replay**. Download cloud-only matches first. To select a local
  folder, open **Uploader**. The viewer reads local files without a Ballchasing
  account or a running game.
  The viewer shows the recorded score, clock, player stats and boost bars.
  Toggle **Stats** to give the field more space. In narrow windows the roster
  moves below the controls. **Pop out** opens a resizable window that keeps
  playing while you browse other tabs. Move it to another monitor or select
  **Full screen**. Press Escape to exit full screen. **Dock** or the window
  close button returns playback to the library. **Close replay** ends playback.

  Switch between **Top down** and **3D orbit**. Drag to rotate the 3D view.
  Use the **Full field** menu to follow the ball or a player. **View options**
  lets you toggle **Boost meters** and **Demolitions and respawns** separately.
  Each meter shows the recorded boost above a car. No meter means there is no
  reading. A red **DEMO** marks the demolition location. A green **RESPAWN**
  marks where the same player returns in a new car within 10 seconds.
  Other options include zoom, height guides, the ball trail, names and camera reset.
  **Keep ball in view** frames both the selected player and the ball. If the car
  disappears, the camera follows the ball until the player returns.
  Drag the timeline to pause and seek. The outer transport buttons step one
  recorded frame at a time. The inner buttons skip five seconds. Select a
  colored goal marker or scorer to watch from five seconds before the goal.
  Player cars use original team-colored models chosen from recorded body IDs.
  The viewer uses the active team's preset when available and a generic sports
  car for unknown bodies. Top down emphasizes heading, while 3D shows flips and rolls.
  Dunk House and The Block use a schematic Hoops court with elevated rims
  in the library preview and both playback views.
  Blade Ball recordings on Vent use a drawn octagonal preview and a schematic
  court. The library shows **FFA** for Vent recordings without team scores.
  The replay dashboard shows individual points and available boost readings.
  Select **Dashboard** to follow the recorded match clock, team score,
  player stats and available boost readings as you play, pause or seek. If the
  dashboard is off, the viewer opens a temporary window on the selected monitor.
  Toggle **Dashboard** off to return to live data or close the temporary window.
  In Dropshot, **Stats** shows player and team damage
  at the playback time. **Preview play** shows **Final damage** for the last
  recorded roster. The replay dashboard includes a Damage column. Team totals
  require a recorded value for each listed player. Live dashboard damage
  depends on an optional player field that the game may omit.
  Replay playback does not write to live history or session totals.

  Other arenas use the standard soccer field. Files over 16 MiB and recordings without
  supported movement data cannot play.

- **Download a batch** in **Replay Library**. Set a replay folder and API key
  in **Uploader**, then open **Replay Library** and select **Sync Cloud**.
  Switch to **Compact**. Check individual cloud matches
  or use **Select missing** and **Download selected** for the current filter.
  The library requests one copy per missing match. You can also paste several
  Ballchasing replay links or IDs into **Uploader**, separated by commas or lines.
  Files download one at a time. **Stop after current** keeps completed files.
  **Retry remaining** retries failures and unfinished files after any cooldown.
  The pending list lasts until you start another batch or exit the app.
  If a local replay is corrupt, the app checks it again before moving it
  aside. A changed or unreadable file stops the batch and stays in place.
- **Ballchasing:** Upload, download, and organize replays through ballchasing.com.
  Automatic uploads check uncached files modified in the last 15 minutes at
  startup and after matches. Use bulk upload to send older replays.
  Turning off auto-upload stops pending automatic uploads. Changing the API key,
  visibility, or replay folder stops pending uploads in both modes. A request
  already sent can still complete. Changing the API key clears the cloud
  listing. The Replays page starts a new sync when you finish editing the key.
  The local upload record stays on this device across key changes.
- **Hoops replay repair:** Repair supported legacy Hoops replays. The app makes
  a backup before it changes the replay. If the original changes or disappears
  during repair, the app skips replacement. **Restore Backups** restores missing
  files and replaces only matching repairs. If a replay has changed, the app
  keeps both files. Move the changed replay aside to restore the backup.

### Gold Rush preset

The app makes appearance and sound replacements from installed Alpha and Standard
Boost packages and sound banks. It downloads current package keys and keeps
verified backups. After a game update, the app makes the appearance package
again from the installed files.

### Item Swapper

You can search the installed item catalog and replace one item appearance with
another. The catalog includes bodies, wheels, boosts, trails, goal explosions,
toppers, antennas, and paint finishes. Replacements use current game files.
You can restore each item separately.

Selecting an appearance item shows its installed inventory thumbnail below the
picker when a supported image is available. Previews load in the background and
are cached locally; **Refresh catalog** reloads them after a game update. Missing
previews do not prevent item selection. These are static inventory images, not
3D previews, and a shared package may have variants that look different. Engine
Audio uses the text selector without appearance previews.

For boost sounds, you can:

- Keep the original sound of the target boost.
- Use the sound of the selected appearance.
- Select another installed boost sound.

To change only the sound, select the same boost for the appearance and target.

A shared sound bank affects all boosts that use that bank. Replacements can
share a bank if their sound selections agree. The app prevents replacements
with different sound selections for the same bank. Sound banks that the app
cannot change are unavailable in the selection list.

If you restore one appearance, other replacements keep the shared sound.
The original sound returns when you restore the last replacement that uses it.
To hear individual boost sounds, disable the Standard Boost audio override in
Rocket League.

### Engine Audio

The **Engine Audio** category in Item Swapper replaces one selectable engine sound
with another installed sound.

1. Select a source sound and a target engine sound that you own.
2. Apply the replacement.
3. In Rocket League, equip the target engine sound under **Engine Audio**.

Engine sound replacements use installed audio-profile packages. You can apply
or restore each replacement separately. Packages that the app cannot change are
unavailable in the selection list.

The Gold Rush preset, Item Swapper, and Hoops replay repair tool change local
game files or replay files when you use these tools.

---

## Help and Support

The [support and troubleshooting guide](docs/support.md) describes Setup Readiness,
connection problems, incorrect game mode or team detection, and diagnostic data
with privacy protection. It also explains recent Game API logs.

---

## Developer Information

This section describes the development tools and build commands.

### Development Tools

- **Language:** Rust
- **User interface:** egui / eframe with the Glow renderer
- **Input:** GilRs for gamepads and rdev for keyboards
- **Data sources:** Rocket League Stats API and the pengo.me rank service, hosted on a Google Cloud VPS
- **Supplemental context:** Read-only `Launch.log` account and playlist detection
  with current-launch checks; this can be disabled in Setup.

### Project Documentation

- [Architecture](docs/architecture.md)
- [Rocket League Stats API notes](docs/API/stats-api.md)
- [Support and troubleshooting](docs/support.md)
- [Release process](docs/releasing.md)
- [Security advisory policy](docs/security-advisories.md)

### Build from Source

Install the Rust toolchain before you build the app.

#### Windows Build Dependencies

Windows builds require **CMake**, **NASM** (Netwide Assembler), and **LLVM**.
LLVM supplies `libclang`. The build uses `bindgen` and `libclang` for the
BoringSSL/wreq dependencies.

Install these tools with `winget`:

```powershell
winget install Kitware.CMake
winget install NASM.NASM
winget install LLVM.LLVM
```

Set `LIBCLANG_PATH` to the LLVM bin folder, for example
`C:\Program Files\LLVM\bin`. Then restart the terminal.

> [!NOTE]
> Development and tests occur mainly on Linux. Windows builds can require more
> packages, Visual Studio Build Tools, or changes to the local environment.

#### Build Command

Use Python 3.11 or later for the [seven-day dependency check](docs/security-advisories.md#seven-day-dependency-cooldown).
Run it before building, especially after a change to `Cargo.lock`. On Windows,
use `python` in place of `python3`. Both `check_all` scripts run it automatically.

```bash
python3 -I scripts/check_crate_age.py
cargo build --locked --release
```

### Debug Mode

Use the `--debug` command-line flag to show the **Debug** tab in settings.
This tab shows raw packet data, provider details, and network state.

For the compiled Windows app:

```powershell
.\rl-platform-overlay.exe --debug
```

For the compiled Linux app:

```bash
./rl-platform-overlay --debug
```

From source:

```bash
cargo run --locked -- --debug
```

### Debug Capture

Use this command to save raw game output for parser diagnostics:

```bash
cargo run --locked --bin debug_game_output -- --seconds 30 --output rl_game_output_debug.txt
```

### Update the Page Tour

Install ImageMagick 7. Then run this command from the project folder:

```bash
bash scripts/make-page-tour.sh
```

The script captures the actual user interface with sample data and makes
`assets/page-tour.gif`. It does not require a game installation or API credentials.

### Stats API Detection Problems

After a detection problem, the app can save recent Game API events.
Usually, you do not need to start a developer capture before the problem occurs.
See [Support and troubleshooting](docs/support.md#the-game-mode-teams-or-match-state-is-wrong).

---

## AI Disclosure

Development and code changes for this project used assistance from the
**Gemini** and **Codex** AI models.

---

## License

MIT
