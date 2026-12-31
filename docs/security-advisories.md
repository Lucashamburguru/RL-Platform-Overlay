# Dependency advisory exceptions

The release and scheduled dependency audits fail on unacknowledged RustSec
advisories. No vulnerability exceptions are currently configured.

## Seven-day dependency cooldown

Before compiling dependencies, run `python3 -I scripts/check_crate_age.py`
(`python` on Windows, Python 3.11 or later). The two `check_all` scripts run
this check locally and in CI. The release helper also checks before changing
version files. Direct Cargo commands and IDE builds do not run it automatically.

The check covers every crates.io version in the root `Cargo.lock`, including
transitive and platform-specific packages. A version becomes eligible 168 hours
after its UTC publication time. The check compares its checksum and version
with Cargo's local crates.io sparse index. A missing record triggers one
`cargo fetch --locked` to populate the cache without compiling dependencies.
Use the default sparse index. Missing or invalid dates, checksum mismatches
and unsupported remote sources block the build. Local path dependencies such
as `vendor/rdev` have no registry publication date and require source review.

After a dependency update, check the lockfile before building. If a version is
too new, wait until the reported UTC time or select an older, audited version
with `cargo update -p NAME --precise VERSION` and check again. For an urgent
fix that cannot wait, obtain explicit approval for a reviewed, version-specific
policy change. There is no automatic exemption. Keep the RustSec audit enabled.

### Temporary v0.1.71 age exception

For [RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html),
[RUSTSEC-2026-0740](https://rustsec.org/advisories/RUSTSEC-2026-0740.html) and
[RUSTSEC-2026-0741](https://rustsec.org/advisories/RUSTSEC-2026-0741.html),
the cooldown permits only the reviewed checksums for zbus and zbus_macros
5.19.2, zvariant 5.15.2 and zvariant_utils 4.2.1. The four upstream tags point
to [the same source revision](https://github.com/z-galaxy/zbus/commit/a07f1a9cc1676d06da997ee43b2c92c143c8d5fc).
The check accepts these pins during the pre-bump check on 0.1.70 and for
0.1.71. The last exception expires on 2027-01-05 at 11:10:25 UTC. Remove the
expired entries during the next dependency review. No RustSec advisory is ignored.

## Dependency maintenance after v0.1.68

The overlay uses PNG for icons and item previews and JPEG for replay arenas.
Keep these formats enabled explicitly on the direct `image` dependency. Its
default features previously pulled in `ravif`, `rav1e` and `paste`.

Jiff handles timestamps and local time conversions. Skrifa validates installed
fallback fonts using the same parser as egui. Neither `chrono` nor `ttf-parser`
is in the Windows MSVC dependency tree.

Four unmaintained packages remain in the lockfile through Linux dependencies.
Keep the warnings enabled while tracking these migrations.

- [#76](https://github.com/Lucashamburguru/RL-Platform-Overlay/issues/76) — Track
  `ttf-parser` through `winit`, `sctk-adwaita` and `ab_glyph`. Test Wayland
  window decorations and font fallback when updating the window stack.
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
