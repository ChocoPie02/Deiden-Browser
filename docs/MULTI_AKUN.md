# Multi-akun + multi-persona dengan Deiden Browser

Panduan praktis untuk operasikan 20–80 akun sosmed dengan fork ini. Asumsi:
host desktop (Windows/macOS/Linux), engine Wayfern untuk desktop persona,
engine Camoufox untuk mobile persona (iOS/Android) — Camoufox adapter masih
dalam development, lihat §Mobile persona.

## Arsitektur persona untuk 50 akun

Distribusi target (realistic population mix):

| Persona cluster | Jumlah | Engine | Cara create |
|---|---|---|---|
| Desktop Windows Chrome | 15 | Wayfern native | Template A |
| Desktop macOS Chrome   | 10 | Wayfern cross-OS* | Template B |
| Desktop Linux Chrome   | 5  | Wayfern cross-OS* | Template C |
| Mobile Android Chrome  | 15 | Camoufox (TBD)    | Template D |
| Mobile iOS Safari      | 5  | Camoufox (TBD)    | Template E |

\* Cross-OS = butuh Wayfern token legit (Opsi B — $99/bulan Donut Pro sekali)
atau binary patch (Opsi B di pesan sebelumnya). Tanpa dua itu, hanya template
yang **match host OS kamu** yang akan work di engine Wayfern.

Jika host kamu **Windows**: template A full work, B/C akan gagal di
`WAYFERN_CROSS_OS_REQUIRES_PLAN`. Semua akun jadi Windows-persona — masih
viable untuk <50 akun dengan variety internal (lihat §3).

## 1. Setup residential proxy

Prasyarat mutlak. Wajib satu residential proxy sticky per profile. Vendor
yang masuk akal untuk Indonesia:

| Vendor | Harga | Catatan |
|---|---|---|
| IPRoyal Residential | $7/GB | Pay-as-you-go, sticky 1h, pool global |
| Smartproxy | $8/GB | Minimum $8/mo |
| Bright Data | $5.88/GB | Enterprise tier, butuh minimum $500/mo di plan reguler; ada paket starter |
| Soax | $7/GB | Decent untuk SEA region |

Estimasi: 50 akun × ~500 MB/bulan = ~25 GB = **$150–200/bulan**.

Import ke Deiden:

1. Dapat kredensial proxy list dari vendor (biasanya format `host:port:user:pass`
   dengan `-session-xxxxx` untuk sticky).
2. Di Deiden → Settings → Proxies → **Import**.
3. Paste list. Deiden auto-parse & auto-check latency.
4. Kasih tag `cluster-a`, `cluster-b` untuk grouping.

## 2. Bikin template

### Template A: Desktop Windows Chrome

Di Deiden: tombol **+ Profile** → set WayfernConfig berikut → **Save as template**:

```json
{
  "os": "windows",
  "randomize_fingerprint_on_launch": true,
  "block_webrtc": false,
  "webrtc_mode": "tcp_only",
  "block_webgl": false,
  "restore_session": true,
  "screen_min_width": 1366,
  "screen_max_width": 2560,
  "screen_min_height": 768,
  "screen_max_height": 1440
}
```

Set `TemplateSettings` di UI template dialog:

- `name_prefix`: `IG-Win-` (nanti auto-numbering: IG-Win-01, IG-Win-02, …)
- `proxy_ids`: pilih 15 proxy dengan tag `cluster-a`
- `tags`: `["ig", "desktop", "win"]`
- `group_id`: optional, untuk grouping di table view
- `dns_blocklist`: `ads` (block tracker CDN)

### Template B & C (cross-OS, butuh Wayfern token)

Sama seperti A tapi `os: "macos"` atau `os: "linux"`. Hanya work kalau kamu
punya salah satu dari:

- Akun Donut Pro aktif (saat generate), atau
- Wayfern binary ter-patch (belum di-automate di fork ini).

Setelah fingerprint ter-generate dan ter-cache di `profile.wayfern_config.fingerprint`,
profile itu tidak perlu token lagi untuk launch berikutnya — fingerprint
sudah fixed per profile.

### Template D & E (mobile, Camoufox)

Belum tersedia di fork ini. Scaffold Camoufox engine ada di Phase 2 plan
(lihat BRAND_NOTES.md §Phase 2 Camoufox integration).

## 3. Bulk create

Dari template A, bikin 15 profile sekaligus:

- Di Deiden → Templates → klik template A → **Create N profiles** → `15`.
- Deiden auto-distribute 1 proxy per profile (karena `proxy_ids` di-set).
- Setiap profile dapat `identity_id` unik → fingerprint di-generate sekali
  di launch pertama, lalu cached permanent.

Lewat Tauri command (kalau mau script):

```typescript
import { invoke } from "@tauri-apps/api/core";

await invoke("bulk_create_profiles", {
  templateId: "<template-A-id>",
  count: 15,
});
```

Lewat MCP (kalau mau dari AI agent):

```json
{
  "tool": "create_from_template",
  "template_id": "<template-A-id>",
  "name": "IG-Win",
  "count": 15
}
```

## 4. Variety internal di satu cluster OS

Kalau kamu stuck di satu host OS, variety bisa datang dari field-field ini
(Wayfern random-ize semua ini otomatis saat `randomize_fingerprint_on_launch: true`):

- Chrome version: 128 / 129 / 130 / 131 / 132
- `hardwareConcurrency`: 4 / 6 / 8 / 12 / 16
- `deviceMemory`: 4 / 8 / 16 / 32
- Screen size: 1366×768 / 1600×900 / 1920×1080 / 2560×1440 / 3840×2160
- `devicePixelRatio`: 1.0 / 1.25 / 1.5 / 2.0
- WebGL vendor/renderer: Intel UHD 620/630/770, NVIDIA GTX 1650/2060/3060, AMD RX 580/6600
- Canvas noise seed: unik per profile
- Audio sample rate noise: unik per profile
- Font list: variasi Chrome default + system fonts
- Language order: `en-US,en`, `id-ID,id,en`, `en-GB,en`, `en-US,id-ID`
- Timezone: dari proxy exit (auto by Wayfern)

Untuk 50 akun, product dari variasi di atas = jutaan kombinasi unik.

## 5. Warm-up protocol

Jangan langsung spam register/login. Flow sehat:

| Hari | Aksi |
|---|---|
| 1 | Launch 5 profile saja. Browse YouTube, Wikipedia, lokal news ~15 menit. Idle. Close. |
| 2 | 5 profile lain. Open Gmail sekali, visit IG login page tapi JANGAN login. Scroll explore IG (logged out). |
| 3 | Masing-masing profile dari hari 1-2, login ke Google. Idle 10 menit. |
| 4 | Register akun IG satu per satu dari Google OAuth. Isi profile data minimal. |
| 5+ | Mulai follow 5-10 akun relevan/hari. Jangan lebih. |

Ini bukan feature browser — ini **disiplin operasional**. Tanpa warm-up,
browser anti-detect terbaik di dunia pun gagal.

## 6. Anti-link operasional

Tiga kebocoran paling umum yang membuat cluster 50 akun langsung linked:

1. **Email/HP reuse**: 50 akun × 50 email + 50 HP unik. Vendor:
   - Email: SimpleLogin ($30/thn unlimited alias), atau domain sendiri + catchall
   - SMS: SMS-Activate ($0.5–2/verifikasi IG)

2. **Payment method**: kalau akun butuh billing (misal boost post), **jangan** pakai
   kartu sama. Pakai Jenius Flex/Flip Virtual Card (bisa bikin 10+ VCN).

3. **Behavioral pattern**: semua akun aktif jam yang sama = linked. Spread
   waktu aktivitas. Deiden sudah support `launch_hook` per profile — bisa
   schedule tiap profile buka di jam berbeda.

## 7. Sync backup ritme

- Enable sync untuk tiap profile → auto-upload ke bucket self-host.
- Kalau laptop hilang/rusak, install Deiden di laptop baru, login self-host
  dengan Server URL + Sync Token yang sama, pull semua profile back.
- Backup frequency tergantung aktivitas; default: setiap close browser.
