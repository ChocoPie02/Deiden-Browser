# Rencana Engine: Fury menggantikan Wayfern & Camoufox

**Status:** Arah dan K1–K3 sudah diputuskan user (2026-12-08). Spike 6.0 selesai (§8): riset kode dan uji di Windows. Belum ada kode engine yang diubah.
**Tanggal:** 2026-12-08 · **Acuan:** [00-OVERVIEW](00-OVERVIEW.md) · [06-RENCANA-EKSEKUSI](06-RENCANA-EKSEKUSI.md) (Fase 6) · [Tahap 2](02-TAHAP-2-CROSS-OS-FINGERPRINT-POOL.md)
**Sumber:** https://github.com/furyteamtop/fury-antidetect-browser · https://github.com/fingerprintjs/fingerprintjs

---

## 1. Keputusan

Keputusan user (2026-12-08): **Wayfern dan Camoufox diganti.**
- **Engine browser:** Fury core, yaitu Chromium 155 dengan patch C++ anti-fingerprint dari `furyteamtop/fury-antidetect-browser`. Deiden menjadi **satu engine Chromium**.
- **QA fingerprint:** `fingerprintjs` v5 (MIT), dipakai bersama detect-suite Fury untuk menguji bahwa setiap profil stabil dan saling berbeda.

Konsekuensinya:
- Satu protokol otomasi, yaitu CDP standar. Driver Camoufox (Marionette/BiDi/Juggler) tidak perlu lagi.
- Tidak ada binary tertutup, token, atau gate plan. Cross-OS desktop ditentukan oleh persona.
- Persona Firefox dan persona mobile **tidak ada** (lihat B4/B19).

## 2. Apa itu Fury

| Aspek | Fakta (per Des 2026) | Status |
|---|---|---|
| Bentuk | Fork Chromium (per 2026-12-07: **158.0.8127.89**, rilis 0.8.6) dengan ±48 patch C++ di `core/patches/`, plus `fury-agent` (Rust), app desktop Tauri, server tim, `tools/detect-suite` | Terkonfirmasi (README) |
| Lisensi | `core/patches/`: BSD-3. agent/desktop/server/tools: **AGPL-3.0-or-later** (sama dengan Deiden). `shared/` schema: Apache-2.0. Widevine tidak disertakan | Terkonfirmasi |
| Konsekuensi lisensi | Deiden boleh memakai, mengadaptasi, mendistribusikan, dan mirror binary maupun patch, asal atribusi dan `NOTICE` dijaga | Terkonfirmasi |
| Platform | Windows x64 (unsigned) dan macOS (signed + notarised). **Linux bukan target** | Terkonfirmasi |
| Rilis | Pre-release, misalnya `fury-core-0.1.2-windows-x64.tar.xz`, installer NSIS, DMG macOS | Terkonfirmasi |
| Fingerprint | **Persona JSON** (misalnya `shared/personas/windows-11-rtx4060-1920x1080.json`) dengan noise deterministik per profil. Area: platform, UA, Client Hints, WebGL renderer, layar, timezone, noise canvas/WebGL, font, speech voices, WebRTC ICE dimatikan | Terkonfirmasi. **Skema field belum terdokumentasi** (B21) |
| Launch | `fury-agent launch <persona.json> --proxy socks5://… --timezone Europe/Berlin [--debug-port N]`. Env `FURY_CORE` menunjuk binary core | Terkonfirmasi. Flag core terbaca di §8 |
| Otomasi | API lokal (6 endpoint, bearer, `FURY_API_PORT`), contoh Playwright/Puppeteer. CDP mati secara default di agent Fury, tapi core-nya memakai `--remote-debugging-port` standar | Terkonfirmasi (B18, §8) |
| Build sendiri | `core/build/fetch.sh` meminta 150 GB disk kosong (terpakai ±39 GB). Build penuh ±2j42m di Apple M5. Incremental 5–30 menit; ccache/sccache tidak membantu | Terkonfirmasi |
| Kebocoran yang diakui | voices lintas OS, QUIC/HTTP-3 lewat SOCKS5 (hanya h2), timing `Runtime.enable` CDP, Linux | Terkonfirmasi |
| Kematangan | ±110 star, 543 commit, label "in development", klaim belum diverifikasi pihak lain | Terkonfirmasi |

`fingerprintjs`: library open-source (MIT, v5) yang menghitung `visitorId` dari atribut browser. Untuk Deiden, library ini **alat ukur QA**, bukan bagian dari engine.

## 3. Yang berubah di Deiden

| Bagian | Hari ini (Wayfern / Camoufox) | Dengan Fury |
|---|---|---|
| Identitas / fingerprint | `Wayfern.createIdentity/setIdentity/getIdentity/getScreenOptions/setFingerprint`, `--wayfern-identity-file`, `identity_overrides`; `CAMOU_CONFIG` | `persona` + `seed` per profil. Saat launch diturunkan jadi config core dan dikirim lewat handle warisan (§8.1). Ganti persona = relaunch |
| Token, terms, gate | `WAYFERN_TOKEN` dari `cloud_auth` (URL cloud masih placeholder), terms Wayfern, `WAYFERN_CROSS_OS_REQUIRES_PLAN`, `getGenerationAllowance` | **Dihapus semua** |
| Unduh binary | `download.wayfern.com/version.json`, rilis Camoufox | Rilis Fury core dengan versi dipin + SHA-256, di-mirror ke rilis GitHub Deiden (boleh, karena BSD/AGPL) |
| Agent tasks | `Wayfern.agent*` | Tidak ada padanan. Dibuat ulang di Rust di atas CDP standar, atau dibekukan (K3) |
| Persepsi & locator MCP | `capturePagePerception`, `resolveLocator`, `extractStructured`, element picker | CDP standar `DOM`/`Accessibility`/`Runtime` (driver Fase 3). Snapshot aksesibilitas dengan ref ala camofox-browser bisa jadi acuan |
| Recorder & synchronizer | `enableInputCapture` / `inputCaptured` | `Runtime.addBinding` + listener. Uji deteksi dulu |
| Download | `getDownloads`, `confirmDownload` | `Browser.setDownloadBehavior` + `Browser.downloadProgress` |
| Proxy | worker `deiden-proxy` lokal | Sama. Fury diarahkan ke worker lokal, auth tetap diurus worker |
| Timezone/locale/geo | `fingerprint_consistency.rs` → identitas Wayfern / `CAMOU_CONFIG` | `fingerprint_consistency.rs` → field persona + `--timezone` |
| Data profil | Chromium 151 (Wayfern), Firefox (Camoufox) | Chromium 155. Profil Wayfern kemungkinan bisa dipakai ulang (perlu diuji). Profil Camoufox hanya bisa memindahkan cookie |

## 4. Register risiko (menggantikan B15–B19 CloakBrowser di 06)

| ID | Temuan | Status |
|---|---|---|
| B15 | **Linux bukan target Fury.** Deiden di Linux harus build Fury core sendiri (±39 GB, ±3 jam per build, runner besar) atau Linux di-drop | Terkonfirmasi, **keputusan K1** |
| B16 | **Proyek muda.** Pre-release, tim kecil, klaim belum diverifikasi. Mitigasi: pin versi, fork patch ke repo Deiden supaya tidak bergantung pada upstream | Terkonfirmasi |
| B17 | **31 method CDP `Wayfern.*`** dipakai di 19 file Rust dan tidak ada di Fury | Terkonfirmasi (grep repo) |
| B18 | **CDP mati secara default** di agent Fury. Core-nya menerima `--remote-debugging-port` biasa, jadi Deiden yang me-launch core sendiri tinggal memberi flag itu. Patch 0300 menjaga `navigator.webdriver` tetap false di bawah CDP; dokumen Fury mencatat deteksi klasik `Runtime.enable` tidak tereproduksi | Sebagian selesai (riset kode). Dampak deteksi tetap diuji di Windows |
| B19 | **Tidak ada persona Firefox.** B4 (mobile di Camoufox) gugur. **Koreksi 2026-12-08:** Fury sekarang punya persona Android di core desktop (patch 0130–0136, blok `mobile` di persona, docs/18 Fury). Mobile tetap di fase terpisah, tapi opsi ini dinilai ulang setelah Fury desktop stabil | Terkonfirmasi |
| B20 | **Build Windows tidak ditandatangani** (muncul SmartScreen). Deiden perlu menandatangani sendiri atau menerima peringatan itu | Terkonfirmasi |
| B21 | **Skema persona JSON.** Sudah terbaca: `shared/persona.schema.json` + struct `Persona` di `shared-rs/src/persona.rs`. Core tidak membaca persona, tapi **config core** hasil `Persona::derive_core_config(seed, ctx)` | Selesai (riset kode, §8) |
| B22 | **Migrasi profil lama.** Identitas Wayfern tidak bisa diterjemahkan 1:1 ke persona. Profil Camoufox (Firefox) tidak bisa dibuka di Chromium | Terkonfirmasi |
| B23 | `fingerprintjs` OSS hanya memberi `visitorId` dari sinyal open-source. Dipakai sebagai metrik **stabilitas dan keunikan antar profil**, bukan jaminan lolos deteksi | Terkonfirmasi |
| B24 | **Layar dan media devices memakai nilai asli mesin** di jendela biasa (spike §8.2). Ini disengaja Fury: ukuran monitor asli lolos fingerprint.com, ukuran persona ditandai (`MONITOR_KEYS` di `shared-rs/src/overrides.rs`); media devices persona bawaan kosong, jadi dibiarkan stock (`persona.rs`). Deiden harus memutuskan apakah mengikuti kebijakan ini | Terkonfirmasi, perilaku by design |
| B25 | Core membaca registry ekstensi eksternal Chrome (`HKCU\\Software\\Google\\Chrome\\Extensions`) | Terkonfirmasi |

## 5. Keputusan teknis (diputuskan user 2026-12-08)

- **K1. Linux: tidak didukung dulu sampai Fury di Windows stabil.** Build core Linux sendiri baru dinilai di 6.9.
- **K2. Wayfern & Camoufox dihapus dari kode setelah Fury mencapai paritas fitur inti** (launch, proxy, MCP `core`, sync). Sampai itu, keduanya tetap ada.
- **K3. Agent tasks (`Wayfern.agent*`) dibekukan**, lalu dibangun ulang di atas CDP standar setelah Fase 4.

## 6. Rencana bertahap (Fase 6 di 06-RENCANA-EKSEKUSI)

**6.0 Spike Fury (1–2 hari, di Windows user)**
- Unduh `fury-core` Windows. Launch dengan persona contoh, `--proxy` ke worker `deiden-proxy`, dan CDP dinyalakan (B18).
- Uji `cdp_target.rs` + tools MCP `core` (navigate, click, type, screenshot).
- Baca skema persona di `shared/` (B21).
- Jalankan detect-suite Fury (`fury-detect gate`), halaman `fingerprintjs`, browserleaks, dan CreepJS.
- Coba buka folder profil Wayfern lama (B22).
- **Selesai jika:** tabel hasil tertulis di §8.

**6.1 Vendoring & distribusi.** Fork atau submodule `core/patches` + `shared/` ke organisasi GitHub Deiden, dengan atribusi dan `NOTICE`. Versi dipin, SHA-256 dicatat, dan binary di-mirror ke rilis Deiden. `downloader.rs` mengunduh dari sana.

**6.2 Model persona.** Struct `FuryPersona` mengikuti skema `shared/`, plus validator (test: setiap field ada di skema versi yang dipin). Field profil `persona: Option<FuryPersona>` dan `persona_seed: Option<u64>` dengan serde default. Preset persona bawaan Fury disalin.

**6.3 `chromium_common.rs`.** Bagian generik di `wayfern_manager.rs` dipindahkan: whitelist launch args, port debug, sesi, ekstensi, proxy. Tidak ada perubahan perilaku.

**6.4 `BrowserType::Fury` + `fury_manager.rs`.** Launch/stop/status, registrasi PID, config core lewat handle warisan (§8.1), CDP aktif, proxy ke worker lokal, timezone/locale dari `fingerprint_consistency.rs`. Error berupa kode JSON + terjemahan di semua locale.
- **Selesai jika:** profil Fury launch dan stop dari Windows, persona stabil antar launch, dan sync jalan.

**6.5 Gate fitur + padanan CDP standar** (B17). Tabel kapabilitas per engine. Urutan: download → persepsi/locator (driver Fase 3) → recorder/synchronizer → agent tasks (K3). Satu PR per fitur.

| Fitur | Wayfern | Fury (CDP standar) | Status |
| --- | --- | --- | --- |
| Pointer: klik, drag, scroll, hover | `Vellum.*` | `Input.dispatchMouseEvent` dengan jalur di-ease dan dwell acak; terdeteksi otomatis saat `Vellum.acquire` tidak dikenal | 6.5a |
| Ketik | `Vellum.inscribe` | Key event dari model ketik Deiden (`human_typing`), `typed_with: key_events` | 6.5a |
| Persepsi halaman, locator | `Wayfern.capturePagePerception`, `resolveLocator` | Skrip persepsi dan resolver di halaman (`Runtime.evaluate`), `engine: fallback` | 6.5b |
| Ekstraksi terstruktur | `Wayfern.extractStructured` | Belum ada; ditolak dengan `ENGINE_FEATURE_UNSUPPORTED` (bukan lagi "browser terlalu tua") | 6.5b menolak, padanan menyusul |
| Download | `Wayfern.getDownloads`, `confirmDownload` (download ditahan sampai diputuskan) | `standard_downloads.rs`: `Browser.setDownloadBehavior` + event `Browser.download*` sejak launch. Fury menyimpan sendiri; agent bisa melihat dan membatalkan, tidak bisa memilih nama file | 6.5c |
| Recorder recipe | `Wayfern.enableInputCapture` | Skrip capture di top frame + `Runtime.addBinding` (nama acak per rekaman, hanya event `isTrusted`; binding terlihat oleh halaman selama merekam) | 6.5d |
| Element picker | `Wayfern.startElementPicker` | Belum ada; `ENGINE_FEATURE_UNSUPPORTED` | menyusul |
| Synchronizer | `Wayfern.enableInputCapture` | Belum; leader dan follower tetap harus Wayfern (`synchronizer.rs`) | menyusul |
| Agent tasks | `Wayfern.agent*` | Tidak ada; sudah dikunci ke profil Wayfern (`agent_tasks`), dibekukan (K3) | selesai |

**6.6 Harness QA fingerprint.**
- `fingerprintjs` v5 dibundel sebagai halaman uji lokal (tanpa jaringan), plus detect-suite Fury, di `e2e:browser`.
- Assertion:
  - `visitorId` sama antar relaunch profil yang sama
  - `visitorId` berbeda antar profil
  - nilai yang dilaporkan cocok dengan persona dan exit IP proxy
- `fury-detect persona` dipakai untuk menangkap device asli ke pool Tahap 2.

**6.7 UI & i18n.** Profil baru selalu memakai Fury. Pemilih persona (OS, GPU, layar) di create-profile menggantikan form Wayfern/Camoufox. String baru masuk ke semua locale.

**6.8 Migrasi & penghapusan** (K2, B22)
- Profil Wayfern: folder data dipakai ulang kalau spike membuktikan aman, dengan persona baru yang dipilih paling mirip.
- Profil Camoufox: ekspor cookie, lalu buat profil Fury baru.
- Setelah itu hapus `wayfern_manager.rs`, `wayfern_terms`, token Wayfern di `cloud_auth.rs`, kode Camoufox, dan URL unduhan lama. Perbarui `e2e/coverage-map.mjs` dan AGENTS.md.

**6.9 Linux** sesuai K1.

- **Selesai (keseluruhan) jika:**
  - semua profil baru memakai Fury
  - tools MCP `core` dan script Fase 3–5 jalan di Fury
  - harness 6.6 hijau
  - tidak ada lagi request ke `download.wayfern.com` atau pemanggilan `Wayfern.*`

## 7. Ketergantungan

```mermaid
flowchart LR
  F0[Fase 0] --> S[6.0 Spike] --> V[6.1 Vendoring] --> P[6.2 Persona] --> M[6.4 BrowserType::Fury]
  S --> C[6.3 chromium_common] --> M
  M --> Q[6.6 QA fingerprintjs] & U[6.7 UI]
  F3[Fase 3 Driver CDP] --> G[6.5 Gate + padanan CDP]
  M --> G --> R[6.8 Migrasi & hapus Wayfern/Camoufox]
  Q --> R
```

## 8. Hasil spike 6.0

### 8.1 Riset kode (2026-12-08, commit Fury `1e5617d`, rilis 0.8.6)

| Pertanyaan | Jawaban | Sumber |
|---|---|---|
| Versi Chromium | 158.0.8127.89 (bukan 155 lagi) | `core/CHROMIUM_VERSION` |
| Bagaimana fingerprint sampai ke core | Bukan lewat argv atau file. Agent menulis JSON **config core** ke file anonim yang diwariskan: `--fury-fp-fd=<fd>` di macOS, `--fury-fp-file-handle=<HANDLE>` di Windows. Core membacanya sampai EOF lalu membagikannya ke child process lewat shared memory | `agent/src/launcher.rs` (`spawn`, `carrier_switches`), `platform-rs/src/carrier.rs`, patch 0001 |
| Persona vs config core | Dua bentuk berbeda. Persona (snake_case, `shared/persona.schema.json`) diubah jadi config core (dotted camelCase: `navigator.userAgent`, `clientHints.brands`, `gpu.webglParams.*`, `noise.canvasSeed`) oleh `Persona::derive_core_config(seed, ProfileContext)`. Seed per profil menentukan noise. Config divalidasi `fingerprint::check_core_config` sebelum launch (fail-closed) | `shared-rs/src/persona.rs`, `shared-rs/src/fingerprint.rs` |
| Field wajib persona | `id, weight, os, gpu, screen, chrome_metrics, cpu, memory_gb, fonts, audio`; opsional `source, max_touch_points, voices, media_devices, codecs, mobile` | `shared/persona.schema.json` |
| Menyalakan CDP (B18) | `--remote-debugging-port=<p>` + `--remote-allow-origins=*`, flag Chromium standar. Agent Fury hanya menahannya kalau user tidak berhak ekspor cookie | `launcher.rs` `build_args` |
| Proxy | Core selalu diarahkan ke relay HTTP lokal (`--proxy-server=http://127.0.0.1:<port>`, `--disable-quic`). Pola ini sama dengan worker `deiden-proxy`, jadi auth tetap di worker | `launcher.rs` |
| Flag lain dari agent | `--user-data-dir`, `--lang`, `--no-first-run`, `--disable-background-networking`, `--disable-field-trial-config`, `--disable-features=DeviceBoundSessions`, `--fury-lock-devtools` / `--fury-lock-data-export` (opsional), `--fury-oscrypt-*` (key cookie, opsional) | `launcher.rs` |
| Lisensi kode yang mau dipakai ulang | `shared-rs` (derive config) dan `platform-rs` (carrier) AGPL-3.0-or-later, sama dengan Deiden. Patch BSD-3 | `NOTICE` |
| Windows | Core Windows rilis sejak 0.1.2. Installer NSIS berisi `fury-desktop.exe` + `fury-agent.exe`; core diunduh terpisah (`fury-core-<versi>-windows-x64.tar.xz`, ±150 MB) atau dipasang dengan `fury-agent install-core <file>` | README, `docs/15-install.md` Fury |

**Implikasi untuk 6.1–6.4:**
- Deiden tidak cukup menulis "file persona di folder profil" (rencana §3 lama). Core hanya menerima config lewat handle warisan. Jalur yang disarankan: pakai crate `fury-shared` dan carrier `fury-platform` sebagai dependensi git yang dipin ke commit (lisensi sama), lalu Deiden me-launch core sendiri dengan flag di atas. Cadangannya: Deiden memanggil `fury-agent launch` sebagai sidecar.
- 6.2 menyimpan `persona` + `seed` per profil, bukan config core. Config core diturunkan ulang tiap launch, supaya noise stabil per profil.

### 8.2 Uji di Windows (2026-12-08, laptop user, Fury 0.8.6)

| File | SHA-256 |
|---|---|
| `fury-0.8.6-windows-x64-setup.exe` | `06703f6761f59b17bd1d9bb3ac10953d594cf2fe2f967aaec800e7318d1f9866` |
| `fury-core-0.8.6-windows-x64.tar.xz` | `6eab662151715475508bf3f1f2287aa1d0d7cafaa6bee2cd2b6efde9beb95652` |

Hash cocok dengan `SHA256SUMS` rilis. Installer `/S` berjalan senyap. Core: 158.0.8127.89.

Perintah yang berhasil:
`fury-agent.exe launch persona.json --debug-port 9333 --profile-dir <dir> --seed 1 --proxy http://127.0.0.1:18080 --core <core>\chrome.exe --url about:blank`

**Persona vs teramati** (persona `windows-11-rtx4060-1920x1080`):

| Field | Hasil |
|---|---|
| `navigator.webdriver` di bawah CDP | false ✓ |
| UA, platform, hardwareConcurrency 12, deviceMemory 16, maxTouchPoints 0 | cocok ✓ |
| WebGL renderer, UA-CH platform/version/arch/bitness | cocok ✓ |
| Layar | **bocor**: 1536×960 DPR 1.25 milik laptop, bukan 1920×1080 persona ✗ |
| outer−inner jendela | 15×95, bukan 0×139 ✗ |
| Media devices | **bocor**: 3 perangkat asli, persona `[]` ✗ |
| Timezone | Europe/Berlin (default `fury-agent` tanpa `--timezone`) |

**Aksi CDP** (padanan tools MCP `core`): `/json/version`, `Runtime.evaluate`, `Page.navigate` + load, klik `Input.dispatchMouseEvent`, `Input.insertText`, `Page.captureScreenshot`, `Storage.getCookies`, `Browser.close`. **Semua lulus.**

**fingerprintjs v5 `visitorId`:** p1 seed 1 = `f69ce508…`; relaunch p1 = sama ✓; p2 seed 2 = `599eade0…` (beda ✓); p3 folder baru seed 1 = `f69ce508…`. **Noise hanya ditentukan seed, bukan folder profil.**

**CreepJS:** headless 0%, stealth 0%, "like headless" 25%. WebGL/worker/UA-CH konsisten. WebRTC host dan STUN terblokir. Bocor: layar, media devices, timezone.

**Profil lama (B22):** 3 salinan profil Wayfern 158.0.8127.38 dibuka di Fury. Tab dipulihkan, cookie terdekripsi 45/46, 26/26, 28/29 (cookie `sessionid` Instagram ada). Login tidak dicoba langsung, supaya akun tidak ditandai karena fingerprint dan IP baru.

**Konsekuensi untuk Deiden:**
- Simpan `persona_seed` unik per profil (6.2). Tanpa itu, semua profil dengan persona sama punya fingerprint identik.
- Selalu kirim proxy dan timezone. `fury-agent` menolak launch tanpa `--proxy` dan tidak mencocokkan timezone dengan IP. Deiden sudah punya worker `deiden-proxy` dan `fingerprint_consistency.rs` untuk itu.
- **B24:** layar dan media devices tidak dipaksakan, dan ini disengaja Fury. Menurut kodenya, ukuran layar persona ditandai fingerprint.com sedangkan ukuran monitor asli lolos (`MONITOR_KEYS`, `overrides.rs`). Media devices dibiarkan stock karena persona bawaan punya `media_devices: []`; untuk menutupnya, persona perlu data hasil tangkapan dari mesin asli (Tahap 2). Konsekuensinya, profil di satu mesin berbagi ukuran layar. Keputusan ikut kebijakan ini atau tidak diambil di 6.2/6.4.
- Core membaca `HKCU\Software\Google\Chrome\Extensions`, jadi ekstensi eksternal yang didaftarkan untuk Chrome asli bisa ikut termuat (B25). Perlu diblokir atau diuji di 6.4.
- Core harus dipasang di folder nyata. Proses dari app MSIX (misalnya Claude desktop) memvirtualisasi AppData, dan core gagal start dengan SxS error 14001. Deiden sendiri bukan MSIX, jadi ini hanya catatan untuk tooling uji.

## Lampiran: kandidat yang dievaluasi

| Kandidat | Hasil |
|---|---|
| CloakBrowser (CloakHQ) | **Ditolak.** Binary proprietary: dilarang redistribusi, bundling butuh OEM, key gratis hanya 1 sesi |
| adryfish/fingerprint-chromium | **Cadangan.** BSD-3 dan mendukung Linux, tapi hanya berbasis flag, Chromium 148, dan source patch telat sebulan. Dipakai kalau Fury berhenti dikembangkan |
| jo-inc/camofox-browser | **Referensi saja.** Server REST/MCP di atas Camoufox (gugur bersama Camoufox). Ide snapshot aksesibilitas dengan ref dipakai di 6.5 |
| fingerprintjs/fingerprintjs | **Dipakai** sebagai alat QA (6.6) |
