# Deiden Browser — Master Architecture Blueprint

> **Perubahan engine (2026-12-08):** "dual-engine Wayfern + Camoufox" di dokumen ini dan di Tahap 1–5 diganti oleh **satu engine Fury** (Chromium). Bagian yang menyebut Camoufox (cross-OS, persona mobile, driver Marionette) berlaku untuk Fury lewat persona JSON, kecuali persona mobile yang dipindah ke fase device Android asli. Rincian di [07-ENGINE-FURY](07-ENGINE-FURY.md).

**Tujuan Utama (North Star):** Menggabungkan keunggulan ekosistem **Dolphin Anty** (Visual Script Builder, Real-Device Fingerprint Pool, Ekosistem Import/Export, Cross-OS tanpa gate, Native Profile Transfer, dan Profile History Audit) ke dalam fondasi **Deiden Browser** (Rust/Tauri performance, 100% self-hostable via `deiden-sync`, dual-engine Wayfern + Camoufox, dan kontrol penuh AI melalui **MCP**) dengan fokus utama pada **Local Visual Script Builder yang dapat dibuat, di-debug, dan dijalankan AI via MCP secara reusable lintas profile**.

---

## 1. Peta Arsitektur Saat Ini vs Target

| Area | Kondisi Deiden Saat Ini (Verified di Repo) | Target Arsitektur Baru | Dokumen Tahap |
|---|---|---|---|
| **Script Builder & Automasi** | `agent-recipes.tsx` & `recipes.rs` berupa 10 step linear yang memanggil cloud proprietary (`CLOUD_API_URL`); `recorder.rs` merekam via `Wayfern.enableInputCapture` tapi membuang field password. | **100% Local Visual Node Graph (DAG)** di UI (XYFlow), **Native Rust Script Executor** (`cdp_target` + `human_typing`/`human_hold` + trait `AutomationDriver`), **MCP CRUD + Dry-Run/Step-Debug + Selector Discovery**, variabel `{{profile.*}}` / `{{totp.code}}` / `{{secrets.*}}` / CSV untuk reuse lintas puluhan-ratusan akun. | [Tahap 1: Script Builder + MCP](01-TAHAP-1-SCRIPT-BUILDER-MCP.md) |
| **Cross-OS & Fingerprint Pool** | `cloud_auth.rs` sudah unlock gate UI, tetapi binary Wayfern men-enforce `WAYFERN_CROSS_OS_REQUIRES_PLAN` (RSA-signed). `camoufox.rs` (Phase 2.1) sudah ada untuk `CAMOU_CONFIG` open-source tanpa gate. | **Hybrid Dual-Engine Pool**: Camoufox menangani seluruh Cross-OS Desktop & Mobile (`Win/Mac/Linux/Android/iOS`) tanpa gate; Wayfern memakai **Real-Device Override Pool** (`identity_overrides`) di atas native OS. Pool tersimpan lokal + sync opsional via `deiden-sync` + fitur *Capture Real Device*. | [Tahap 2: Cross-OS & Fingerprint Pool](02-TAHAP-2-CROSS-OS-FINGERPRINT-POOL.md) |
| **Ekosistem Dolphin Anty** | `profile_import/` baru menangani browser Chromium lokal (Chrome/Edge/Brave) dengan `os_crypt` re-seal; `cookie_manager.rs` menangani cookie JSON/Netscape. | **Dual-mode Import/Export**: (1) Direct Local API Bridge (`localhost:3001`) ke Dolphin Anty + migrasi Chromium data dir, (2) File Bundle JSON + Cookies dua arah (Deiden ↔ Dolphin Anty). | [Tahap 3: Dolphin Anty Ecosystem](03-TAHAP-3-DOLPHIN-ANTY-ECOSYSTEM.md) |
| **Native Profile Transfer** | `profile/portable.rs` sudah mengekspor `.zip` single-profile (`manifest.json` + `profile.json` + `data/`), menolak `password_protected`, tanpa proxy/TOTP/encryption marketplace. | **Dual Transfer Mode**: (1) **Encrypted Marketplace Bundle (`.deidenpack`)** terenkripsi Argon2id + AES-256-GCM dengan toggle granular (cookies, proxy, notes, TOTP, scripts), (2) **Self-Hosted Transfer Claim** via `deiden-sync` (`/v1/transfers/*`) dengan one-time claim token. | [Tahap 4: Native Profile Transfer](04-TAHAP-4-NATIVE-TRANSFER-PROFILE.md) |
| **Profile History Audit** | `team_activity.rs` mencatat event di memori & mengirim ke `CLOUD_API_URL` (mati/drop jika offline); `profile/activity.rs` hanya mencatat `launches` & `run_seconds` lokal. | **Append-only Local Audit Store** (SQLite/JSONL per `profile_id` dengan diff before/after, script run, transfer, launch) + **Sync/Aggregate** ke `deiden-sync` (`/v1/audit/*`) + UI Profile Inspector + MCP read tool. | [Tahap 5: Profile Audit & Self-Host](05-TAHAP-5-PROFILE-AUDIT-SELFHOST.md) |
| **Engine browser (Fury)** | Dua engine: Wayfern (binary Chromium proprietary; 31 method CDP `Wayfern.*` untuk identitas, agent, recorder, persepsi MCP, download; token dari cloud yang URL-nya masih placeholder; cross-OS di-gate plan) dan Camoufox (Firefox, `CAMOU_CONFIG`). | **Satu engine: Fury core** (Chromium 155, patch C++ BSD-3, tooling AGPL). Fingerprint lewat persona JSON per profil, cross-OS tanpa gate, otomasi lewat CDP standar. Fitur `Wayfern.*` dibuat ulang di atas CDP. `fingerprintjs` dipakai sebagai harness QA. Wayfern & Camoufox dihapus setelah paritas. | [Engine Fury](07-ENGINE-FURY.md) |

---

## 2. Arsitektur Lapisan Sistem (High-Level)

```mermaid
flowchart TB
  subgraph UI["Frontend (React + TypeScript + XYFlow)"]
    SB["Visual Script Builder (Node Graph)"]
    PI["Profile Inspector (Audit, Transfer, Pool)"]
    IE["Dolphin Import/Export Wizard"]
  end

  subgraph CORE["Rust Core (src-tauri)"]
    MCP["MCP Server (mcp_server.rs + mcp_toolsets.rs)"]
    SE["Script Executor & Scheduler (Rust Worker Pool)"]
    DRV["AutomationDriver Trait"]
    WDP["Wayfern Driver (cdp_target + human_typing/hold)"]
    CAM["Camoufox Driver (Marionette)"]
    FP["Real-Device Fingerprint Pool + Validator"]
    IMP["Dolphin Bridge & Importer (os_crypt + rewrite)"]
    TRF["Portable & .deidenpack Transfer Engine"]
    AUD["Local Append-Only Audit Store"]
    VLT["Vault & Secret Resolver (vault.rs + profile_totp.rs)"]
  end

  subgraph SYNC["Self-Hosted Backend (deiden-sync + S3)"]
    S3["Object Sync (/v1/objects/*) & Locks (/v1/locks/*)"]
    AUD_API["Audit Ingest & Query (/v1/audit/*)"]
    TRF_API["One-Time Transfer Claim (/v1/transfers/*)"]
    POOL_API["Fingerprint Pool Mirror"]
  end

  AI["External AI Client (Claude, Cursor, Antigravity)"] <-->|"MCP JSON-RPC (Secret-by-Reference)"| MCP
  UI <-->|"Tauri IPC"| CORE
  MCP --> SE
  MCP --> AUD
  MCP --> FP
  SE --> VLT
  SE --> DRV
  DRV --> WDP
  DRV --> CAM
  SE --> AUD
  CORE <-->|"HTTPS + Bearer Token"| SYNC
```

---

## 3. Prinsip Desain Lintas Tahap (Invariants)

1. **Local-First, Zero Proprietary Cloud Dependency:** Tidak ada fitur inti (script storage, script replay, audit log, fingerprint pool, transfer) yang boleh bergantung pada `CLOUD_API_URL` (`api.deiden.example`). Seluruh komunikasi server opsional diarahkan ke `deiden-sync` self-hosted.
2. **Rust-Native Execution Performance:** Eksekusi graph automasi, typing jitter (`human_typing.rs`), mouse hold tremor (`human_hold.rs`), enkripsi (`vault.rs`, `sync/encryption.rs`), dan pemrosesan SQLite/LevelDB berjalan native di Rust tanpa runtime Node/Python tambahan di sidecar.
3. **Secret-by-Reference (Indirection) di Batas MCP:** AI melalui MCP hanya menyusun, membaca, dan men-debug script memakai token simbolik (`{{secrets.password}}`, `{{totp.code}}`, `{{vars.email}}`). Nilai asli di-resolve lokal di Rust saat eksekusi dan selalu di-redact dari log, trace eksekusi, screenshot DOM text, maupun output MCP.
4. **Engine-Agnostic Automation:** Script Builder tidak mengikat diri pada Wayfern atau Camoufox secara terpisah. Seluruh aksi browser dipetakan melalui trait `AutomationDriver` sehingga satu script yang sama dapat berjalan di desktop Wayfern (CDP) maupun mobile/cross-OS Camoufox (Marionette).
5. **Backward Compatibility & Testability:** Setiap tahap tetap menjaga kompatibilitas kontrak `deiden-sync`, mengikuti aturan `e2e/coverage-map.mjs` untuk setiap Tauri command baru, serta mencakup unit test Rust + JS dan skema i18n di seluruh locale (`src/i18n/locales/*.json`).

---

## 4. Urutan Eksekusi & Ketergantungan Tahap

```mermaid
flowchart LR
  T1["Tahap 1: Local Visual Script Builder + MCP"] --> T2["Tahap 2: Cross-OS (Camoufox) + Real-Device Pool"]
  T1 --> T5["Tahap 5: Profile Audit & Self-Host Sync"]
  T2 --> T3["Tahap 3: Dolphin Anty Import/Export"]
  T3 --> T4["Tahap 4: Native Transfer (.deidenpack + deiden-sync)"]
  T4 --> T5
```

- **Tahap 1** adalah fondasi paling kritis karena langsung memenuhi tujuan utama (AI via MCP membuat & men-debug script visual yang reusable across profiles) dan menghilangkan ketergantungan cloud pada `recipes.rs`.
- **Tahap 2** menyelesaikan Camoufox Phase 2.2–2.4 sehingga Script Builder langsung punya cakupan Cross-OS tanpa gate + Real-Device Fingerprint Pool.
- **Tahap 3** membuka pintu migrasi pengguna Dolphin Anty (termasuk mengimpor cookies, proxy, tags, dan profil ke engine Tahap 2).
- **Tahap 4** memanfaatkan format profil & secret sealing yang matang untuk transfer akun CPA/marketplace yang aman.
- **Tahap 5** menyatukan jejak audit dari edit profil, eksekusi script (Tahap 1), impor (Tahap 3), dan transfer (Tahap 4) ke local store + `deiden-sync`.
