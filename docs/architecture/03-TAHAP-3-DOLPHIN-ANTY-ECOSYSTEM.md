# Tahap 3: Ekosistem Import & Export Dolphin Anty

**Tujuan Tahap 3:** Membuka jalur migrasi dua arah (**Deiden ↔ Dolphin Anty**) agar pengguna dengan puluhan atau ratusan akun yang sudah mapan di ekosistem Dolphin Anty dapat berpindah (atau menukar profil/cookies) ke Deiden dengan mempertahankan sesi login, proxy, tag, catatan, status, dan parameter fingerprint.

---

## 1. Kondisi Saat Ini & Gap yang Diselesaikan

1. `src-tauri/src/profile_import/` (`mod.rs`, `layout.rs`, `keyring.rs`, `os_crypt.rs`, `copy.rs`, `rewrite.rs`) sudah sangat solid untuk mengimpor profil dari browser Chromium standar (Chrome/Edge/Brave/Opera):
   - Melakukan snapshot SQLite transaksional, menyalin LevelDB/LocalStorage, memulihkan kunci enkripsi OS (`DPAPI` / `Keychain` / `Secret Service`), lalu **re-seal** seluruh cookie & password ke portable key Wayfern (`TargetKey`).
2. `src-tauri/src/cookie_manager.rs` sudah menangani impor/ekspor cookie.
3. **Gap:** Belum ada adapter untuk membaca metadata Dolphin Anty (baik melalui Dolphin Anty Local API maupun export JSON/CSV), memetakan schema proxy/fingerprint/notes/tags Dolphin Anty ke `BrowserProfile`, maupun mengekspor kembali ke format Dolphin Anty.

---

## 2. Arsitektur Dual-Mode Import & Export

```mermaid
flowchart LR
  subgraph DA["Dolphin Anty"]
    API["Local API (localhost:3001/v1.0)"]
    DATADIR["Chromium Profile Data Dir"]
    FILES["Export JSON + Cookies File"]
  end

  subgraph DEIDEN_IMP["src-tauri/src/dolphin_bridge/"]
    CLIENT["LocalApiClient (reqwest)"]
    MAPPER["DolphinMapper (Profile, Proxy, Fingerprint, Tags)"]
    PI["profile_import::import_into() (os_crypt + rewrite)"]
    EXPORTER["DolphinExporter (Bundle JSON + Netscape/JSON Cookies)"]
  end

  API -->|"Pull metadata, proxy, tags, status, notes"| CLIENT
  CLIENT --> MAPPER
  DATADIR -->|"Snapshot + Re-seal cookies/secrets"| PI
  FILES <-->|"Offline Bidirectional"| MAPPER
  MAPPER <--> EXPORTER
```

### 2.1 Mode 1: Direct Local API Bridge (`http://localhost:3001`)

Dolphin Anty menyediakan local API (ketika aplikasi Dolphin Anty berjalan) serta penyimpanan data lokal:
1. **Discovery & Auth:** User memasukkan base URL (default `http://localhost:3001`, bisa diubah) dan API token lokal bila dikonfigurasi.
2. **Pull Metadata Batch:**
   - Mengambil daftar profil (`browser_profiles`), proxy (`proxy`), status (`statuses`), dan tags.
   - Menampilkan tabel preview di UI Import Wizard: pengguna memilih profil mana saja yang ingin dimigrasi (bisa filter per tag/status).
3. **Resolving Proxy & Dedup:**
   - Proxy yang sudah ada di Deiden (berdasarkan `host:port:type:username`) dideduplikasi agar tidak membuat entri proxy ganda.
   - Proxy baru otomatis ditambahkan ke `PROXY_MANAGER`.
4. **Migrasi Data Browser & Cookies (Zero-Logout):**
   - Jika folder user-data lokal Dolphin Anty tersedia/dipilih user, panggil `profile_import::import_into()` untuk memigrasikan `Default/` (Cookies, Local Storage, IndexedDB, Extensions, Bookmarks) dan me-re-seal rahasia ke Wayfern `TargetKey`.
   - Jika folder data tidak tersedia (misal migrasi remote/API-only), fallback menarik cookies melalui endpoint cookie export Dolphin Anty dan menginjeksinya lewat `cookie_manager.rs` ke profil baru Deiden.

### 2.2 Mode 2: Offline Bidirectional File Bundle (Deiden ↔ Dolphin Anty)

Untuk migrasi tanpa menjalankan aplikasi Dolphin Anty di mesin yang sama:
- **Import dari File:** Menerima JSON metadata profil Dolphin Anty + file cookies (JSON array format Dolphin/EditThisCookie atau Netscape `cookies.txt`) + optional proxy list (`host:port:user:pass`).
- **Export ke Format Dolphin Anty:**
  - Menghasilkan file JSON skema Dolphin Anty Bulk Import / Create payload + cookies JSON per profil + proxy list dalam format standar Dolphin Anty (`http://user:pass@host:port` atau `socks5://...`).
  - Memastikan secret internal vault Deiden (seperti `profile_totp`) **tidak diekspor diam-diam** kecuali user menyertakan kolom catatan eksplisit.

---

## 3. Tabel Pemetaan Field (Dolphin Anty ↔ Deiden)

| Field Dolphin Anty | Field Deiden (`BrowserProfile` / `WayfernConfig` / `CamoufoxConfig`) | Catatan Transformasi |
|---|---|---|
| `name` | `profile.name` | Direct copy |
| `tags[]` | `profile.tags[]` | Direct copy + normalisasi whitespace |
| `status` (`name`, `color`) | `profile.status_id` | Match ke `profile_statuses` by name, atau buat baru jika belum ada |
| `notes.content` | `profile.note` | Strip HTML tag sederhana ke plain/markdown |
| `platform` (`windows` / `macos` / `linux`) | `wayfern_config.os` atau `camoufox` preset | Jika berbeda dari host OS, otomatis pilih engine `Camoufox` (Tahap 2) atau beri warning pada Wayfern |
| `browserType` / `mainWebsite` | `profile.browser` + `start_urls` | Map `mainWebsite` ke `start_urls` opsional |
| `useragent.value` | `identity_overrides.userAgent` / `CAMOU_CONFIG.navigator.userAgent` | Validasi koherensi dengan `platform` |
| `webrtc.mode` (`altered`/`real`/`disabled`) | `wayfern_config.webrtc_mode` (`tcp_only`/`auto`/`block`) | `altered` -> `tcp_only`, `real` -> `auto`, `disabled` -> `block` |
| `canvas.mode`, `webgl.mode`, `audio.mode` | `identity_overrides` / `CAMOU_CONFIG` | Map noise/real/off + warning bila mode tidak didukung penuh engine target |
| `webglInfo` (`vendor`, `renderer`) | `identity_overrides.webgl` / `CAMOU_CONFIG.webGl` | Cocokkan dengan entry terdekat di Real-Device Pool jika invalid |
| `cpu.value`, `memory.value`, `screen` | `hardwareConcurrency`, `deviceMemory`, `screen_min/max` | Direct map |
| `timezone`, `locale`, `geolocation` | `wayfern_config.location` / `fingerprint_consistency` | Opsi `auto` dari exit proxy tetap diutamakan |
| `proxy` (`type`, `host`, `port`, `login`, `password`) | `ProxySettings` + `profile.proxy_id` | Dedup by `(type, host, port, username)` |

Setiap impor menghasilkan `DolphinImportReport` (memperluas `ProfileImportReport` di `profile_import/report.rs`) yang mencatat field mana yang termigrasi sempurna, mana yang disesuaikan ke engine target, dan mana yang perlu perhatian manual.

---

## 4. MCP Support untuk Migrasi & Ekosistem

Tambahkan tools di toolset `"integrations"` / `"profiles"`:
- `import_from_dolphin_api`: Preview & batch import dari `localhost:3001` dengan filter `tags` atau `profile_ids`.
- `export_profiles_dolphin_format`: Ekspor profil terpilih ke bundle JSON + cookies kompatibel Dolphin Anty.

---

## 5. Daftar File yang Akan Ditambah / Diubah

| Aksi | Path Target | Ringkasan |
|---|---|---|
| **Baru** | `src-tauri/src/dolphin_bridge/mod.rs`, `api_client.rs`, `mapper.rs`, `importer.rs`, `exporter.rs` | Client Local API Dolphin, bidirectional field mapper, integration ke `profile_import::import_into()` & `cookie_manager` |
| **Ubah** | `src-tauri/src/lib.rs` & `e2e/coverage-map.mjs` | Daftarkan Tauri commands `dolphin_preview`, `dolphin_import`, `dolphin_export` |
| **Ubah** | `src-tauri/src/mcp_server.rs` & `mcp_toolsets.rs` | Tambah MCP tools untuk migrasi otomatis oleh AI agent |
| **Ubah** | `src/components/import-profile-dialog.tsx` | Tambah tab **"Dolphin Anty (API / Bundle)"** & wizard **Export to Dolphin** |
| **Ubah** | `src/i18n/locales/*.json` | Terjemahan UI Import/Export Dolphin Anty di seluruh bahasa |

---

## 6. Kriteria Selesai (Acceptance Criteria Tahap 3)

- [ ] Impor batch 10+ profil dari mock/live Dolphin Anty Local API dan dari file JSON+Cookies berhasil membuat profil di Deiden lengkap dengan proxy, tags, status, notes, dan cookies aktif (status login tetap terjaga).
- [ ] Jika profil Dolphin Anty memiliki platform berbeda dari host OS, wizard otomatis mengarahkannya ke engine Camoufox (Tahap 2) tanpa error gate.
- [ ] Ekspor balik menghasilkan file JSON + cookies valid yang lolos validasi skema Dolphin Anty.
- [ ] `pnpm format && pnpm lint && pnpm test` serta `pnpm e2e:entities` lulus.
