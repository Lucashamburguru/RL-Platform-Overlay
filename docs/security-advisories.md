# Dependency advisory exceptions

The release and scheduled dependency audits fail on unacknowledged RustSec
advisories. No vulnerability exceptions are currently configured.

## Dependency maintenance after v0.1.68

The overlay uses PNG for icons and item previews and JPEG for replay arenas.
Keep these formats enabled explicitly on the direct `image` dependency. Its
default features previously pulled in `ravif`, `rav1e` and `paste`. When updating
the font stack, test `owned_ttf_parser` and `ab_glyph` together. Version 0.25.3
of the parser requires a change present in `ab_glyph` 0.2.33.

Five unmaintained packages remain in the lockfile. Track these migrations
without suppressing the audit warnings.

- [#123](https://github.com/Lucashamburguru/RL-Platform-Overlay/issues/123) — Evaluate
  Jiff as a replacement for `chrono`. Check tournament reminders across daylight
  saving changes, replay date sorting, local history timestamps and UTC crash logs.
- [#76](https://github.com/Lucashamburguru/RL-Platform-Overlay/issues/76) — Track
  `ttf-parser` through both `ab_glyph` and the window system. Test font fallback
  and player names on Linux and Windows before changing the font stack.
- [#102](https://github.com/Lucashamburguru/RL-Platform-Overlay/issues/102),
  [#103](https://github.com/Lucashamburguru/RL-Platform-Overlay/issues/103) and
  [#104](https://github.com/Lucashamburguru/RL-Platform-Overlay/issues/104) — Track
  the migration to zbus 6 in the Linux accessibility dependencies. Verify that
  `zbus_names`, `zvariant` and `zvariant_derive` leave the dependency tree and
  check screen reader support.

## Resolved `quick-xml` advisories

The GUI stack uses `eframe`, `egui`, and `egui_extras` 0.36.2. Its updated
accessibility dependencies no longer require `quick-xml` 0.30. Wayland protocol
generation uses `wayland-scanner` 0.31.11 and patched `quick-xml` 0.41.0.
The temporary RUSTSEC-2026-0194 and RUSTSEC-2026-0195 exceptions have been removed
from the release and scheduled audit workflows.

## HTTP dependency migration

The application now uses stable `wreq` 0.16.1 and `wreq-util` 0.2.0, replacing
the yanked 5.3.0 and 2.2.6 releases. Upstream reset the version numbering when
the 6.0 release-candidate line became stable 0.16. The migration also replaces
the unmaintained `lru` 0.13.0 dependency with 0.18.5.

System-proxy support, charset decoding, and gzip, Brotli, deflate, and Zstandard
response decoding are enabled explicitly to preserve the previous client
behavior. Browser profiles and redirect policies are preserved. Scheduled
audits continue to check the remaining dependency tree.
