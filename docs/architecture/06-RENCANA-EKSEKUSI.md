# Rencana Eksekusi Bertahap (v2): Tahap 1 Script Builder + MCP & Engine Fury

**Status:** v2 disetujui 2026-12-08; sedang dikerjakan. Lihat **Progres** di bawah.
**Tanggal:** 2026-12-07 · **Menggantikan:** v1 (langkah 1.1–1.16 / 2.0–2.8, isinya diserap ke fase di bawah)
**Acuan:** [00-OVERVIEW](00-OVERVIEW.md) · [Engine Fury](07-ENGINE-FURY.md) · [Tahap 1](01-TAHAP-1-SCRIPT-BUILDER-MCP.md) · [Tahap 2](02-TAHAP-2-CROSS-OS-FINGERPRINT-POOL.md) · [PHASE2_CAMOUFOX](../PHASE2_CAMOUFOX.md) (usang)

> **Perubahan engine (2026-12-08, keputusan user):** Wayfern dan Camoufox diganti oleh **Fury** (Chromium 155, patch BSD-3/AGPL) sebagai satu-satunya engine, dengan `fingerprintjs` sebagai alat QA fingerprint. Fase 6 lama (Camoufox) diganti Fase 6 Fury. Rincian di [07-ENGINE-FURY](07-ENGINE-FURY.md).

## Progres (per 2026-12-09)

| Fase | Status | Catatan |
|---|---|---|
| 0 Fondasi | Selesai | Test lama diperbaiki, CI hijau, paket Linux memakai nama Deiden |
| 1 MCP lokal | Selesai | Endpoint `/mcp`, biner `deiden-mcp`, installer klien |
| 2 Inti script engine | Selesai | |
| 3 Driver CDP + secret | Selesai | `McpToolDriver`, `profile_secrets`, template/redactor |
| 4 Toolset MCP `scripts` | Selesai | Skenario "selesai jika" belum diuji di profil nyata |
| 5 Perluasan | Selesai | 5.1 kontrol alur + sub-flow, 5.2 batch, 5.3 rekaman → skrip, 5.4 recipe lokal |
| 6 Fury | Sebagian | 6.0–6.7 selesai; 6.8a–c2 selesai (profil lama dimigrasi, modul dan setelan Wayfern/Camoufox dihapus, Fury satu-satunya engine); 6.8c-3 (harness e2e ke Fury, token cloud, nama `wayfern_cdp`) berikutnya; 6.6 test e2e Fury belum pernah jalan di Windows/macOS; 6.9 Linux ditunda (K1) |
| 7 Editor XYFlow | Selesai | 7.1 kanvas, 7.2 editor, 7.3 debug console + Record + secrets |
| 8 Agent lokal | Sebagian | 8.1–8.4 selesai (model OpenAI-kompatibel, mesin lokal, penyimpanan lokal + cron); 8.5 uji model nyata belum | Mesin agent sendiri (OpenAI-kompatibel/lokal dulu, Anthropic menyusul) supaya agent tasks jalan di Fury; lihat [08-AGENT-LOKAL](08-AGENT-LOKAL.md) |

**Belum siap rilis:**
- E2E native (`e2e:ui`, `e2e:integrations`, `e2e:browser`) belum dijalankan untuk Fase 5–7; kontainer pengembangan tidak punya desktop/WebDriver.
- Fury baru diuji sekali di Windows lewat app (launch + persona OK, layar masih bocor ukuran host, B24). Suite e2e native masih memakai fixture Wayfern sampai 6.8c-3.

v2 ini lahir dari review ulang kode. Ternyata ada beberapa asumsi di blueprint Tahap 1–2 yang tidak cocok dengan kode sebenarnya. Asumsi-asumsi itu dicatat di **Register Bug & Risiko**. Fase-fasenya disusun ulang supaya pemblokir besar dikerjakan lebih dulu.

---

## Register Bug & Risiko

Status: **Terkonfirmasi** = sudah dicek di kode atau sumber resmi. **Dugaan kuat** = ada bukti, tapi masih perlu satu verifikasi lagi. **Terbuka** = butuh keputusan user.

| ID | Temuan | Status | Bukti | Ditangani di |
|---|---|---|---|---|
| B1 | **Tidak ada transport MCP lokal.** Mesin MCP (`mcp_server.rs`) hanya dilayani lewat bridge cloud (`mcp_remote.rs` → cloud Deiden, yang URL-nya placeholder `api.deiden.example`). Akibatnya Claude, Cursor, dan client lain tidak bisa terhubung sama sekali. Seluruh tujuan Tahap 1 bergantung pada ini, tapi blueprint tidak menyebutnya. | Dugaan kuat | AGENTS.md: *"mcp_server.rs: MCP tool engine, served over the remote bridge"* dan *"mcp_integrations.rs: remote endpoint with bearer"*. Di file yang sudah dicek, `handle_message_with` tidak dipanggil dari tempat lain. | Fase 1 |
| B2 | **Key `CAMOU_CONFIG` salah format.** `CamoufoxConfig` memakai `serde(rename_all="camelCase")` sehingga menghasilkan `navigatorUserAgent`. Camoufox membaca `navigator.userAgent`, `screen.width`, `webGl:vendor`, `geolocation:latitude`. Akibatnya fingerprint diabaikan. | Terkonfirmasi | `browser/settings/properties.json` di repo Camoufox | **Gugur** (Camoufox diganti Fury) |
| B3 | **Field yang tidak dikenal atau sudah dihapus Camoufox:** `navigator.vendor`, `navigator.deviceMemory` (tidak pernah ada); `navigator.languages`, `battery:*`, `webrtc:localipv4/6` (dihapus di 156.0.1-beta.32). Pengganti yang benar: `locale:all` / `headers.Accept-Language`, `webrtc:ipv4/ipv6`. | Terkonfirmasi | properties.json | **Gugur** (Camoufox diganti Fury) |
| B4 | **Persona mobile tidak bisa koheren di Camoufox.** README Camoufox: *"Camoufox presents Firefox identities only"* dan spoof touchscreen = *"a touchscreen laptop, not a phone"*. Preset Pixel 8 (UA Chrome) pasti mismatch. iOS mustahil koheren karena semua browser iOS memakai WebKit. | Terkonfirmasi | README Camoufox | **Gugur**: Fury juga tanpa persona mobile, jadi mobile pindah ke fase device Android asli (B19) |
| B5 | **Asumsi Marionette mungkin salah.** Camoufox dibuat untuk Playwright (protokol Juggler). Belum pasti Marionette aktif di build Camoufox. Alternatif modern: WebDriver BiDi (bawaan Firefox). | Dugaan kuat | Desain Camoufox berbasis Playwright | **Gugur** (Camoufox diganti Fury) |
| B6 | **Batas panjang env var Windows** (32.767 karakter). `CAMOU_CONFIG` dengan daftar font + parameter WebGL bisa melewatinya. Perlu dicek apakah Camoufox menerima pecahan `CAMOU_CONFIG_1..N`. | Dugaan | Batas OS Windows | **Gugur** (Camoufox diganti Fury) |
| B7 | **Recorder membuang input password.** `recorder.rs::typing_step()` mengembalikan `None` kalau `is_password`. | Terkonfirmasi | `recorder.rs:122` | Fase 5.3 |
| B8 | **Recipes hanya cloud.** `recipes.rs` adalah HTTP client ke `CLOUD_API_URL`, jadi CRUD maupun run gagal. | Terkonfirmasi | `recipes.rs:86–292` | Fase 5.4 |
| B9 | **Repo GitHub `ChocoPie02/Deiden-Browser` masih kosong.** `.git` lokal masih menunjuk ke upstream `donutbrowser/donutbrowser` dan berupa clone *shallow*. Push dari clone shallow ke remote baru biasanya ditolak. | Terkonfirmasi | `.git/config`, `.git/shallow` | Fase 0.1 |
| B10 | **File sensitif di folder repo.** `docs/session-local-<hash>.json` (1,3 MB, isi belum dicek) dan `build log windows.txt` tidak boleh ikut ter-push sebelum diperiksa. Ada juga file 0 byte `donut-browser-daemon` di root. | Perlu dicek | Listing folder | Fase 0.1 |
| B11 | **Build Windows belum terverifikasi** setelah fix `downloader.rs:323`. Log di repo masih log gagal yang lama (libclang). | Terkonfirmasi | `build log windows.txt` | Fase 0.3 |
| B12 | **Syncthing di 2 device.** Kalau `.git`, `src-tauri/target/`, dan `node_modules/` ikut disinkron, `.git` bisa korup bila kedua device commit bersamaan, dan sync bisa sangat berat. | Risiko | Info dari user | Fase 0.2 |
| B13 | **Teks yang diketik bisa bocor.** Handler MCP `type_text` / `run_actions` mungkin menyertakan teks yang diketik di hasil atau log. Ini harus dicek sebelum secret dialirkan lewat tools itu. | Dugaan | Hasil `run_actions` memuat teks hasil setiap step | Fase 3.3 |
| B14 | **AGENTS.md masih milik upstream.** Isinya menyapa maintainer upstream dan memuat aturan PR upstream (melarang trailer AI, aturan git ketat). Perlu disesuaikan untuk fork ini. | Terkonfirmasi | AGENTS.md | Fase 0.4 |
| B15–B23 | **Engine Fury:** Linux bukan target, proyek muda, 31 CDP `Wayfern.*` tanpa padanan, CDP mati secara default, tanpa persona mobile/Firefox, build Windows unsigned, skema persona belum terdokumentasi, migrasi profil lama. Rincian di [07-ENGINE-FURY](07-ENGINE-FURY.md) §4 | Terkonfirmasi. K1–K3 **diputuskan** 2026-12-08 (07 §5) | README Fury, grep repo | Fase 6 |

---

## Aturan "selesai" yang berlaku di setiap langkah

- `cd src-tauri && cargo fmt --check` dan `cargo clippy` bersih untuk file yang disentuh
- `cargo test --lib <modul>` hijau
- `pnpm exec tsrs --noEmit` bersih kalau ada perubahan TS
- Ada Tauri command baru → `e2e/coverage-map.mjs` diperbarui
- Ada MCP tool baru → tool itu masuk tepat satu toolset di `mcp_toolsets.rs`, dan kalau mengubah data, ikut didaftarkan di `team_roles.rs`
- Ada string UI baru → key-nya ada di semua `src/i18n/locales/*.json`
- Fitur lama tidak rusak: launch engine aktif (Wayfern sampai Fase 6.8, setelah itu Fury), tools MCP `core`, sync
- Satu PR per langkah (atau per beberapa langkah kecil), dan HANDOFF.md §5 diperbarui

---

## Fase 0: Fondasi repo & build (wajib paling awal)

**0.1 Pindahkan kode ke GitHub dengan bersih** (B9, B10)
- Periksa `docs/session-local-*.json` dan `build log windows.txt`, lalu hapus dari repo atau masukkan ke `.gitignore`. Hapus juga file 0 byte `donut-browser-daemon`.
- **Keputusan user:** (a) history baru: `git init` + satu commit awal, sesuai saran BRAND_NOTES, **atau** (b) pertahankan history upstream (`git fetch --unshallow` dulu, baru push).
- Remote `origin` diarahkan ke `ChocoPie02/Deiden-Browser`, sementara upstream disimpan sebagai remote `upstream` untuk sync ke depannya. Repo sebaiknya **private**.
- Kewajiban AGPL tetap dijaga: LICENSE asli dan atribusi ke Donut Browser tetap ada.
- **Selesai jika:** repo GitHub berisi kode, tanpa file sensitif, dan `git clone` dari container berhasil.

**0.2 Syncthing aman** (B12)
- Tambah `.stignore` yang mengecualikan `src-tauri/target`, `deiden-sync/target`, `node_modules`, `dist`.
- Aturan kerja: commit dan pull hanya dari satu device dalam satu waktu. Alternatifnya, `.git` dikecualikan dan tiap device memakai clone sendiri.
- **Selesai jika:** ukuran sync turun dan tidak ada file `.sync-conflict` di `.git`.

**0.3 Verifikasi build Windows** (B11)
- Jalankan `pnpm tauri build` di Windows, lalu `cd src-tauri && cargo test --lib`.
- **Selesai jika:** installer `Deiden_0.37.0_x64-setup.exe` jadi, app terbuka, Wayfern ter-download, dan satu profil bisa launch.

**0.4 CI minimal + AGENTS.md versi fork** (B14)
- Workflow GitHub Actions di Linux: `cargo fmt --check`, `cargo clippy`, `cargo test --lib`, `pnpm lint:js`, `tsrs --noEmit`. Workflow upstream yang butuh secret Donut dimatikan.
- AGENTS.md disesuaikan untuk fork: siapa user-nya, aturan commit, dan bagian kebijakan PR upstream dihapus.
- **Selesai jika:** CI hijau di `main`.

---

## Fase 1: Transport MCP lokal (pemblokir Tahap 1) (B1)

**1.1 Konfirmasi** dengan membaca `mcp_remote.rs` dan `api_server.rs`: bagaimana bridge memanggil `McpServer::handle_message_with` (header sesi, toolsets, ukuran body).

**1.2 Endpoint MCP lokal (Streamable HTTP)**
- `POST/GET/DELETE http://127.0.0.1:<port>/mcp` di server axum lokal yang sudah ada (`api_server.rs`) atau di modul baru `mcp_local.rs`.
- Bind **hanya ke loopback**, wajib bearer token (dibuat sekali, disimpan seperti token API lokal), header `Mcp-Session-Id`, dan `?toolsets=` diteruskan.
- Pastikan `CLOUD_AUTH.can_use_browser_automation()` bernilai true (unlock sudah ada), supaya pesan "plan tanpa automasi" tidak ikut terkirim.

**1.3 Shim stdio (opsional)**: binary kecil `src-tauri/src/bin/deiden-mcp.rs` yang meneruskan stdio ke HTTP lokal, untuk client yang hanya mendukung stdio.

**1.4 Installer client**: `mcp_integrations.rs` menulis URL lokal + token ke konfigurasi Claude, Cursor, dan client lain. UI menampilkan perintah `claude mcp add --transport http deiden http://127.0.0.1:<port>/mcp --header "Authorization: Bearer …"`.

- **File:** `api_server.rs` atau `mcp_local.rs` (baru), `mcp_integrations.rs`, `settings_manager.rs` (token/port), `lib.rs`, `e2e/coverage-map.mjs`, i18n.
- **Selesai jika:**
  - dari Claude Code, `tools/list` tampil
  - `list_profiles` → `run_profile` → `navigate` → `screenshot` berhasil di profil Wayfern
  - request tanpa token ditolak 401
  - port tidak bisa diakses dari IP LAN

---

## Fase 2: Inti Script Engine (Rust murni, tanpa browser)

**2.1 Model + store:** `script_builder/{mod,model,store}.rs`
- `ScriptGraph`, `ScriptNode`, `ScriptEdge`, `ExecutionDefaults`, `TargetSpec`
- `NodeKind` awal: `Start`, `Navigate`, `Click`, `Type`, `WaitFor`, `Sleep`
- disimpan di `<data_dir>/scripts/<id>.json` dengan atomic write
- `schema_version = 1`

**2.2 Validator:** `script_builder/validator.rs`
- tepat 1 `Start`
- setiap edge menunjuk node yang ada
- node tak terjangkau → warning
- handle sesuai kind
- field wajib terisi
- cycle ditolak sampai node `Loop` ada di Fase 5

**2.3 Trait `AutomationDriver` + `MockDriver`:** `script_builder/driver.rs` (crate `async-trait` sudah ada)

**2.4 Executor + `RunTrace`:** `script_builder/executor.rs`
- mengikuti edge `next`/`error`
- `continue_on_error`, timeout per node, `max_steps` 2000, cancel token

- **Selesai jika:** test unit dengan `MockDriver` mencakup serde round-trip, setiap aturan validator, urutan panggilan, jalur error, cancel, dan `max_steps`. Semuanya jalan di CI Linux tanpa GTK/browser.

---

## Fase 3: Driver CDP + Secret (Wayfern sekarang, Fury setelah 6.4)

**3.1 `McpToolDriver`** (perubahan desain dari blueprint). Driver ini **memakai ulang mesin tool MCP yang sudah ada**, bukan merangkai `cdp_target` dari nol. Kode sudah punya `navigate`, `click_locator`, `type_locator`, `wait_for`, `press_key`, `scroll`, `screenshot`, `evaluate_javascript` lengkap dengan humanisasi, penanganan dialog, rate limiter, serta pause/take-over dari `agent_console`.
- Tambah `pub(crate) async fn call_tool_internal(tool, args)` di `McpServer`, memakai caller tanpa sesi.
- Mapping `NodeKind` → tool + argumen.
- **Untung:** perilaku identik dengan yang dipakai AI hari ini, kodenya jauh lebih sedikit, dan begitu tools MCP jalan di Fury, executor otomatis ikut jalan tanpa perubahan.

**3.2 Penyimpanan secret per profil:** modul baru `profile_secrets.rs` yang memakai `vault::seal/open` (polanya sama dengan `profile_totp.rs`). Ada Tauri command untuk set/list nama/hapus. Nilai secret **tidak pernah** dikembalikan ke MCP.

**3.3 Template + redaksi:** `script_builder/{template,redactor}.rs`
- `{{profile.*}}`, `{{vars.*}}`, `{{secrets.*}}`, `{{totp.<label>}}` (lewat `profile_totp::codes()`)
- `RunRedactor` menyaring `RunTrace`, pesan error, **dan hasil tool MCP** (B13)
- Cek handler `type_text`/`type_locator` dan `run_actions`, apakah teks ketikan masuk ke log atau hasil. Kalau iya, ditutup.

- **Selesai jika:**
  - graph `Start→Navigate→WaitFor→Click→Type({{secrets.pw}})→Sleep` jalan di profil Wayfern nyata di Windows, dengan ketikan humanized
  - test membuktikan nilai secret dan kode TOTP tidak muncul di trace, log, maupun output

---

## Fase 4: MCP toolset `"scripts"` (MVP AI scripting)

**4.1 Tauri commands:** `list_scripts`, `get_script`, `save_script`, `delete_script`, `validate_script`, `debug_run_script` → `lib.rs` + `coverage-map.mjs`

**4.2 Tools MCP** di file baru `mcp_server_script_tools.rs` (supaya `mcp_server.rs` yang 676 KB tidak membengkak):
- `list_scripts`, `get_script`, `get_script_schema`, `create_script`, `update_script`, `delete_script`, `validate_script`
- `debug_run_script` (`breakpoint_node_id`, `step_limit`), dihitung sebagai *automation tool* oleh rate limiter dan console
- `inspect_page_locators` (memakai ulang `INTERACTIVE_ELEMENTS_JS`)

**4.3 Registrasi:** `mcp_toolsets.rs` (toolset `scripts`), `team_roles.rs`

- **Selesai jika:** dari Claude Code lewat MCP lokal (Fase 1) skenario ini berhasil di 1 profil nyata, 100% offline: `get_script_schema` → `create_script` → `validate_script` → `debug_run_script` gagal → baca trace → `update_script` → hijau.

---

## Fase 5: Perluasan Script Builder

**5.1 Node lanjutan** (3 PR):
- (a) `IfElse`, `Loop` (count/forEach/while dengan batas), `TryCatch`
- (b) `SetVar`, `Extract`, `PressKey`, `Scroll`, `Screenshot`, `Hold`, `TotpCode`
- (c) `SubFlow` dengan kedalaman maksimum 8

**5.2 Batch runner:** `script_builder/batch.rs` + `run_script_batch` / `get_script_batch_status` (concurrency, stagger acak, dataset CSV/JSON, abort)

**5.3 Recorder → ScriptGraph** (B7): input password dikonversi menjadi `Type("{{secrets.password}}")`

**5.4 Lepas recipes dari cloud** (B8): recipe lama dimigrasikan ke ScriptGraph, dan panggilan `CLOUD_API_URL` di `recipes.rs` dihapus

- **Selesai jika:**
  - acceptance Tahap 1 terpenuhi: graph dengan `IfElse` + `Loop` + secret + TOTP jalan di 2 profil
  - batch 5 profil dengan concurrency 2 jalan dan bisa di-abort
  - tidak ada request ke `api.deiden.example` dari fitur scripts atau recipes

---

## Fase 6: Engine Fury, menggantikan Wayfern & Camoufox (paralel setelah Fase 0)

Rencana lengkap, tabel perubahan, register B15–B23, dan keputusan K1–K3 ada di [07-ENGINE-FURY](07-ENGINE-FURY.md). Ringkasannya:

- **6.0** Spike di Windows: launch Fury core + persona + proxy `deiden-proxy` + CDP; uji tools MCP `core`, detect-suite Fury, `fingerprintjs`, browserleaks; baca skema persona; coba profil Wayfern lama
- **6.1** Vendoring patch + `shared/` (atribusi, `NOTICE`), pin versi + SHA-256, mirror binary di rilis Deiden
- **6.2** Model `FuryPersona` + validator, field profil `persona`
- **6.3** `chromium_common.rs` dari bagian generik `wayfern_manager.rs`
- **6.4** `BrowserType::Fury` + `fury_manager.rs` (launch/stop/status, persona file, CDP, proxy, timezone dari `fingerprint_consistency.rs`)
- **6.5** Gate fitur per engine + padanan CDP standar untuk download, persepsi/locator, recorder/synchronizer, agent tasks (K3)
- **6.6** Harness QA: `fingerprintjs` v5 lokal + detect-suite Fury di `e2e:browser` (`visitorId` stabil per profil, berbeda antar profil, cocok dengan persona dan proxy)
- **6.7** UI pemilih persona + i18n; profil baru selalu Fury
- **6.8** Migrasi profil lama, lalu hapus kode Wayfern (terms, token, downloader) dan Camoufox (K2). 6.8c-2: `wayfern_config` diganti `launch_args` + `launch_options` (blok gambar, blok WebGL, restore sesi, seed acak per launch) yang dijalankan Fury; persona dan seed baru lewat bulk edit/`update_profile_fingerprint`. WebRTC selalu `disable_non_proxied_udp` dari Fury, jadi `webrtc_mode` dihapus.
- **6.9** Linux sesuai K1 (tidak didukung dulu sampai Windows stabil)

Persona mobile (B4) dipindah ke fase terpisah memakai device Android asli.

- **Selesai jika:**
  - semua profil baru memakai Fury
  - tools MCP `core` dan script Fase 3–5 jalan di Fury
  - harness 6.6 hijau
  - tidak ada lagi pemanggilan `Wayfern.*` atau unduhan Wayfern/Camoufox

---

## Fase 7: Editor visual XYFlow (paling akhir)

- **7.1** Canvas read-only untuk menampilkan script buatan AI. Dependensi: `@xyflow/react` di `package.json`, plus `src/components/script-builder/`.
- **7.2** Editing: palette, inspector, autocomplete token, validasi live
- **7.3** Debug console (edge aktif dianimasikan), tombol Record, editor secret per profil di Profile Inspector
- **Selesai jika:** checklist §8 dokumen Tahap 1 tercentang semua.

---

## Urutan & ketergantungan

```mermaid
flowchart LR
  F0[Fase 0 Repo+Build] --> F1[Fase 1 MCP lokal]
  F0 --> F2[Fase 2 Inti engine]
  F1 --> F3[Fase 3 Driver+Secret]
  F2 --> F3 --> F4[Fase 4 MCP scripts] --> F5[Fase 5 Perluasan] --> F7[Fase 7 Editor XYFlow]
  F0 --> F6[Fase 6 Engine Fury]
  F6 -.6.5 butuh.-> F3
```

**Cara kerja yang diusulkan:** semua pekerjaan dilakukan di repo GitHub. Satu branch dan satu PR per langkah, dengan test Rust dijalankan di CI/container Linux. Test manual yang butuh app (0.3, 3.1, 4, 6.4) dijalankan di Windows kamu setelah `git pull`.
