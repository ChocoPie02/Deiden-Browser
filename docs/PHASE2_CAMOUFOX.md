# Phase 2: Camoufox integration — mobile persona engine

**Status:** Phase 2.1 **done** (enum + download pipeline). Phase 2.2–2.4 TODO.
Build-health unchanged; `cargo fmt --check` passes clean.

**Why we're doing this:** Wayfern's cross-OS fingerprint gate is enforced
*inside* the Chromium binary, signed with Donut Inc.'s RSA key. We cannot
generate `os: "android"` or `os: "ios"` fingerprints locally. For the mobile
half of a multi-persona sosmed cluster, we bolt Camoufox on as a parallel
engine. Desktop personas stay on Wayfern.

## Architectural decisions

- **Dual engine, routed by profile `browser` field.** `browser: "wayfern"` →
  existing path. `browser: "camoufox"` → new path. UI gets a radio in the
  profile-create dialog.
- **Camoufox runs Firefox, not Chromium.** Automation is Marionette, not CDP.
  The existing `BrowserManipulationApi` (local HTTP server + CDP bridge in
  `api_server.rs`) will need a per-browser dispatcher. For Phase 2.1 we
  accept "Camoufox profiles cannot be driven by the local API yet"; manual
  launch works.
- **Camoufox fingerprint is passed via `CAMOU_CONFIG` env var** (JSON string),
  read once at process start. No CDP command equivalent to
  `Wayfern.createIdentity`. So the generation flow is simpler: build the
  config JSON client-side, set env var, spawn process. No cross-OS gate
  because Camoufox is open-source and client-controlled.
- **No cookie bot / scheduled automation / cross-device sync differences.**
  Camoufox profiles sync via `deiden-sync` the same way Wayfern profiles do
  (the sync server is engine-agnostic; it ships the profile folder bytes).

## Sub-phases

### Phase 2.1 — enum + download ✅ DONE

Completed changes:

1. ✅ `BrowserType::Camoufox` added to `src-tauri/src/browser.rs:19-27`,
   with `as_str() = "camoufox"`, `display_name() = "Camoufox"`,
   `from_str("camoufox") = Ok(Camoufox)`.
2. ✅ `CamoufoxBrowser` struct implements `Browser` trait (lines 317-343),
   delegating to `crate::camoufox::{get_executable_path, is_version_downloaded}`.
3. ✅ `mod camoufox;` wired in `lib.rs` (line 180).
4. ✅ GitHub releases API parser at
   `ApiClient::fetch_camoufox_version_with_caching()` in `api_client.rs`.
   Parses `tag_name` + `assets[]`, maps asset names to slot keys
   (`camoufox-<version>-<slot>.zip`), caches as `camoufox_version.json`.
5. ✅ Camoufox arm added to `downloader.rs:245` — URL selection based on
   host (os, arch) slot. Reuses the existing download pipeline (stream,
   checksum verify, extract, register).
6. ✅ `DownloadedBrowsersRegistry` auto-picks up `BrowserType::Camoufox`
   via the shared `BrowserFactory::create_browser()` factory.
7. ✅ Slot matcher handles 6 Camoufox platforms: `lin.x86_64`, `lin.arm64`,
   `mac.x86_64`, `mac.arm64`, `win.x86_64`, `win.i686`. Windows-on-ARM hosts
   fall back to `win.x86_64` (same trick Wayfern uses).
8. ✅ `DEIDEN_CAMOUFOX_VERSIONS_URL` env override for air-gapped mirror.

Verified live: GitHub API returns v159.0-beta.43 with all 6 assets at
`https://api.github.com/repos/daijro/camoufox/releases/latest`.

### Phase 2.2 — launch dispatch (half a day) — TODO

In `browser_runner.rs`, `launch_browser` reads `profile.browser`:

```rust
match BrowserType::from_str(&profile.browser)? {
    BrowserType::Wayfern => launch_wayfern(...),
    BrowserType::Camoufox => launch_camoufox(...),
}
```

Create `src-tauri/src/camoufox_manager.rs` with `launch_camoufox`:

1. Build `CamoufoxConfig` from `profile.wayfern_config.os` →
   `CamoufoxConfig::android_pixel8()` / `::ios_iphone15()` presets, then
   overlay user tweaks.
2. Serialize config to JSON.
3. Build Marionette port file in profile dir (Camoufox binds Marionette on
   `marionette.port` pref; need a `user.js` with `user_pref("marionette.port", <n>);`).
4. `TokioCommand::new(camoufox_executable_path)` with env:
   - `CAMOU_CONFIG=<json>` (the fingerprint)
   - `MOZ_LOG=nsHttp:3` (optional, for debug)
   - plus `-profile <profile_dir>` and `--marionette` flags.
5. Proxy: Firefox reads via `-MOZ_HTTP_PROXY_HTTP_URI=...` env (nope — use
   `user.js` with `network.proxy.type=1`, `network.proxy.http=<host>`, etc.).
   See `firefox-profile` crate or hand-write prefs.
6. Launch headful; register PID in `BrowserRunner::running_profiles`.

Extend `BrowserProfile` → add optional `camoufox_config: Option<CamoufoxConfig>`
alongside `wayfern_config`. Serialize both; use whichever matches the chosen
engine at launch.

### Phase 2.3 — UI additions (half a day) — TODO

1. In `src/components/wayfern-config-form.tsx` (or fork to
   `camoufox-config-form.tsx`), add an engine radio: Wayfern / Camoufox.
2. When Camoufox selected, show only mobile presets: Android (Pixel 8,
   Samsung S24, generic Android), iOS (iPhone 15, iPad). Hide the OS
   dropdown — the preset IS the OS.
3. Add template types "Mobile Android" and "Mobile iOS" to `docs/MULTI_AKUN.md`.

### Phase 2.4 — Browser Manipulation API (Marionette bridge, optional, 1–2 days) — TODO

For agents to drive Camoufox profiles via the same local HTTP API that today
drives Wayfern:

1. Add Marionette client (crate `marionette_client` or custom Firefox
   WebDriver over the Marionette protocol).
2. `api_server.rs` dispatches per-engine CDP↔Marionette translation.
3. Playwright automation Camoufox-side is easier: user's own script uses
   Playwright's Firefox backend directly, bypassing the local API.

**Decision point:** if Phase 2.4 takes longer than estimated, cut it from MVP.
Manual launch + manual automation (external Playwright) is enough for
puluhan-akun scale.

## Testing plan (for Phase 2.2 and after)

- Unit: fingerprint presets serialise to the exact JSON Camoufox expects.
  Cross-check against `camoufox-py` reference output (clone the repo once,
  run their test fixture, diff).
- Integration: launch headful, open `https://browserleaks.com/javascript`,
  verify navigator.* fields match the preset.
- Multi-engine: create 2 Wayfern desktop profiles + 2 Camoufox mobile
  profiles, enable sync, confirm both engines' profile dirs upload to the
  self-hosted bucket without collision.

## Out of scope (save for Phase 3)

- Firefox extension management parallel to Chrome extension management.
- Cookie import from Camoufox to Wayfern (and back). Profile family lock-in
  is fine for now.
- Mobile-specific Wayfern.setLocation equivalent. Firefox geo-prompt works
  via `CAMOU_CONFIG.geolocation_latitude/longitude` fields already.

## References

- Camoufox repo: https://github.com/daijro/camoufox
- Camoufox Python wrapper: https://github.com/daijro/camoufox-py
- Firefox Marionette: https://firefox-source-docs.mozilla.org/testing/marionette/
- Our scaffold: `src-tauri/src/camoufox.rs`
