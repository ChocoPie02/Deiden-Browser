# Tahap 2: Cross-OS Tanpa Gate + Real-Device Fingerprint Pool

> **Perubahan engine (2026-12-08):** Wayfern dan Camoufox diganti oleh **Fury**. Pool fingerprint dipetakan ke **persona JSON Fury**, bukan ke `CAMOU_CONFIG` atau `identity_overrides`. *Capture Real Device* memakai `fury-detect persona`, dan konsistensi pool diuji dengan `fingerprintjs` + detect-suite Fury. Persona Android/iOS dipindah ke fase device Android asli. Lihat [07-ENGINE-FURY](07-ENGINE-FURY.md).

**Tujuan Tahap 2:** Menghadirkan kemampuan generate **Windows, macOS, Linux, Android, dan iOS fingerprint tanpa plan gate**, didukung oleh **Real-Device Fingerprint Pool** yang koheren secara hardware/software, sekaligus melengkapi integrasi **Camoufox** (Phase 2.2–2.4) agar dapat dijalankan penuh oleh **Script Builder** (Tahap 1).

---

## 1. Realitas Teknis & Keputusan Arsitektur (Hybrid Dual-Engine)

Dari audit codebase (`src-tauri/src/wayfern_manager.rs`, `src-tauri/src/browser.rs`, `docs/PHASE2_CAMOUFOX.md`):

1. **Wayfern** adalah fork Chromium yang men-enforce gate `WAYFERN_CROSS_OS_REQUIRES_PLAN` **di dalam binary-nya** memakai RSA-signed token dari backend Donut Inc. (`cloud_auth.rs` tidak bisa men-bypass pengecekan signature di dalam binary Wayfern).
2. **Camoufox** adalah fork Firefox open-source (MPL-2.0) yang menerima seluruh parameter fingerprint melalui environment variable `CAMOU_CONFIG` (JSON) saat proses start — **tanpa gate Cross-OS** untuk Windows, macOS, Linux, Android, maupun iOS.

**Strategi Hybrid Dual-Engine Pool:**

| Target OS / Persona | Engine Utama | Mekanisme Fingerprint | Gate Plan? |
|---|---|---|---|
| **Desktop sesuai Host OS** (mis. Windows di Windows) | **Wayfern** (atau Camoufox) | `Wayfern.createIdentity` + curated **Real-Device Override Pool** via `Wayfern.setIdentity` (`identity_overrides` & `persona`) | Tidak ada gate |
| **Desktop Cross-OS** (mis. macOS/Linux dari host Windows) | **Camoufox** | `CAMOU_CONFIG` (UA, `navigator.platform`, `oscpu`, WebGL vendor/renderer, fonts, screen, audio, canvas) dari **Real-Device Fingerprint Pool** | **0 gate** |
| **Mobile Persona** (Android / iOS) | **Camoufox** | Preset `CamoufoxConfig` (Pixel 8, Samsung S24, iPhone 15, iPad) + Real-Device Pool | **0 gate** |
| **Future Open Chromium (Opsional)** | Adapter trait `Browser` baru | Jika di masa depan memakai fork Chromium open-source sendiri, tinggal implementasikan trait `Browser` & `AutomationDriver` | **0 gate** |

---

## 2. Melengkapi Camoufox Phase 2.2–2.4

Berdasarkan fondasi Phase 2.1 yang sudah ada di `src-tauri/src/camoufox.rs` & `browser.rs`:

### 2.1 Phase 2.2 — Launch Dispatch (`camoufox_manager.rs`)
- Di `src-tauri/src/browser_runner.rs`, route `BrowserType::Camoufox` ke `camoufox_manager::launch_camoufox()`.
- Extend `BrowserProfile` (`src-tauri/src/profile/types.rs`) dengan `pub camoufox_config: Option<CamoufoxConfig>`.
- Generate `user.js` di direktori profile Camoufox untuk:
  - Proxy routing (`network.proxy.type`, `http`, `socks`, `socks_remote_dns`) menunjuk ke `deiden-proxy` worker lokal (sehingga proxy auth, VLESS/Trojan/WireGuard, dan `dns_blocklist` tetap berjalan identik seperti Wayfern!).
  - Marionette port (`user_pref("marionette.port", <free_port>);`) + flag `--marionette`.
- Spawn binary Camoufox dengan `CAMOU_CONFIG=<serialized_json>` + `-profile <profile_dir>`.

### 2.2 Phase 2.3 — UI Engine & Cross-OS Picker
- Di `create-profile-dialog.tsx` dan `profile-templates`: tampilkan pemilih **Engine** (`Wayfern` / `Camoufox`) dan **Target OS** (`Windows`, `macOS`, `Linux`, `Android`, `iOS`).
- Jika user memilih OS yang berbeda dari host OS, UI otomatis merekomendasikan `Camoufox` (bebas gate `WAYFERN_CROSS_OS_REQUIRES_PLAN`) dengan tooltip penjelasan yang transparan.

### 2.3 Phase 2.4 — `CamoufoxDriver` (Marionette Bridge untuk Script Builder & MCP)
- Implementasikan `CamoufoxDriver` untuk trait `AutomationDriver` (dari Tahap 1) lewat protokol Firefox Marionette TCP (`localhost:<port>`).
- Minimal command parity untuk `ScriptGraph` & MCP: `NewSession`, `Navigate`, `FindElement` (CSS/XPath/ARIA locator via injected script), `ElementClick`, `ElementSendKeys` (dengan `human_typing.rs` per-character delay), `ExecuteScript` (untuk `eval_condition`, `extract`, `scroll`), dan `TakeScreenshot`.

---

## 3. Arsitektur Real-Device Fingerprint Pool

Kelemahan generator acak murni adalah kombinasi tidak masuk akal (misal UA macOS M2 tetapi WebGL renderer `ANGLE (NVIDIA GeForce RTX 3060)` atau font Windows `Segoe UI`). Real-Device Pool memastikan setiap profil mengambil **rekaman profil perangkat nyata yang koheren**.

### 3.1 Skema Record `RealDeviceProfile`

```rust
// src-tauri/src/fingerprint_pool/model.rs
pub struct RealDeviceProfile {
  pub id: String,              // hash stabil dari tuple hardware+os+webgl
  pub os: TargetOs,            // Windows | Macos | Linux | Android | Ios
  pub os_version: String,      // e.g. "14.5", "11", "14"
  pub device_label: String,    // e.g. "MacBook Pro M2 14\"", "Pixel 8", "Win11 RTX 3060"
  pub browser_family: String,  // "chromium" | "firefox"
  pub user_agent: String,
  pub platform: String,        // "Win32" | "MacIntel" | "Linux x86_64" | "Linux armv81"
  pub screen: ScreenSpec,      // width, height, avail_width, avail_height, dpr, color_depth
  pub hardware_concurrency: u32,
  pub device_memory_gb: Option<u32>,
  pub webgl: WebGlSpec,        // vendor, renderer, unmasked_vendor, unmasked_renderer
  pub fonts: Vec<String>,      // daftar font valid pada OS/device tersebut
  pub touch_points: u32,
  pub media_devices: MediaDeviceCounts,
  pub source: PoolSource,      // Bundled | SyncedMirror | CapturedLocal
  pub captured_at: u64,
}
```

### 3.2 Sumber, Penyimpanan & Sync Pool

1. **Bundled Snapshot (Offline-First):** Disertakan langsung di resource app (`resources/fingerprint_pool_v1.json.zst`, terkompresi zstd sehingga puluhan ribu entry hanya ~1–2 MB) yang langsung tersedia saat instalasi pertama tanpa koneksi internet.
2. **Self-Hosted / Mirror Sync (`DEIDEN_FINGERPRINT_POOL_URL` & `deiden-sync`):**
   - App dapat menarik pembaruan pool dari URL mirror yang dikonfigurasi user atau dari endpoint statis di server `deiden-sync` (`/v1/pool/manifest.json` + delta/snapshot terkompresi).
   - Verifikasi integritas memakai SHA-256 checksum manifest.
3. **Capture Real Device (Local Collector):**
   - Tombol **"Capture This Device"** atau mode inspeksi yang menjalankan skrip probe non-destruktif pada browser asli pengguna untuk mengekstrak tuple koheren (`navigator`, `WebGL`, `screen`, `fonts`, `touch_points`) dan menyimpannya ke `<data_dir>/fingerprint_pool_custom.json` agar dapat dipakai ulang atau dibagikan ke tim lewat `deiden-sync`.

### 3.3 Coherence Validator & Auto-Binding ke Profile

Saat membuat profile atau menerapkan template dari pool:
- **Coherence Guard:** Validasi otomatis menolak/memperingatkan jika pengguna mengedit override secara manual hingga melanggar konsistensi (contoh: `platform == "MacIntel"` tetapi `webgl.renderer` mengandung `Direct3D11`, atau `Android` dengan `touch_points == 0`).
- **Geo-Proxy Alignment:** Tetap menggunakan `src-tauri/src/fingerprint_consistency.rs` agar `timezone`, `language`, `languages`, dan `geolocation` pada record pool selalu diselaraskan dengan exit IP proxy/VPN profil saat launch.
- **Mapping ke Engine:**
  - Ke **Camoufox**: `RealDeviceProfile` dikonversi langsung menjadi `CAMOU_CONFIG` JSON.
  - Ke **Wayfern** (native OS): `RealDeviceProfile` dikonversi ke `WayfernConfig.identity_overrides` (`screen`, `hardwareConcurrency`, `deviceMemory`, `webgl`, `userAgent`, `fonts`) yang dikirim lewat `Wayfern.setIdentity`.

---

## 4. MCP Tools Tambahan (Toolset `"fingerprints"`)

| MCP Tool | Kegunaan |
|---|---|
| `list_fingerprint_pool` | Filter `RealDeviceProfile` berdasarkan `os`, `device_label`, `source` |
| `pick_coherent_fingerprint` | Memilih 1 record acak yang unik/belum banyak dipakai di cluster profil saat ini |
| `validate_profile_coherence` | Mengecek konsistensi antara `fingerprint` + `proxy` exit geo + `os` sebelum launch |

---

## 5. Daftar File yang Akan Ditambah / Diubah

| Aksi | Path Target | Ringkasan |
|---|---|---|
| **Baru** | `src-tauri/src/camoufox_manager.rs`, `src-tauri/src/marionette.rs` | Launch lifecycle Camoufox, generator `user.js` (proxy + marionette), client Marionette TCP |
| **Baru** | `src-tauri/src/script_builder/camoufox_driver.rs` | Implementasi `AutomationDriver` untuk Camoufox (Tahap 1 parity) |
| **Baru** | `src-tauri/src/fingerprint_pool/mod.rs`, `model.rs`, `store.rs`, `coherence.rs`, `capture.rs` | Storage bundled+custom pool, mirror sync, coherence validator, capture real device |
| **Ubah** | `src-tauri/src/browser_runner.rs`, `src-tauri/src/profile/types.rs` | Dispatch `BrowserType::Camoufox`, tambah `camoufox_config` & `fingerprint_pool_id` |
| **Ubah** | `src/components/create-profile-dialog.tsx`, `src/components/wayfern-config-form.tsx` | Pemilih engine, Cross-OS tanpa gate via Camoufox, Real-Device Pool picker |

---

## 6. Kriteria Selesai (Acceptance Criteria Tahap 2)

- [ ] Dari host Windows, pengguna dapat membuat dan meluncurkan profil **macOS, Linux, Android, dan iOS** lewat Camoufox tanpa error `WAYFERN_CROSS_OS_REQUIRES_PLAN`, dengan proxy routing berjalan lewat `deiden-proxy`.
- [ ] Script dari Tahap 1 (`Navigate -> Type -> Click -> Extract`) dapat berjalan di profil Camoufox lewat `CamoufoxDriver`.
- [ ] Pembuatan bulk 20 profil dari template otomatis mengambil record unik dari **Real-Device Fingerprint Pool** dan lulus `validate_profile_coherence`.
- [ ] `pnpm format && pnpm lint && pnpm test` serta `pnpm e2e:browser` & `pnpm e2e:network` lulus.
