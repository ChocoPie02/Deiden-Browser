# Tahap 5: Profile History Audit & Self-Hosted Team Sync

**Tujuan Tahap 5:** Menggantikan `team_activity.rs` (yang saat ini mengirim event ke cloud proprietary yang mati dan langsung drop jika offline) dengan **Append-Only Local Audit Log** + **Self-Hosted Team Audit Sync** di `deiden-sync`, sehingga pengguna solo maupun tim dapat melacak siapa mengubah apa, kapan profil dijalankan, script apa yang berjalan, dan kapan profil ditransfer.

---

## 1. Kondisi Saat Ini & Gap yang Diselesaikan

1. `src-tauri/src/team_activity.rs` saat ini:
   - Hanya aktif jika `user.team_id.is_some()`.
   - Menyimpan antrean **di memori saja** (`never on disk`) dan men-drop event setelah 3x gagal kirim ke `CLOUD_API_URL` (`api.deiden.example`).
   - Tidak menyimpan nilai diff `before -> after` maupun riwayat lokal untuk user non-cloud.
2. `src-tauri/src/profile/activity.rs` hanya menyimpan agregat angka (`launches`, `run_seconds`) di `profile_activity.json`, tanpa kronologi kejadian.
3. `deiden-sync/` saat ini sudah punya autentikasi, S3 object sync, lock leases (`/v1/locks/*`), dan SSE (`/v1/sync/subscribe`), tetapi belum punya endpoint audit log.

---

## 2. Arsitektur Hybrid Audit: Local Store + `deiden-sync`

```mermaid
flowchart TB
  subgraph SOURCES["Event Producers (Rust Backend)"]
    PM["profile/manager.rs (create, edit metadata, status, tags, delete)"]
    BR["browser_runner.rs (launch, exit, crash, proxy used)"]
    SE["script_builder/executor.rs (Tahap 1: script run start/end/error)"]
    IMP["dolphin_bridge / profile_import (Tahap 3: imported from)"]
    TRF["profile/portable & transfer (Tahap 4: pack export, claim)"]
    PRX["proxy_manager.rs / profile_totp.rs (proxy change, 2FA added/removed)"]
  end

  subgraph AUDIT["src-tauri/src/audit/"]
    REC["AuditRecorder (Redactor + Diff Builder)"]
    DB["Local Append-Only Store (profile_audit.db / SQLite WAL)"]
    SYN["AuditSyncWorker (Cursor-based push/pull ke deiden-sync)"]
  end

  subgraph SERVER["deiden-sync (/v1/audit/*)"]
    ING["POST /v1/audit/events (idempotent by event_id)"]
    QRY["GET /v1/audit/events (filter profile_id, actor, action, range)"]
    S3A["Partitioned JSONL / Index di S3 / local store"]
  end

  SOURCES --> REC
  REC --> DB
  DB <-->|"Batch sync saat online"| SYN
  SYN <-->|"HTTPS + Bearer"| SERVER
```

---

## 3. Skema Event Audit (`AuditEvent`)

Setiap perubahan atau aksi penting menghasilkan satu record immutable dengan `event_id` UUIDv7 (terurut berdasarkan waktu):

```rust
// src-tauri/src/audit/model.rs
pub struct AuditEvent {
  pub event_id: String,        // UUID v7 (time-sortable, idempotency key)
  pub timestamp_ms: u64,       // UTC epoch milliseconds
  pub profile_id: Option<String>, // None untuk event global (mis. proxy_created, script_created)
  pub actor_id: String,        // User ID dari sync session, atau "local-user" / "mcp:<client_name>"
  pub actor_label: String,     // Display email/alias atau "AI Agent (MCP)"
  pub device_id: String,       // ID instalasi mesin ini (stabil, anonim)
  pub action: AuditAction,     // Enum terstruktur (lihat §3.1)
  pub summary: String,         // Ringkasan singkat bebas secret
  pub diff: Option<Vec<FieldDiff>>, // Daftar perubahan { field, old_value, new_value } (redacted!)
  pub correlation_id: Option<String>, // Mengaitkan batch_id script, transfer_id, atau session launch
  pub synced: bool,            // Status lokal: sudah ter-ack oleh deiden-sync atau belum
}

pub struct FieldDiff {
  pub field: String,           // e.g. "proxy_id", "tags", "status_id", "wayfern_config.os"
  pub old_value: Option<serde_json::Value>,
  pub new_value: Option<serde_json::Value>,
}
```

### 3.1 Kategori `AuditAction`

- **Profile Lifecycle:** `profile.create`, `profile.update`, `profile.trash`, `profile.restore`, `profile.delete`, `profile.import_dolphin`, `profile.import_chromium`
- **Network & Security:** `profile.proxy_changed`, `profile.vpn_changed`, `profile.dns_changed`, `profile.totp_added`, `profile.totp_removed`, `profile.secret_updated` *(nilai secret **tidak pernah** dicatat — hanya nama key-nya!)*
- **Fingerprint:** `profile.fingerprint_generated`, `profile.fingerprint_overridden`, `profile.pool_assigned`
- **Runtime:** `browser.launched`, `browser.stopped`, `browser.crashed`
- **Automation (Tahap 1):** `script.created`, `script.updated`, `script.run_started`, `script.run_succeeded`, `script.run_failed` *(menghubungkan ke `RunTrace` summary tanpa data sensitif)*
- **Transfer (Tahap 4):** `transfer.bundle_exported`, `transfer.bundle_imported`, `transfer.claim_created`, `transfer.claim_redeemed`

### 3.2 Aturan Redaksi Ketat (`AuditRedactor`)

1. Field yang berisi kredensial (`proxy.password`, `vless_uri` secret query, `totp` secret, `secrets.*` values, `cookies` raw value, `passphrase`) **wajib** diganti menjadi `"***"` atau hash prefix pendek sebelum ditulis ke SQLite maupun dikirim ke `deiden-sync`.
2. `profile.note`: jika profil memakai mode sensitif/E2E encrypted sync, `diff` hanya mencatat `old_value: "[changed]"`, `new_value: "[len=142]"` saat dikirim ke server tim agar rahasia tetap aman.

---

## 4. Penyimpanan Lokal & Ekstensi `deiden-sync`

### 4.1 Local SQLite Store (`profile_audit.db`)

- Memakai SQLite WAL mode di `<data_dir>/profile_audit.db` dengan indeks pada `(profile_id, timestamp_ms DESC)`, `(actor_id, timestamp_ms DESC)`, dan `(synced, timestamp_ms ASC)`.
- Kebijakan retensi lokal yang dapat dikonfigurasi di Settings (mis. simpan 90 hari atau 100.000 event terakhir, dengan arsip/ekspor CSV/JSONL sebelum pruning).

### 4.2 Ekstensi `deiden-sync` (`/v1/audit/*`)

Menambahkan modul `deiden-sync/src/audit.rs` dan route di `deiden-sync/src/http.rs`:
1. `POST /v1/audit/events`:
   - Menerima batch `Vec<AuditEvent>` (maks 200 per request).
   - Validasi hak akses user/team melalui `Guard::authenticate` (`deiden-sync/src/auth.rs`).
   - Deduplikasi idempotent berdasarkan `event_id` dan append ke partisi bulanan/harian di storage backend S3 (`audit/<team_or_user>/<YYYY-MM>/<DD>.jsonl` atau metadata index ringkas).
2. `GET /v1/audit/events`:
   - Query params: `profile_id?`, `actor_id?`, `action?`, `from_ms?`, `to_ms?`, `cursor?`, `limit?`.
   - Mengembalikan timeline gabungan seluruh perangkat anggota tim secara terurut.
3. **Sync Cursor:** Klien menyimpan `last_pulled_timestamp` sehingga perangkat lain di tim menerima event anggota lain tanpa menarik ulang seluruh riwayat dari awal.

---

## 5. UI Profile Inspector & MCP Tool

1. **Frontend (`Profile Inspector -> History` tab & `Team Activity` page):**
   - Mengganti `team_activity` viewer lama agar membaca langsung dari local `profile_audit.db` + hasil pull `deiden-sync`.
   - Filter cepat: per Profile, per Actor (`Human` vs `AI Agent (MCP)`), per Kategori (`Metadata`, `Fingerprint`, `Proxy`, `Script Run`, `Transfer`).
   - Tampilan visual diff: contoh `status: "Warming" → "Ready"`, `proxy: "SG-01" → "US-Res-14"`, `script: "ig_warmup_v2" (12/12 nodes ok, 48s)`.
   - Tombol **Export CSV / JSON**.
2. **MCP Read Tool (Toolset `"core"` / `"audit"`):**
   - `get_profile_audit_history`: AI agent dapat memeriksa histori profil (`profile_id`, `limit`, `action_filter`) sebelum menjalankan script baru — misalnya mengecek apakah profil baru saja terkena `script.run_failed`, baru berganti proxy, atau baru diimpor dari Dolphin Anty.

---

## 6. Daftar File yang Akan Ditambah / Diubah

| Aksi | Path Target | Ringkasan |
|---|---|---|
| **Baru** | `src-tauri/src/audit/mod.rs`, `model.rs`, `store.rs`, `redactor.rs`, `sync_worker.rs` | Local SQLite WAL audit store, strict redactor, background batch sync ke `deiden-sync` |
| **Ubah** | `src-tauri/src/team_activity.rs` | Arahkan `team_activity::record()` ke `crate::audit::record()` sehingga seluruh panggilan eksisting (`vpn.*`, `profile.*`, `proxy.*`, `group.*`) otomatis masuk ke local audit store + `deiden-sync` |
| **Ubah** | `src-tauri/src/browser_runner.rs`, `profile/manager.rs`, `profile/portable.rs`, `script_builder/executor.rs` | Instrumentasi `AuditDiff` detail before/after pada setiap mutasi & run |
| **Baru** | `deiden-sync/src/audit.rs` | Route & storage handler `/v1/audit/events` |
| **Ubah** | `deiden-sync/src/http.rs` | Wiring route `/v1/audit/events` |
| **Ubah** | `src-tauri/src/mcp_server.rs` & `mcp_toolsets.rs` | Tambah MCP tool `get_profile_audit_history` |
| **Baru/Ubah** | `src/components/profile-info/audit-history-tab.tsx`, `src/lib/team-activity.ts` | Timeline UI dengan diff viewer, filter actor (user vs MCP), export CSV/JSON |

---

## 7. Kriteria Selesai (Acceptance Criteria Tahap 5)

- [ ] Edit nama/tag/proxy/fingerprint pada sebuah profil saat **offline** langsung tersimpan ke `profile_audit.db` dengan `FieldDiff` akurat dan tampil di tab History; saat `deiden-sync` kembali online, event otomatis ter-push tanpa duplikasi.
- [ ] Seluruh nilai password proxy, secret vault, TOTP, dan passphrase ter-redact (`"***"`) di database lokal maupun payload yang dikirim ke `deiden-sync`.
- [ ] Anggota tim kedua (atau perangkat kedua dengan akun tim yang sama di `deiden-sync`) melihat timeline edit, eksekusi Script Builder (Tahap 1), dan transfer profil (Tahap 4).
- [ ] MCP tool `get_profile_audit_history` mengembalikan riwayat ter-redact secara akurat kepada AI agent.
- [ ] `pnpm format && pnpm lint && pnpm test` serta `cd deiden-sync && cargo test` lulus.
