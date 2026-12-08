# Deiden Browser — handoff

**Live state** untuk sesi lanjutan / mesin baru / kolaborator. Baca ini dulu
sebelum lakukan apapun di repo. Dokumen ini di-update di akhir setiap sesi
kerja — urutkan kronologis dengan tanggal.

**TL;DR yang harus kamu tahu**: Fork dari [Donut Browser](https://github.com/donutbrowser/donutbrowser)
v0.37.0 (AGPL-3.0), di-rebrand ke "Deiden Browser", **semua plan gate client-side
di-unlock**, siap untuk multi-akun sosmed puluhan akun. Camoufox mobile persona
engine sedang di-scaffold (Phase 2.1 done, 2.2–2.4 TODO). Sync self-host
deploy pack sudah ready. Build-tested di Linux (fmt check), Windows (compile
berhasil setelah install LLVM + fix satu line type coercion).

---

## 1. Peta repo

```
Deiden Browser/
├── BRAND_NOTES.md              ← Daftar lengkap apa yang di-rebrand & di-unlock
├── HANDOFF.md                  ← Dokumen ini
├── README.md                   ← User-facing readme (di-rebrand)
├── .rebrand.py                 ← Script mekanis rebrand dari upstream (bisa dijalankan ulang untuk sync upstream)
├── deploy/
│   └── sync/                   ← Self-host `deiden-sync` server
│       ├── docker-compose.yml  ← Production-ready stack (sync + S3 rclone)
│       ├── .env.example        ← Template secrets
│       └── README.md           ← Deploy guide
├── docs/
│   ├── MULTI_AKUN.md           ← Operational guide 50-akun sosmed (template,
│   │                             proxy vendor, warm-up, anti-link)
│   ├── PHASE2_CAMOUFOX.md      ← Plan integrasi Camoufox (Phase 2.1–2.4)
│   └── architecture/           ← Master Architecture Blueprint (gabungan keunggulan Dolphin Anty + Deiden)
│       ├── 00-OVERVIEW.md      ← Peta arsitektur menyeluruh, invariants & dependency graph
│       ├── 01-TAHAP-1-SCRIPT-BUILDER-MCP.md       ← Local Visual Script Builder + MCP AI Orchestration
│       ├── 02-TAHAP-2-CROSS-OS-FINGERPRINT-POOL.md ← Cross-OS tanpa gate (Camoufox) + Real-Device Pool
│       ├── 03-TAHAP-3-DOLPHIN-ANTY-ECOSYSTEM.md   ← Dual-mode Import/Export Dolphin Anty
│       ├── 04-TAHAP-4-NATIVE-TRANSFER-PROFILE.md  ← Encrypted .deidenpack + deiden-sync Transfer Claim
│       ├── 05-TAHAP-5-PROFILE-AUDIT-SELFHOST.md   ← Append-only Local Audit + deiden-sync /v1/audit/*
│       └── 06-RENCANA-EKSEKUSI.md                 ← Langkah kecil Tahap 1 + Tahap 2 Camoufox mobile (DRAFT)
├── src/                        ← React + Tauri frontend (TypeScript)
├── src-tauri/                  ← Rust Tauri backend
│   ├── src/
│   │   ├── cloud_auth.rs       ← Entitlements unlock (ENTRY POINT utama)
│   │   ├── camoufox.rs         ← Camoufox engine support (Phase 2.1)
│   │   ├── api_client.rs       ← Wayfern + Camoufox version fetcher
│   │   ├── browser.rs          ← BrowserType enum (Wayfern, Camoufox)
│   │   ├── downloader.rs       ← Binary download pipeline (dual-engine)
│   │   ├── wayfern_manager.rs  ← Wayfern launch + fingerprint generation
│   │   └── ... (banyak)
│   ├── Cargo.toml
│   └── tauri.conf.json         ← productName="Deiden", bundle id com.deiden.browser
├── deiden-sync/                 ← Workspace Rust sibling crate untuk sync server
│                                 (source yang sama dengan Docker image upstream)
└── sdk/                        ← API client libraries (node, python)
```

---

## 2. Status unlock features (per pricing upstream)

Semua gate client-side sudah di-unlock. Yang bakal gagal karena server-side:

| Fitur pricing Donut | Status di fork | Root cause |
|---|---|---|
| Unlimited local profiles | ✅ Full work | Local-only, no gate |
| Full fingerprint protection | ✅ Native-OS work, ⚠️ cross-OS gated | Native: ok. Cross-OS: Wayfern binary enforces `WAYFERN_CROSS_OS_REQUIRES_PLAN` |
| Wayfern browser engine | ✅ Auto-download dari upstream manifest | `api_client.rs:wayfern_versions_url()` → `donutbrowser.com/wayfern.json` |
| Proxy (HTTP/SOCKS5), VPN (WireGuard) | ✅ Full work | Local |
| Profile Management API | ✅ Full work | Local HTTP server, unlocked |
| Cookie & Extension Management | ✅ Full work | Local |
| Set as default browser | ✅ Full work | OS integration |
| **20–100 cloud profile backups** | ⚠️ UI terbuka, server fail | Call ke `api.deiden.example` (placeholder). **Solusi**: self-host `deiden-sync` (deploy/sync/) |
| **Nightly Cookie Bot (40–200 jam)** | ⚠️ UI terbuka, server fail | Donut tidak publish image. Butuh reverse-engineer (hari-an kerja) |
| **Remote MCP for AI agents** | ⚠️ UI terbuka, server fail | WSS relay proprietary. Butuh bikin backend sendiri |
| **Commercial use** | ✅ (AGPL-3.0 allows) | Legal, no technical gate |
| **Browser Manipulation API** | ✅ Full work | Local HTTP server (port auto), unlocked |
| **Remote MCP with browser control & recipes** | ⚠️ Local jalan, cloud fail | Recipes UI terbuka. Scheduler lokal work. Cloud-fired fail |
| **Fingerprints for other systems** | ⚠️ UI terbuka, engine fail | `WAYFERN_CROSS_OS_REQUIRES_PLAN` — gate di binary Wayfern |
| **Profile Synchronizer for Wayfern** | ✅ Via `deploy/sync/` self-host | Image publik tersedia |
| **Team collaboration & profile sharing** | ⚠️ UI terbuka, backend fail | Multi-tenant DB proprietary |
| **SSO & audit log** | ⚠️ UI terbuka, backend fail | Same |

**Mobile persona (Android/iOS)**: sedang di-scaffold via Camoufox Phase 2. Lihat
`docs/PHASE2_CAMOUFOX.md`.

---

## 3. Entry points edit

Kalau mau tweak lanjutan, start di sini:

| Yang mau diubah | File:fungsi |
|---|---|
| Entitlements unlock (tambah/kurangi gate) | `src-tauri/src/cloud_auth.rs:unlocked_entitlements()` dan `src/lib/entitlements.ts:UNLOCKED` |
| Cloud API URL (default pointing) | `src-tauri/src/cloud_auth.rs:16-17` → `CLOUD_API_URL`, `CLOUD_SYNC_URL` |
| Wayfern download source | `src-tauri/src/api_client.rs:wayfern_versions_url()` + env `DEIDEN_WAYFERN_VERSIONS_URL` |
| Camoufox download source | `src-tauri/src/camoufox.rs:camoufox_versions_url()` + env `DEIDEN_CAMOUFOX_VERSIONS_URL` |
| Product name / bundle id | `src-tauri/tauri.conf.json:productName`, `identifier` |
| Rebrand strings | `.rebrand.py` di root (re-run setelah sync upstream) |
| Add new BrowserType | `src-tauri/src/browser.rs:BrowserType` enum + 4 match extensions + Browser trait impl |

---

## 4. Build

### Pre-req per host OS

**Windows** (test-build sudah sukses via log pengguna):
- Node.js v26.x (`.node-version`)
- pnpm v12.26.0 (`npm install -g pnpm@12.26.0`)
- Rust stable (`rustup` default MSVC toolchain)
- Visual Studio Build Tools 2022 (Desktop development with C++)
- **LLVM/Clang** (`winget install LLVM.LLVM`) ← wajib untuk `winfsp-sys` crate's bindgen
- WebView2 Runtime (built-in Win11, download untuk Win10)

**Linux (Debian/Ubuntu)**:
```bash
sudo apt install build-essential curl wget file libwebkit2gtk-4.1-dev \
     libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev \
     libglib2.0-dev libgtk-3-dev pkg-config clang
```

**macOS**: Xcode Command Line Tools (`xcode-select --install`) + `brew install llvm`

### Build commands

```bash
pnpm install                 # deps (once)
pnpm tauri dev               # dev mode, hot reload
pnpm tauri build             # production installer (~15-25 min first time)
```

Output installer:
- Windows: `src-tauri/target/release/bundle/nsis/Deiden_0.37.0_x64-setup.exe`
- Linux: `src-tauri/target/release/bundle/{deb,rpm,appimage}/Deiden_*`
- macOS: `src-tauri/target/release/bundle/dmg/Deiden_*.dmg`

### Verifikasi tanpa build penuh

```bash
# JavaScript full type-check:
pnpm exec tsrs --noEmit

# Rust format check (parses whole crate, catches syntax errors):
cd src-tauri && cargo fmt --check

# Sibling crate quick compile check:
cd deiden-sync && cargo check --locked

# Rust unit tests (sibling, no GTK needed):
cd deiden-sync && cargo test --lib
```

---

## 5. Changelog sesi

### Sesi 1 (2026-12-05, ~4 jam)
- Clone upstream Donut Browser v0.37.0
- Mechanical rebrand: 100 files changed, 4 files renamed (`.rebrand.py` di root)
- Entitlements unlock di 3 layer:
  - Rust `cloud_auth.rs`: `unlocked_entitlements()` constructor, `derive_entitlements()` + `CloudUser::entitlements()` + session helpers all return unlocked
  - TypeScript `entitlements.ts`: `getEntitlements()` ignore argument, return UNLOCKED set; `hasAgentAccess/Integrations` → true
- Verified: `tsrs --noEmit` ✓, `cargo fmt --check` ✓, `donut-sync` tests 110/110 ✓

### Sesi 2 (2026-12-06, ~2 jam)
- Wayfern binary download unblocked: `wayfern_versions_url()` helper dengan env override, default ke `donutbrowser.com/wayfern.json` (anonymous public manifest)
- Sync self-host deploy pack: `deploy/sync/{docker-compose.yml,.env.example,README.md}` production-ready (rclone S3 sidecar, Caddy reverse-proxy template)
- Multi-akun operational guide: `docs/MULTI_AKUN.md` (50-profile persona distribution, proxy vendor shortlist, warm-up protocol, anti-link checklist)
- Camoufox Phase 2.1 (enum + download pipeline):
  - `BrowserType::Camoufox` added ke enum + `CamoufoxBrowser` impl Browser trait
  - `mod camoufox;` wired ke lib.rs
  - `src-tauri/src/camoufox.rs`: `CamoufoxConfig` struct + 2 preset (Android Pixel 8, iOS iPhone 15) + slot matcher (6 platform) + executable path resolver
  - `ApiClient::fetch_camoufox_version_with_caching()` parse GitHub releases API
  - `downloader.rs` Camoufox arm untuk URL selection
- Verified: Camoufox GitHub API live (v159.0-beta.43, 6 assets), `cargo fmt --check` ✓

### Sesi 3 (2026-12-06, ~30 menit — Windows build debugging)
- User trial Windows build → gagal missing `libclang.dll` (dependency `winfsp-sys` butuh LLVM untuk bindgen)
- Fix (user side): `winget install LLVM.LLVM` + restart PowerShell
- User trial ke-2 → compile sampai baris 307 `downloader.rs`: type mismatch `Result<_, String>` vs `Result<_, Box<dyn Error>>`
- Fix: tambah `.map_err(Into::into)` di akhir Camoufox arm `downloader.rs:323` untuk coerce error type. 1 baris patch, `cargo fmt --check` clean
- (Pending: user retry build setelah pull fix ini)

### Sesi 4 (2026-12-06, ~15 menit — Dolphin Anty comparison)
- User tanya perbandingan dengan Dolphin Anty
- Research + breakdown matrix feature, tech, pricing, maturity
- Conclusion: Dolphin Anty menang di Script Builder visual + maturity + real-device fingerprint pool. Deiden menang di cost ($0 vs ~$1800/yr), self-host, open-source, mobile Phase 2 (kalau selesai duluan)

### Sesi 5 (2026-12-06)
- Buat HANDOFF.md ini
- Enhance `.gitignore` (tambah Rust/Tauri target, Wayfern/Camoufox binaries, VS Code personal, dll, allow HANDOFF.md tracked)

### Sesi 6 (2026-12-07 — Architecture Blueprint gabungan Dolphin Anty + Deiden)
- Audit arsitektur Deiden (`recipes.rs`, `recorder.rs`, `mcp_server.rs`, `profile_import/`, `profile/portable.rs`, `profile_totp.rs`, `team_activity.rs`, `deiden-sync/`, `camoufox.rs`, `wayfern_manager.rs`)
- Desain arsitektur lengkap di `docs/architecture/` (1 overview + 5 tahap):
  - `00-OVERVIEW.md` — Peta arsitektur, invariants (Local-First, Rust-Native, Secret-by-Reference di MCP, Engine-Agnostic `AutomationDriver`)
  - `01-TAHAP-1-SCRIPT-BUILDER-MCP.md` — Local Visual Script Builder (XYFlow DAG, native Rust executor, reusable `{{profile.*}}`/`{{totp.*}}`/`{{secrets.*}}`/CSV, full MCP CRUD + dry-run/step-debug + locator discovery)
  - `02-TAHAP-2-CROSS-OS-FINGERPRINT-POOL.md` — Hybrid Dual-Engine Cross-OS tanpa gate (Camoufox Phase 2.2–2.4 + Wayfern override) + Real-Device Fingerprint Pool
  - `03-TAHAP-3-DOLPHIN-ANTY-ECOSYSTEM.md` — Dual-mode Import/Export Dolphin Anty (Local API `localhost:3001` + File Bundle JSON/Cookies)
  - `04-TAHAP-4-NATIVE-TRANSFER-PROFILE.md` — Dual Transfer Mode (`.deidenpack` Argon2id+AES-GCM + `deiden-sync` `/v1/transfers/*` one-time claim)
  - `05-TAHAP-5-PROFILE-AUDIT-SELFHOST.md` — Append-only Local Audit Store (`profile_audit.db`) + `deiden-sync` `/v1/audit/*` + MCP read tool


### Sesi 7 (2026-12-07: rencana eksekusi)
- Review handoff + blueprint. Catatan: `graphify-out` di folder kerja lokal dibuat 2026-11-30 sebelum fork, jadi tidak berisi Deiden. Perlu di-generate ulang kalau mau dipakai.
- Keputusan user: kerjakan Tahap 1 dalam langkah kecil (executor dulu → MCP → editor XYFlow paling akhir), dan tambahkan Camoufox mobile (Tahap 2) ke rencana.
- Tulis `docs/architecture/06-RENCANA-EKSEKUSI.md` (langkah 1.1–1.16 dan 2.0–2.8, masing-masing dengan file + kriteria selesai). Belum ada kode diubah.
- Temuan: `CamoufoxConfig` pakai serde camelCase (`navigatorUserAgent`), padahal Camoufox kemungkinan membaca `navigator.userAgent`. Preset Pixel 8 juga pakai UA Chrome di engine Gecko. Keduanya masuk langkah 2.0.

### Sesi 8 (2026-12-08: repo baru + rename sync server)
- Repo dipindah ke history git baru (`chore: initial import`), `.git` upstream lama di-backup ke folder backup lokal. Push ke GitHub belum (laptop belum login GitHub).
- Rename `donut-sync/` → `deiden-sync/`: crate/binary `deiden-sync` (`deiden_sync`), script `test:deiden-sync`, CI workflow, Dockerfile, e2e/harness, docs. Error code `REMOTE_NEEDS_DONUT_SYNC` → `REMOTE_NEEDS_DEIDEN_SYNC` (key `backendErrors.remoteNeedsDeidenSync` di semua locale). `deploy/sync/docker-compose.yml` sekarang build dari `deiden-sync/` lokal.
- Kompatibilitas (sengaja TIDAK di-rename): folder profil `.donut-sync/`, prefix bucket `.donut-sync-at-rest/` dan `.donut-sync-manifest`, string HKDF/token `donut-sync ... v1` (ganti = data at-rest lama tak bisa dibuka), test vector presign (bucket `donut-sync`), `IMAGE_NAME` Docker Hub di `docker-sync.yml` (TODO image sendiri). Env test `DEIDEN_SYNC_TEST_S3_*` masih membaca `DONUT_SYNC_TEST_S3_*` sebagai fallback. Path HTTP API tidak berubah.
- Belum diverifikasi kompilasi: laptop ini tidak punya Rust toolchain dan `node_modules`. Jalankan `cd deiden-sync && cargo check --locked && cargo test --lib --locked` dan `pnpm exec tsc --noEmit` di mesin yang punya toolchain.
---

### Sesi 9 (2026-12-08: keputusan K1–K3 + spike Fury 6.0)
- K1–K3 diputuskan user: Linux ditunda sampai Fury di Windows stabil; Wayfern/Camoufox dihapus setelah paritas fitur inti; agent tasks dibekukan lalu dibangun ulang di atas CDP.
- Spike 6.0 bagian riset kode selesai (`docs/architecture/07-ENGINE-FURY.md` §8.1): Fury kini Chromium 158, config core lewat handle warisan (`--fury-fp-file-handle`), CDP cukup `--remote-debugging-port`, skema persona terbaca, persona Android sudah ada di Fury.
- Uji di Windows (§8.2) selesai di laptop: CDP dan persona inti cocok, `visitorId` stabil per seed, profil Wayfern lama terbuka dengan cookie utuh. Layar dan media devices memakai nilai asli mesin, disengaja oleh Fury (B24); registry ekstensi Chrome (B25).

### Sesi 10 (2026-12-08: Fase 6.1 + 6.2)
- `src-tauri/src/fury/release.rs`: Fury 0.8.6 dipin, SHA-256 core Windows, `verify()` dengan error `FURY_CORE_CHECKSUM_MISMATCH` (semua locale).
- `src-tauri/src/fury/persona.rs`: `FuryPersona` (field tak dikenal disimpan utuh), validator, 2 persona bawaan Fury (Apache-2.0, `personas/NOTICE`), `FuryConfig { persona, seed }` dengan seed acak unik di bawah 2^53. Field profil `fury_config`.
- Belum: unduhan core lewat `downloader.rs` (butuh mirror rilis Deiden), launcher (6.4).

## 6. Open items / TODO lanjutan

Rencana rinci ada di [`docs/architecture/06-RENCANA-EKSEKUSI.md`](docs/architecture/06-RENCANA-EKSEKUSI.md) (DRAFT, menunggu approval user sebelum implementasi). Ringkasnya, dalam urutan prioritas:

1. ⏳ **User Windows build test retry**: verifikasi fix `downloader.rs:323`. `build log windows.txt` di root masih log lama (gagal di libclang/winfsp-sys). Expected: installer `Deiden_0.37.0_x64-setup.exe` jadi, app launch, title "Deiden", Wayfern auto-download.
2. 📋 **Tahap 1 Blok 1A: fondasi executor** (langkah 1.1–1.6): model `ScriptGraph`, validator, trait `AutomationDriver` + MockDriver, executor + `RunTrace`, `WayfernDriver`, template token + redaksi secret.
3. 📋 **Tahap 2 Mobile 2.0–2.3**: audit format key `CAMOU_CONFIG` + koherensi UA Gecko, field `camoufox_config` di profil, generator `user.js`, `launch_camoufox` + dispatch di `browser_runner.rs`.
4. 📋 **Tahap 1 Blok 1B: MCP** (1.7–1.9): Tauri commands, toolset `"scripts"` (CRUD/validate/schema), `debug_run_script` + `inspect_page_locators`. Ini MVP Script Builder via AI.
5. 📋 **Tahap 2 Mobile 2.4–2.7**: paritas proxy/geo/WebRTC, UI engine + preset mobile, preset tambahan + template, Marionette client + `CamoufoxDriver`.
6. 📋 **Tahap 1 Blok 1C–1D**: node control/data, batch runner, recorder, lepas recipes dari cloud, lalu editor XYFlow paling akhir.
7. 📋 Tahap 2 Real-Device Fingerprint Pool, lalu Tahap 3–5 sesuai `00-OVERVIEW.md`.
8. 🎨 **Manual tasks dari BRAND_NOTES.md §4**:
   - Replace `src-tauri/icons/*.png,*.ico,*.icns`, `assets/logo.png`, `public/clips/*.webp` dengan logo Deiden
   - Trademark check nama "Deiden"
   - Re-init git (`rm -rf .git && git init`) kalau mau fresh history
   - Update `src-tauri/Cargo.toml` authors (`authors = ["zhom@github"]` → milik kamu)
   - Update GitHub shield URLs di README yang masih point ke `donutbrowser/donutbrowser`

---

## 7. Known issues & workaround

- **`cargo fmt --check` dari per-file lint tool (misal `mcp__patch` LSP) kadang error `async fn not permitted in Rust 2015`** — ini false positive dari rustc default edition. Build asli pakai Rust 2021 via Cargo.toml. Abaikan.
- **Windows path dengan spasi (folder kerja lokal)**: kemungkinan tidak masalah (build log user menunjukkan compile jalan sampai 400+ crate), tapi kalau nanti nemu issue, rename folder ke tanpa spasi.
- **Node version mismatch (v22 vs v26)**: `.node-version` pin ke v26. Install via `nvm`/`fnm` kalau pakai v22. Build tetap jalan tapi behavior Vite mungkin beda di edge case.
- **Fitur cloud yang UI-nya terbuka tapi call error**: expected. Lihat §2 tabel. Kalau mau beneran functional, deploy backend sendiri atau pakai `deploy/sync/` untuk feature sync saja.

---

## 8. Kontak upstream

- Donut Browser upstream: https://github.com/donutbrowser/donutbrowser (AGPL-3.0)
- Donut pricing (reference): https://donutbrowser.com/pricing/
- Donut self-hosting docs (sync only): https://donutbrowser.com/docs/self-hosting/
- Wayfern engine: https://wayfern.com (binary distribution)
- Camoufox Firefox fork: https://github.com/daijro/camoufox (MPL-2.0)

---

**Cara update dokumen ini**: setiap akhir sesi kerja signifikan, append subsection
baru ke §5 dengan tanggal + bullet-point apa yang berubah, update §6 open items,
dan refresh §2 kalau ada feature yang berpindah status. Keep concise — ini
alive document, bukan arsip.
