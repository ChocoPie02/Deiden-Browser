# Tahap 4: Native Profile Transfer (CPA / Marketplace)

**Tujuan Tahap 4:** Menghadirkan fitur transfer profil tingkat lanjut untuk jual-beli akun CPA/marketplace maupun serah terima klien melalui dua mekanisme: **(1) Encrypted Marketplace Bundle (`.deidenpack`)** yang portabel dan aman dikirim via Telegram/marketplace, serta **(2) Self-Hosted One-Time Transfer Claim** melalui server `deiden-sync`.

---

## 1. Kondisi Saat Ini & Gap yang Diselesaikan

1. `src-tauri/src/profile/portable.rs` saat ini sudah memiliki fitur dasar ekspor/impor `.zip` (`export_profile`, `preview_profile_archive`, `import_profile_archive`):
   - Membawa `manifest.json` + `profile.json` + `data/` (pruned caches).
   - Sengaja menghapus `id`, `proxy_id`, `vpn_id`, `group_id`, `created_by_*`.
   - Menolak menyertakan `data/` jika `password_protected == true`.
   - Tidak menyertakan kredensial proxy, kunci TOTP (`profile_totp.rs` terkunci per-install di `vault.key`), per-profile secrets (Tahap 1), maupun enkripsi passphrase paket.
2. Untuk workflow **CPA / Marketplace (ala Dolphin Anty Native Transfer)**, penjual butuh:
   - Mengirim satu paket profil terenkripsi dengan **password/passphrase** yang disepakati dengan pembeli (atau lewat token klaim satu kali tanpa perlu upload manual file ratusan MB ke chat).
   - Kontrol granular apa saja yang ikut dikirim (termasuk proxy aktif, TOTP 2FA, catatan login, script warm-up terkait).

---

## 2. Mode 1: Encrypted Marketplace Bundle (`.deidenpack`)

Memperluas `profile/portable.rs` ke format versi 2 (`.deidenpack`) sambil menjaga pembacaan archive v1 (`.zip` lama) tetap kompatibel.

### 2.1 Struktur Paket `.deidenpack`

```text
archive.deidenpack (ZIP container)
├── manifest.json          # Metadata publik (format_version=2, browser, os, created_at, included_parts[], encrypted: true)
├── payload.enc            # Argon2id(passphrase, salt) -> AES-256-GCM ciphertext dari inner.tar.zst
└── signature.json         # Opsional: HMAC/checksum integritas + label penjual (bukan identitas mesin)
```

Di dalam `inner.tar.zst` (setelah dekripsi passphrase):
- `profile.json`: Konfigurasi `BrowserProfile` (termasuk `wayfern_config` / `camoufox_config`, `tags`, `note` bila diizinkan).
- `data/`: Direktori profil browser (`Default/` atau Firefox profile Camoufox) dengan cache dipangkas; **jika `password_protected = true` pada sumber**, data didekripsi terlebih dahulu di memori/staging dengan kunci lokal penjual lalu masuk ke `payload.enc` yang baru, sehingga pembeli bisa langsung membukanya!
- `proxy.json` *(opsional)*: Kredensial `ProxySettings` lengkap (host, port, type, username, password, `vless_uri`).
- `totp.json` *(opsional, warning eksplisit)*: Entri `TotpKey` yang di-unseal dari `profile_totp.rs` menggunakan `vault.key` pengirim, lalu **di-re-seal ulang di perangkat pembeli** saat impor.
- `secrets.json` *(opsional)*: Per-profile `{{secrets.*}}` milik Script Builder (Tahap 1) agar script yang dibundel tetap jalan di sisi pembeli.
- `scripts/` *(opsional)*: `ScriptGraph` JSON yang ditautkan ke profil tersebut.

### 2.2 Granular Export Toggles di UI

Saat seller klik **Transfer / Export Marketplace Pack**:
- `[x]` Browser Data & Cookies *(sessions tetap login)*
- `[x]` Fingerprint & Persona Config
- `[ ]` Proxy Settings & Credentials *(tampilkan badge peringatan jika berisi password proxy)*
- `[ ]` Profile Notes & Custom Fields
- `[ ]` 2FA / TOTP Keys & Profile Secrets *(wajib passphrase kuat; peringatan: kunci akan berpindah ke pembeli)*
- `[ ]` Attached Automation Scripts (`ScriptGraph`)
- `[x]` **Wipe Seller History / Local Machine IDs** (default aktif: bersihkan cache, `process_id`, `last_sync`, dan opsi wipe local browsing history sensitif sebelum bundling).

Saat buyer klik **Import `.deidenpack`**:
1. UI memanggil `preview_profile_archive` -> menampilkan `manifest.json` (apa saja komponen yang ada di paket, engine Wayfern/Camoufox, OS target) dan meminta passphrase.
2. Buyer memilih opsi konflik saat impor:
   - Buat proxy baru atau cocokkan dengan proxy lokal yang identik.
   - Pilih group/status tujuan.
   - Centang apakah `totp` & `secrets` langsung di-seal ke `vault.key` lokal buyer.
3. Impor selalu mencetak `profile_id` baru dan mencatat event `profile.transfer_in` di **Audit Log** (Tahap 5).

---

## 3. Mode 2: Self-Hosted One-Time Transfer Claim (`deiden-sync`)

Untuk pengiriman ukuran besar (50–500 MB per profil) atau handover antar anggota tim / buyer yang mengakses instance `deiden-sync` yang sama (atau bucket S3 presigned URL).

### 3.1 Alur Transfer via `deiden-sync`

```mermaid
sequenceDiagram
  participant Seller as Deiden (Seller)
  participant Sync as deiden-sync (/v1/transfers)
  participant S3 as S3 Storage
  participant Buyer as Deiden (Buyer)

  Seller->>Seller: Pack & Encrypt .deidenpack (dengan passphrase E2E)
  Seller->>Sync: POST /v1/transfers/init { size, sha256, ttl_hours, max_claims: 1 }
  Sync-->>Seller: { transfer_id, claim_code, upload_url (presigned S3 PUT) }
  Seller->>S3: PUT encrypted .deidenpack
  Seller->>Sync: POST /v1/transfers/{id}/ready
  Seller-->>Buyer: Kirim claim_code (+ passphrase terpisah via Telegram)
  Buyer->>Sync: POST /v1/transfers/claim { claim_code }
  Sync-->>Buyer: { transfer_id, download_url (presigned S3 GET), sha256 }
  Buyer->>S3: GET encrypted .deidenpack
  Buyer->>Buyer: Decrypt passphrase + Import + Auto-seal ke vault lokal
  Buyer->>Sync: POST /v1/transfers/{id}/ack (Hapus objek S3 jika max_claims tercapai)
```

### 3.2 Keamanan & Ketahanan Self-Host

- **Zero-Knowledge Server:** `deiden-sync` dan S3 hanya menyimpan blob `payload.enc` yang sudah dienkripsi di client seller dengan passphrase. Admin server `deiden-sync` maupun S3 tidak dapat membaca cookies, TOTP, atau password di dalam paket.
- **One-Time Claim + TTL:** `claim_code` (format ringkas mudah disalin, mis. `DTR-XXXX-XXXX-XXXX` dengan token acak 128-bit di balik lookup hash) otomatis kedaluwarsa setelah TTL (default 24 jam, maks 7 hari) dan otomatis dihapus dari S3 setelah `ack` dari buyer.
- **Bulk Transfer:** Mendukung pemilihan beberapa profil sekaligus (mis. jual 10 akun ter-bundel dalam 1 batch transfer claim).

---

## 4. MCP Support (Toolset `"profiles"`)

- `create_transfer_bundle`: Membuat `.deidenpack` terenkripsi dari daftar `profile_id` dengan toggle bagian yang disertakan (passphrase diberikan oleh user/env, tidak di-hardcode di prompt AI; MCP hanya mengembalikan path file output atau `claim_code`).
- `preview_transfer_bundle`: Membaca `manifest.json` untuk inspeksi sebelum impor.

---

## 5. Daftar File yang Akan Ditambah / Diubah

| Aksi | Path Target | Ringkasan |
|---|---|---|
| **Ubah** | `src-tauri/src/profile/portable.rs` | Upgrade ke v2 `.deidenpack` (Argon2id + AES-256-GCM + zstd), dukungan `password_protected` re-encryption, toggle proxy/TOTP/secrets/scripts |
| **Ubah** | `src-tauri/src/profile_totp.rs` | Tambah fungsi internal `export_for_transfer` & `import_from_transfer` (hanya dipanggil saat flag eksplisit user aktif) |
| **Baru** | `src-tauri/src/profile/transfer_remote.rs` | Client untuk `deiden-sync` `/v1/transfers/*` (upload, claim, ack, progress events) |
| **Baru** | `deiden-sync/src/transfers.rs` | Route `/v1/transfers/init`, `ready`, `claim`, `ack`, TTL garbage collection di S3 |
| **Ubah** | `deiden-sync/src/http.rs` | Daftarkan route `/v1/transfers/*` |
| **Ubah** | `src-tauri/src/lib.rs` & `e2e/coverage-map.mjs` | Command baru `export_marketplace_pack`, `create_transfer_claim`, `redeem_transfer_claim` |
| **Baru** | `src/components/transfer-profile-dialog.tsx` | UI wizard Seller (toggles + passphrase + mode file/claim link) & Buyer (claim code / file preview) |

---

## 6. Kriteria Selesai (Acceptance Criteria Tahap 4)

- [ ] Ekspor profil dengan `cookies + proxy + TOTP + secrets` ke `.deidenpack`, lalu impor di instance/data_dir Deiden lain yang bersih: TOTP menghasilkan kode valid, proxy terpasang, dan sesi browser tetap login.
- [ ] Paket gagal dibuka dengan passphrase salah (autentikasi AEAD gagal bersih tanpa korupsi data).
- [ ] Alur `init -> upload -> claim -> ack` pada `deiden-sync` berjalan end-to-end terhadap S3 (`rclone serve s3`), dan objek terhapus setelah claim selesai.
- [ ] `pnpm format && pnpm lint && pnpm test` serta `cd deiden-sync && cargo test` lulus.
