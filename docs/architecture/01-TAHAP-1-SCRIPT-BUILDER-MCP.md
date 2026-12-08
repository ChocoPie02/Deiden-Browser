# Tahap 1: Local Visual Script Builder + MCP AI Orchestration

**Tujuan Tahap 1:** Membangun **Local Visual Script Builder** (node graph dengan branching, loop, sub-flow, dan dataset binding) yang dijalankan 100% secara native di Rust, reusable di puluhan hingga ratusan profile, dan terhubung penuh ke AI melalui **MCP** (CRUD, selector discovery, validasi, dry-run, dan step-by-step debugging) dengan model keamanan **Secret-by-Reference**.

---

## 1. Kondisi Saat Ini & Gap yang Diselesaikan

1. `src-tauri/src/recipes.rs` saat ini hanya thin HTTP client ke `CLOUD_API_URL` (`/api/agent/recipes`) yang mengarah ke `api.deiden.example`. Penyimpanan dan replay gagal secara lokal.
2. `src/lib/recipes.ts` dan `src/components/agent-recipe-steps.tsx` hanya mendukung daftar step linear (`navigate`, `click`, `hold`, `type`, `waitFor`, `extract`, `pressKey`, `scroll`, `screenshot`, `sleep`), tanpa `if/else`, `loop`, variabel, maupun sub-flow.
3. `src-tauri/src/recorder.rs` sudah memakai `Wayfern.enableInputCapture` / `Wayfern.inputCaptured` untuk merekam aksi pengguna menjadi semantic locator (`role` + `name` atau CSS selector), namun masih membuang input password secara total karena asumsi penyimpanan cloud.
4. `src-tauri/src/cdp_target.rs`, `human_typing.rs`, `human_hold.rs`, dan `mcp_server.rs` sudah memiliki primitif eksekusi CDP dan humanisasi lengkap di Rust, tetapi belum dirangkai oleh local graph executor.

---

## 2. Data Model: `ScriptGraph` (DAG Visual Node Graph)

Karena diputuskan tidak mempertahankan format linear lama (`AgentRecipe`), skema baru menggantikan `RecipeStep[]` secara penuh dengan `ScriptGraph` yang disimpan lokal di `<data_dir>/scripts/<script_id>.json` (dan ikut tersinkronisasi opsional via `deiden-sync` sebagai config entity).

### 2.1 Struktur Rust & TypeScript

```rust
// src-tauri/src/script_builder/model.rs
pub struct ScriptGraph {
  pub id: String,              // UUID v4
  pub schema_version: u32,     // = 1
  pub name: String,
  pub description: Option<String>,
  pub tags: Vec<String>,
  pub inputs: Vec<ScriptInputParam>, // Deklarasi parameter (dataset / vars / secrets)
  pub nodes: Vec<ScriptNode>,
  pub edges: Vec<ScriptEdge>,
  pub defaults: ExecutionDefaults,   // timeout_ms, retry_count, humanize_typing
  pub created_at: u64,
  pub updated_at: u64,
}

pub struct ScriptNode {
  pub id: String,
  pub kind: NodeKind,
  pub label: Option<String>,
  pub position: NodePosition,  // { x: f64, y: f64 } untuk React Flow / XYFlow
  pub disabled: bool,
  pub continue_on_error: bool,
}

pub struct ScriptEdge {
  pub id: String,
  pub source: String,
  pub source_handle: Option<String>, // "next" | "true" | "false" | "loop_body" | "loop_done" | "error"
  pub target: String,
}
```

### 2.2 Katalog `NodeKind`

| Kategori | Node | Port Keluar (`source_handle`) | Keterangan |
|---|---|---|---|
| **Control** | `Start` | `next` | Titik masuk tunggal (validasi wajib tepat 1 node `Start`) |
| **Control** | `IfElse` | `true`, `false` | Evaluasi kondisi: DOM element exists/visible, URL contains, variable comparison (`==`, `contains`, `regex`) |
| **Control** | `Loop` | `loop_body`, `loop_done` | `count` (N kali), `forEach` (array/dataset rows), atau `while` (kondisi max N iterasi agar anti-infinite-loop) |
| **Control** | `SubFlow` | `next`, `error` | Memanggil `ScriptGraph` lain secara modular (mis. sub-flow `login_google` atau `solve_2fa`) |
| **Control** | `TryCatch` | `try`, `catch`, `finally` | Menangani kegagalan elemen/timeout tanpa menghentikan seluruh batch |
| **Browser** | `Navigate` | `next`, `error` | Navigasi URL (`wait_until`: `domcontentloaded` / `networkidle`) |
| **Browser** | `Click` | `next`, `error` | Menggunakan semantic locator (`role`, `name`, `text`) atau CSS selector; support `random_offset` |
| **Browser** | `Hold` | `next`, `error` | Reuse `human_hold.rs` (tremor micro-movement 100–30000 ms) |
| **Browser** | `Type` | `next`, `error` | Reuse `human_typing.rs` (WPM natural, typo+backspace realistis); menerima template token `{{...}}` |
| **Browser** | `PressKey` | `next` | Keyboard shortcut / Enter / Tab |
| **Browser** | `Scroll` | `next` | Smooth scroll dengan kurva acak atau scroll-into-view |
| **Browser** | `WaitFor` | `next`, `error` | Tunggu selector/locator/URL/network idle dengan `timeout_ms` |
| **Browser** | `Extract` | `next`, `error` | Ambil text/attribute/URL/cookie ke runtime variable `vars.<key>` |
| **Browser** | `Screenshot` | `next` | Capture viewport/fullpage untuk trace debug (disimpan lokal / ter-redact) |
| **Data** | `SetVar` | `next` | Set / transformasi variabel runtime (random int, pick random line, template string) |
| **Data** | `Sleep` | `next` | Jeda acak rentang `[min_ms, max_ms]` untuk perilaku manusiawi |
| **Data** | `TotpCode` | `next`, `error` | Resolve kode 6-digit dari `profile_totp.rs` untuk `profile_id` berjalan dan ketik/simpan ke sink internal tanpa bocor ke log |

---

## 3. Reusability Lintas Profile & Secret-by-Reference (Indirection)

Satu script harus dapat berjalan identik pada **1 profile maupun batch 100 profile** dengan data akun yang berbeda-beda.

### 3.1 Namespace Token Template

Di dalam field teks/URL/kondisi node, runtime mendukung sintaks ekspresi `{{namespace.key}}`:

| Namespace | Sumber Data | Boleh Dibaca AI/MCP? | Resolusi |
|---|---|---|---|
| `{{profile.id}}`, `{{profile.name}}`, `{{profile.tags}}`, `{{profile.locale}}`, `{{profile.timezone}}` | `BrowserProfile` & `WayfernConfig`/`CamoufoxConfig` | Ya (metadata non-rahasia) | Runtime Rust |
| `{{vars.<key>}}` | Input parameter script atau hasil `Extract` / `SetVar` | Ya (kecuali ditandai `sensitive: true`) | Runtime Rust |
| `{{row.<column>}}` | Dataset CSV/JSON lokal yang di-bind per-profile saat batch run | Metadata kolom saja; nilai ditandai sensitive jika bertipe secret | Runtime Rust |
| `{{secrets.<key>}}` | Per-profile sealed credential vault (disimpan di `vault.rs`, terpisah dari `profile.note`) | **TIDAK PERNAH** (AI hanya tahu nama key, mis. `secrets.ig_password`) | Di-resolve di Rust tepat sebelum `Type` / `Navigate` |
| `{{totp.<label_or_id>}}` | `profile_totp.rs` (sealed per-install key) | **TIDAK PERNAH** (AI hanya melihat list label/id dari `TotpEntry`, bukan secret atau code-nya) | Di-resolve di Rust tepat saat eksekusi node `TotpCode` / `Type` |

### 3.2 Redaksi Otomatis

1. Sebelum menulis log ke `DeidenBrowser.log`, `profile_audit`, atau mengembalikan `ExecutionTrace` ke UI / MCP:
   - Setiap string yang berasal dari `{{secrets.*}}` atau `{{totp.*}}` diregistrasikan ke `RunRedactor` (daftar literal secret aktif untuk run tersebut).
   - `RunRedactor` mengganti kemunculan nilai asli pada error message, node trace, dan DOM extract output menjadi `[REDACTED:secrets.ig_password]`.
2. Pada `recorder.rs`: saat pengguna mengetik ke `<input type="password">` selama recording, alih-alih membuang step, recorder menghasilkan node `Type` dengan teks `{{secrets.password}}` dan menandai UI agar pengguna mengisi secret-nya ke vault profil.

---

## 4. Native Rust Script Executor & `AutomationDriver` Trait

### 4.1 Trait Abstraksi Engine

Agar script dapat berjalan di Wayfern (CDP) dan Camoufox (Marionette — Tahap 2), eksekutor bekerja melalui satu trait abstrak:

```rust
// src-tauri/src/script_builder/driver.rs
#[async_trait]
pub trait AutomationDriver: Send + Sync {
  async fn navigate(&mut self, url: &str, wait_until: WaitUntil) -> Result<(), DriverError>;
  async fn resolve_locator(&mut self, target: &TargetSpec) -> Result<ResolvedElement, DriverError>;
  async fn click(&mut self, el: &ResolvedElement, offset: Option<(f64, f64)>) -> Result<(), DriverError>;
  async fn hold(&mut self, el: &ResolvedElement, duration_ms: u64) -> Result<(), DriverError>;
  async fn type_text(&mut self, el: &ResolvedElement, text: &str, humanize: bool) -> Result<(), DriverError>;
  async fn press_key(&mut self, key: &str) -> Result<(), DriverError>;
  async fn scroll(&mut self, direction: ScrollDir, amount: i32) -> Result<(), DriverError>;
  async fn extract(&mut self, target: &TargetSpec, attr: Option<&str>) -> Result<String, DriverError>;
  async fn eval_condition(&mut self, cond: &ConditionSpec) -> Result<bool, DriverError>;
  async fn screenshot(&mut self, full_page: bool) -> Result<Vec<u8>, DriverError>;
  async fn current_url(&mut self) -> Result<String, DriverError>;
}
```

- **`WayfernDriver`**: Membungkus `CdpTarget` (`cdp_target.rs`) + `navigation_watch.rs` + `page_dialog.rs` + `human_typing.rs` + `human_hold.rs`.
- **`CamoufoxDriver` (Tahap 2.4)**: Membungkus Marionette client dengan perilaku human-typing/hold yang setara.

### 4.2 Eksekutor Graph & Batch Worker Pool

- **Loop Guard:** Maksimum kedalaman stack `SubFlow` = 8; maksimum total langkah eksekusi per run = `max_steps` (default 2000) untuk mencegah infinite loop dari graph hasil AI atau user.
- **Batch Runner:**
  - `max_concurrency` (default mis. 3–5 browser paralel tergantung RAM/CPU host).
  - **Anti-link Jitter:** Delay acak antar start profil (`stagger_min_ms..stagger_max_ms`) + opsi schedule di `agent_tasks/schedule.rs` lokal (tanpa cloud gate) agar 50 akun tidak membuka sesi di detik yang sama.
  - **Cancellation & Pause:** Terhubung ke `agent_console.rs` sehingga pengguna dapat melakukan *Pause*, *Step*, *Take Over* browser, atau *Abort* kapan saja.

---

## 5. Integrasi Penuh MCP untuk AI Scripting

Tambahkan toolset baru `"scripts"` di `src-tauri/src/mcp_toolsets.rs` dan daftarkan handler-nya di `src-tauri/src/mcp_server.rs`.

| Nama MCP Tool | Fungsi | Input Utama | Output ke AI |
|---|---|---|---|
| `list_scripts` | Daftar semua `ScriptGraph` lokal | `tag?`, `search?` | `[ { id, name, tags, node_count, inputs, updated_at } ]` |
| `get_script` | Baca struktur penuh graph | `script_id` | `ScriptGraph` JSON lengkap |
| `get_script_schema` | Mengembalikan JSON Schema + daftar `NodeKind` + contoh pola | — | Schema + katalog token `{{profile.*}}` / `{{secrets.*}}` |
| `create_script` / `update_script` | AI membuat atau mengedit `ScriptGraph` secara terstruktur | `ScriptGraph` payload | `{ script_id, validation_warnings }` |
| `delete_script` | Hapus script lokal | `script_id` | `{ deleted: true }` |
| `validate_script` | Cek graph tanpa menjalankan browser (unreachable node, cycle tanpa limit, missing input/target) | `script_id` atau inline `ScriptGraph` | `{ valid, errors[], warnings[] }` |
| `inspect_page_locators` | Cek DOM halaman aktif di profile tertentu untuk menemukan semantic locator/CSS selector terbaik saat AI menyusun script | `profile_id`, `query?` | Daftar elemen interaktif (reuse `INTERACTIVE_ELEMENTS_JS` di `mcp_server.rs`) |
| `debug_run_script` | Menjalankan script pada **1 profile sandbox/test** dengan mode step-trace atau berhenti di node tertentu (`breakpoint_node_id`) | `script_id`, `profile_id`, `vars?`, `breakpoint_node_id?`, `step_limit?` | `RunTrace` (status per node, durasi, error, extracted non-secret vars, redacted log, path screenshot) |
| `run_script_batch` | Menjalankan script yang sudah tervalidasi ke banyak profile (berdasarkan list `profile_ids`, `group_id`, atau `tags`) | `script_id`, `target_filter`, `concurrency`, `stagger_ms`, `dataset_rows?` | `batch_id` (lalu dipantau via `get_script_batch_status`) |
| `get_script_batch_status` | Pantau progres batch 50–100 akun | `batch_id` | Ringkasan `pending / running / succeeded / failed` per profile (redacted) |

### Alur Kerja AI ↔ MCP ↔ User

1. User memberi instruksi ke AI (via Claude/Cursor/Antigravity): *"Buat script warm-up IG untuk 30 akun di group `ig-id`: buka explore, scroll random 3–5x, like 1 post, kalau muncul popup cookie klik accept."*
2. AI memanggil `get_script_schema` dan (jika ada profile terbuka) `inspect_page_locators` untuk mendapatkan locator akurat.
3. AI menyusun `ScriptGraph` dengan `Start -> Navigate -> IfElse(popup) -> Loop(scroll) -> Click -> Sleep` dan memanggil `create_script` + `validate_script`.
4. AI memanggil `debug_run_script` pada 1 profile uji; jika gagal di suatu node, AI membaca `RunTrace`, memperbaiki locator lewat `update_script`, dan verifikasi ulang.
5. Setelah hijau, user melihat graph visualnya di UI **Script Builder**, atau langsung menjalankan `run_script_batch` ke seluruh 30 profile (atau menjadwalkannya).

---

## 6. Desain Frontend: Visual Node Editor (`@xyflow/react`)

1. Tambahkan `@xyflow/react` di `package.json` dan ganti editor list di `src/components/agent-recipes.tsx` / `agent-recipe-steps.tsx` menjadi komponen `src/components/script-builder/`:
   - **Canvas Tengah:** Node graph interaktif (drag, pan, zoom, minimap, animated active edge saat `debug_run_script` berjalan).
   - **Left Palette:** Katalog `NodeKind` dikelompokkan (*Control*, *Browser*, *Data*), plus tab **Templates** (warm-up, login+2FA, scraper).
   - **Right Inspector:** Form properti node terpilih, autocomplete token `{{profile.*}}` / `{{secrets.*}}` / `{{totp.*}}`, dan **Per-Profile Secret Vault** editor (user mengisi nilai `secrets.*` per profile di Profile Inspector, bukan di dalam script).
   - **Bottom Drawer:** Live Execution Console, Variable Watch (nilai non-secret), dan tombol **Record from Browser** (memanggil `recorder.rs` lalu mengonversi event ke rangkaian node di canvas).
2. Seluruh string UI wajib terdaftar di semua file `src/i18n/locales/*.json`.

---

## 7. Daftar File yang Akan Ditambah / Diubah

| Aksi | Path Target | Ringkasan |
|---|---|---|
| **Baru** | `src-tauri/src/script_builder/mod.rs`, `model.rs`, `store.rs`, `validator.rs`, `executor.rs`, `driver.rs`, `wayfern_driver.rs`, `template.rs`, `redactor.rs` | Modul inti Script Graph, storage lokal, validator DAG, template+vault resolver, redactor, dan native Rust executor |
| **Ubah** | `src-tauri/src/recorder.rs` | Konversi capture input ke `ScriptNode`, ganti field password menjadi token `{{secrets.password}}` |
| **Ubah** | `src-tauri/src/recipes.rs` & `src-tauri/src/lib.rs` | Hapus ketergantungan `CLOUD_API_URL` pada recipes; registrasikan Tauri commands `script_builder::*` + update `e2e/coverage-map.mjs` |
| **Ubah** | `src-tauri/src/mcp_toolsets.rs` & `src-tauri/src/mcp_server.rs` | Tambah toolset `"scripts"` + seluruh MCP tools untuk CRUD, validate, inspect, debug, batch |
| **Ubah** | `src-tauri/src/profile_totp.rs` | Tambah helper internal crate-only `resolve_code_for_executor(profile_id, key_id)` (tetap tertutup dari REST/MCP/Window) |
| **Baru** | `src/components/script-builder/*`, `src/lib/script-builder.ts` | Canvas `@xyflow/react`, node components, inspector, secret manager, batch runner modal |
| **Ubah** | `src/i18n/locales/*.json` | Keys terjemahan untuk seluruh node, error validator, dan UI Script Builder |

---

## 8. Kriteria Selesai (Acceptance Criteria Tahap 1)

- [ ] `create_script` -> `validate_script` -> `debug_run_script` berjalan 100% offline tanpa menyentuh `api.deiden.example`.
- [ ] Satu `ScriptGraph` dengan `IfElse` + `Loop` + `{{secrets.password}}` + `{{totp.default}}` berhasil berjalan di minimal 2 profile berbeda secara paralel/staggered.
- [ ] Pengujian otomatis memastikan nilai `secrets.*` dan kode TOTP **tidak muncul** di log, `RunTrace`, maupun response MCP.
- [ ] `pnpm format && pnpm lint && pnpm test` serta `pnpm e2e:integrations` & `pnpm e2e:browser` lulus hijau.
