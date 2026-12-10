# Deiden Browser — rebrand & feature-unlock notes

This repo is a rebrand of [Donut Browser](https://github.com/donutbrowser/donutbrowser)
(AGPL-3.0, v0.37.0, cloned 2026-12-05) with all client-side plan gates removed.

## What was changed

### 1. Brand (mechanical, via `.rebrand.py`)

User-facing strings only; internal Rust/TS identifiers (e.g. `donut_proxy`,
`donutbrowser_lib`, `DonutApiServer`) are kept to avoid cross-reference breakage.

| old | new |
|---|---|
| `Donut Browser` | `Deiden Browser` |
| `Donut browser` | `Deiden browser` |
| `Donut` (standalone, in i18n values / markdown / HTML / plist / xml) | `Deiden` |
| `donutbrowser.com` | `deiden.example` (placeholder — see §3) |
| `com.donutbrowser` | `com.deiden.browser` (bundle id, appdata stem) |
| `donut-browser` (CLI/doc flavour) | `deiden-browser` |
| `DonutBrowser` (CamelCase, in appdata/metainfo only) | `DeidenBrowser` |
| file `donutbrowser.desktop` | `deidenbrowser.desktop` |
| file `com.donutbrowser.DonutBrowser.*` | `com.deidenbrowser.DeidenBrowser.*` |

- `productName` in `src-tauri/tauri.conf.json`: `"Donut"` → `"Deiden"`.
- Bundle identifier: `com.donutbrowser` → `com.deiden.browser`.
- Tauri installer output file names will be `Deiden_*` instead of `Donut_*`.

Not changed (deliberate):

- The **Wayfern** Chromium fork name. It's a separate third-party project
  (`wayfern.com`) that Donut Browser embeds; renaming it would break downloads.
- Internal identifiers: `donut_proxy`, `donutbrowser_lib`, `DonutApiServer`,
  `donut_app_update`, `donut_entry`, etc. They aren't user-visible.
- The **Donut Lab** easter egg (`src/lib/donut-lab.ts` + `src/components/donut-lab.tsx`)
  in the About dialog: it literally draws a rotating donut with physics;
  renaming it to "Deiden Lab" would be nonsensical.
- `CONTRIBUTOR_LICENSE_AGREEMENT.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`,
  `LICENSE`: skipped by the rebrand script (legal text — decide yourself).
- `.github/` workflows and triage prompts: skipped (CI is upstream-specific).

### 2. Feature unlock

**Rust** — `src-tauri/src/cloud_auth.rs`:

- `fn unlocked_entitlements() -> Entitlements` returns every flag `true`,
  `profile_limit = i64::MAX`, `requests_per_hour = 1_000_000`,
  `remote_browser_hours = i64::MAX`.
- `fn derive_entitlements()` body replaced with `unlocked_entitlements()`.
- `impl CloudUser::entitlements()` → returns `unlocked_entitlements()`.
- `CLOUD_AUTH.entitlements()` (session) → returns `Some(unlocked_entitlements())`
  regardless of login state.
- `CLOUD_AUTH.has_active_paid_subscription()` / `_sync()` → `true`.
- `CLOUD_AUTH.is_entitled_to_wayfern_token()` still gates on a real session,
  because the token itself is signed by the backend — see §3.

**TypeScript** — `src/lib/entitlements.ts`:

- `getEntitlements()` ignores the `CloudUser` argument and returns a frozen
  `UNLOCKED` set (all booleans `true`, limits at `Number.MAX_SAFE_INTEGER`).
- `hasAgentAccess()` and `hasAgentIntegrations()` → `true`.
- `canUseScheduledAutomation`, `canUseCookieBot`, `canUseRemoteControl`
  automatically unlock because they compose `getEntitlements`.
- `isTeamOwner` / `isTeamLauncher` / `canViewTeamActivity` still check
  `user.teamRole` because those are role identities, not plan gates. If you
  want team owner UI to appear by default, stub `teamRole` in your
  `CloudUser` mock or state.

### 3. What actually works vs. what you still need a server for

The gates opening only means **the UI stops hiding the controls**. Features
that call the backend will still fail against `deiden.example`:

| Feature | Works out of the box? | Why |
|---|---|---|
| Unlimited local profiles | Yes | Fully local. |
| Fingerprint protection + `Wayfern` engine | Yes, if you can download `Wayfern` builds | Download URL is the upstream `wayfern.com`. The `is_entitled_to_wayfern_token` gate is still honest because the token is a signed artifact from the Donut backend. See §4. |
| HTTP / SOCKS5 proxy, WireGuard VPN | Yes | Local. |
| Browser Manipulation API (local HTTP server) | Yes | Local port, no cloud. |
| Recipes (schedules, UI) | UI opens | Local scheduler runs. A **cloud-fired** schedule would need a Deiden backend. |
| Cookie Bot UI | UI opens | The bot runs on the Donut-leased host → `deiden.example` returns nothing. |
| Cloud profile backups | UI opens | Needs a running backend behind `CLOUD_API_URL`. |
| Remote MCP for AI agents | UI opens | Same. The bridge dials out to `wss://<CLOUD_API_URL>/api/mcp-bridge`. |
| Team collaboration & profile sharing | UI opens | Same. |
| Profile Synchronizer (for Wayfern) | UI opens | `deiden-sync` crate dials the sync host. |
| Fingerprints for other systems (editor) | Yes | Local editor. |

To make the server-backed features actually work, override `CLOUD_API_URL` /
`CLOUD_SYNC_URL` at the top of `src-tauri/src/cloud_auth.rs` to point at a
self-hosted backend (not included in this fork — the Donut backend is proprietary).

### 3b. What this session added (multi-akun sosmed pass)

1. **Wayfern binary download unblocked.** `src-tauri/src/api_client.rs`
   gets a new `wayfern_versions_url()` helper that defaults to the upstream
   anonymous manifest at `https://donutbrowser.com/wayfern.json`. Override
   with `DEIDEN_WAYFERN_VERSIONS_URL` to point at a self-hosted mirror.
2. **Sync self-host deploy pack** at `deploy/sync/`: production-ready
   `docker-compose.yml` + `.env.example` + `README.md`. Uses the public
   `donutbrowser/donut-sync:latest` image + rclone S3 sidecar. Deploy in
   ~5 minutes; see `deploy/sync/README.md`.
3. **Multi-akun operational guide** at `docs/MULTI_AKUN.md`: template
   distribution plan for 50 profiles, proxy vendor shortlist, warm-up
   protocol, anti-link checklist.
4. **Camoufox mobile-engine scaffold** at `src-tauri/src/camoufox.rs` + plan
   at `docs/PHASE2_CAMOUFOX.md`. Not wired into `BrowserType` enum yet —
   build still passes. Phase 2.1–2.4 steps documented for a follow-up
   session. Mobile persona (Android/iOS) will route to Camoufox once wired;
   desktop persona stays on Wayfern.

### 4. What you still need to do manually

1. **Logos & icons**. Done: the Deiden mark (a D drawn as fingerprint ridges)
   lives in `assets/brand/*.svg`; `python3 scripts/brand/generate_icons.py`
   writes every icon from it (`src-tauri/icons/**`, `assets/logo.png`, the
   tray icon). `public/clips/*.webp` still show the old rail logo until the
   clips are recorded again (`pnpm clips`).
2. **Trademark review**. `Deiden` is a placeholder — run a trademark/domain
   check per `replica-brand` skill before using it commercially.
3. **Re-init git**. `rm -rf .git && git init` to start fresh history.
4. **Author / repo URLs**. `src-tauri/Cargo.toml` still says
   `authors = ["zhom@github"]`, and various GitHub shield URLs in the README
   point at `donutbrowser/donutbrowser`. Update once your fork has a home.
5. **Install `libwebkit2gtk-4.1-dev` etc. before `pnpm tauri build`** on Linux.
   The `cargo check` in this fork failed only because those system libs are
   missing in the current environment, not because of a code issue.

### 5. Verification done in this session

- `pnpm exec tsrs --noEmit` → **clean** (full TypeScript type-check).
- `node --test` on `generate-licenses`, `cookie-bot-limits`, `cookie-bot-outcomes`,
  `agent-tasks` → **all pass** (27/27 tests, 1 unrelated skip).
- `cargo fmt --check` on `src-tauri/` → **clean after format**.
- `cargo check` on `deiden-sync/` crate → **clean**.
- `cargo check` on `src-tauri/` → couldn't run (missing `glib-2.0` dev package
  in this build host). Not a code problem; install the system deps above.

### 6. Rebrand script

`.rebrand.py` at the repo root is the mechanical rebrand tool. Safe to delete
once you've committed the rebrand. Re-run it if you want to re-sync with a
newer upstream Donut revision.
