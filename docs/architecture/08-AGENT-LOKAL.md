# Agent lokal: mesin agent sendiri untuk Fury (Fase 8)

**Status:** disetujui 2026-12-09 (user: "Endpoint kompatibel OpenAI dan lokal dahulu, lalu siapkan rencana ke depan untuk kunci Anthropic").
**Acuan:** [06-RENCANA-EKSEKUSI](06-RENCANA-EKSEKUSI.md) · [07-ENGINE-FURY](07-ENGINE-FURY.md)

## Masalah

Agent tasks (chat agent, routine, batch) di Donut/Wayfern bergantung pada dua hal yang tidak ada di fork ini:

1. **Mesin agent di dalam binari Wayfern.** `src-tauri/src/agent_tasks/engine.rs` hanya membuka socket CDP ke browser. Semua langkah agent (`Wayfern.agentStart`, `agentStep`, `agentFinished`, `agentApproval`, `agentHostCall`, dan seterusnya) dikerjakan oleh Wayfern sendiri, memakai kredit cloud Wayfern. Fury tidak punya domain `Wayfern.*`. Karena itu agent tasks dibatasi ke profil Wayfern (`workspace.tsx`, kolom Agent di tabel, `agentIntroProfile`).
2. **Cloud Deiden.** Routine, run, jadwal, kredit, token agent, webhook dan entitlement `agent` dibaca dari cloud (`cloud.rs`, `integrations.rs`, `token.rs`, `cloud_auth`). URL-nya masih placeholder `api.deiden.example`, jadi di fork ini fitur itu tidak pernah aktif.

## Keputusan

Deiden menjalankan mesin agentnya sendiri, di dalam proses app, untuk semua engine Chromium (Fury, dan Wayfern selama masih ada). Model AI dipanggil langsung dari app memakai konfigurasi milik user.

- **Tahap pertama:** endpoint **kompatibel OpenAI** (`POST {base_url}/chat/completions` dengan `tools`). Ini mencakup OpenAI, OpenRouter, Groq, Together, LM Studio, vLLM dan **Ollama lokal** (`http://127.0.0.1:11434/v1`, tanpa kunci).
- **Tahap kedua:** **kunci API Anthropic** (Messages API dengan tool use). Rinciannya ada di bagian akhir dokumen ini.

## Bentuk solusi

Jalur yang sudah teruji dipakai ulang: `mock.rs` (khusus e2e) membuktikan bahwa seluruh agent tasks bisa berjalan dengan `EngineLink` di dalam proses yang menjawab protokol `Wayfern.agent*` dan memancarkan event lewat `super::on_engine_event`. Mesin lokal mengganti skrip palsu itu dengan loop model AI. Semua lapisan di atasnya (chat, batch, riwayat, approval, host call, playbook, memori) tetap dipakai tanpa diubah.

```
UI agent ──► agent_tasks (chat/batch/host/…) ──► EngineLink
                                                    │
                       ┌────────────────────────────┴───────────────┐
                       │ Wayfern: socket CDP (engine.rs, lama)      │
                       │ Lokal:   local_engine.rs (baru)            │
                       │   loop: model ⇄ alat browser (CDP Fury)    │
                       └────────────────────────────────────────────┘
```

### Loop agent (`agent_tasks/local_engine.rs`)

1. `agentStart {taskId, prompt, startUrl, autonomy, maxCredits, logins, host}` menyiapkan percakapan: system prompt (`prompt.rs` + aturan alat) dan pesan user. Kalau ada `startUrl`, mulai dengan `navigate`.
2. Di setiap putaran:
   - Kirim riwayat dan daftar alat ke model.
   - Satu tool call menjadi satu `agentStep`: `act` untuk aksi, `observe` untuk hasil baca, `think` untuk teks model.
   - `agentCredits` diisi jumlah token, dengan 1 kredit = 1.000 token.
3. Alat yang tersedia, semuanya fungsi `mcp_server::agent_*` yang sudah memakai fallback halaman di Fury:
   - `perceive` (ringkas, dipotong supaya muat di konteks);
   - `click` (locator);
   - `type` (locator, teks, `{{secrets.*}}` diselesaikan di app dan tidak pernah dikirim ke model);
   - `navigate`, `scroll`, `press_key`, `extract` (extract_structured), `wait`;
   - `ask_user` menjadi `agentApproval`, `call_host` menjadi `agentHostCall` (hanya untuk tugas chat), dan `finish {result}`.
4. **Otonomi:** di mode yang meminta persetujuan, aksi berisiko (submit form, pembelian, hapus) diubah jadi `agentApproval`, lalu loop menunggu `agentAnswer`.
5. **Kontrol:** `agentControl` pause/resume/stop/steer. Steer berarti pesan user disisipkan ke riwayat. `agentMessage` adalah follow-up yang melanjutkan riwayat tugas terakhir.
6. **Batas:** ada jumlah langkah maksimum, `maxCredits` sebagai batas token (`budget`), batas waktu per alat, dan model yang 3 kali berturut-turut menjawab tanpa tool call dianggap selesai dengan teksnya. Hasil akhirnya `agentFinished {status: done|failed|stopped|budget, result, error, creditsUsed}`.
7. **Privasi:** isi halaman hanya dikirim ke endpoint yang dipilih user. Nilai field password dan secret tidak pernah masuk ke riwayat model (perceive sudah menyembunyikan field yang dilindungi). Log hanya mencatat id, jumlah langkah dan token, tanpa URL dan teks.

### Penyedia model (`agent_tasks/llm/`)

- Trait `ChatModel { async fn complete(&self, messages, tools) -> Reply }`, dengan `Reply = { text, tool_calls[], usage }`.
- `openai.rs`: `/chat/completions`, `tool_choice: "auto"`, dukungan `stream: false`, retry 429/5xx dengan backoff, timeout 120 detik.
- Pengaturan `AgentModelSettings { provider: "openai_compatible", base_url, model, api_key }`. Kunci disegel memakai `vault::seal` (file terpisah, sama seperti `profile_secrets`) dan tidak pernah dikirim ke frontend. Frontend hanya menerima `has_key`.
- Perintah Tauri: `get_agent_model_settings`, `save_agent_model_settings`, `test_agent_model` (satu panggilan kecil dengan satu alat, untuk memastikan model mendukung tool calling).

### Penyimpanan lokal (tanpa cloud)

`cloud.rs` diberi cabang lokal, sama seperti cabang `mock::active()` yang sudah ada, kalau tidak ada sesi cloud:

- **Routine dan run:** `agent_routines.json` dan `agent_runs/<routine>.json` di folder data app.
- **Jadwal:** `schedule.rs` sudah mengklaim jadwal yang jatuh tempo selama app terbuka. Versi lokal menghitung `next_fire` sendiri.
- **Kredit:** pemakaian token dicatat per hari. Tidak ada saldo; batas datang dari `maxCredits` dan batas harian opsional di pengaturan.
- **Token agent dan entitlement:** tidak dipakai. `ensure_entitled` lulus kalau model lokal sudah dikonfigurasi.
- **Webhook dan langganan** (`integrations.rs`): ditunda, karena butuh server publik. Tombolnya disembunyikan di mode lokal.

### UI

- Settings: bagian baru "Model AI agent" berisi base URL, model, kunci (opsional), tombol Uji, dan preset (OpenAI, OpenRouter, Ollama lokal, LM Studio).
- Agent page, kolom Agent dan tugas pertama menerima profil Fury, dengan filter `isAgentProfile` yang sama dengan synchronizer.
- Pesan error baru (kode backend dan terjemahan di 11 bahasa): `AGENT_MODEL_NOT_CONFIGURED`, `AGENT_MODEL_UNREACHABLE`, `AGENT_MODEL_NO_TOOLS`, `AGENT_MODEL_REFUSED`.

## Langkah (satu PR per langkah)

| Langkah | Isi |
|---|---|
| 8.1 | Pengaturan model + klien OpenAI-kompatibel + `test_agent_model` + UI Settings |
| 8.2 | `local_engine.rs`: loop, alat browser, approval, kontrol, follow-up; dipilih di `attach()` ketika browser tidak punya `Wayfern.agent*` atau ketika model lokal dipakai |
| 8.3 | Penyimpanan lokal routine/run/jadwal/pemakaian di `cloud.rs` |
| 8.4 | UI: agent untuk profil Fury, sembunyikan fitur yang butuh cloud di mode lokal |
| 8.5 | Uji nyata: Ollama lokal + satu endpoint cloud di Windows dengan Fury |
| 8.6 | Adaptor Anthropic (lihat di bawah) |

## Rencana ke depan: kunci Anthropic (8.6)

- **API:** `POST https://api.anthropic.com/v1/messages` dengan header `x-api-key`, `anthropic-version` dan `tools`. Bentuk tool use Anthropic (`tool_use` / `tool_result` sebagai content block) dipetakan ke `Reply` yang sama, jadi loop agent tidak berubah.
- **Model:** default ke model Claude terbaru yang mendukung tool use, dan bisa dipilih user. Daftar model dibaca dari `GET /v1/models`, jadi tidak ada nama model yang ditanam di kode.
- **Prompt caching:** system prompt dan definisi alat ditandai `cache_control`, karena keduanya sama di setiap langkah. Ini menurunkan biaya loop panjang.
- **Gambar halaman (opsional):** screenshot viewport sebagai content block `image`, untuk halaman yang sulit dibaca dari teks saja. Fitur ini bisa dimatikan.
- **Computer use:** tidak dipakai. Alat locator dan perceive sudah cukup dan lebih murah. Bisa dievaluasi ulang nanti.
- **Pengaturan:** `provider: "anthropic"` ditambahkan di bagian Settings yang sama, dengan kunci disegel seperti penyedia lain.
- **Uji:** test unit pemetaan pesan dan tool_use di sisi Rust dengan server palsu, lalu satu tugas nyata di Fury.

## Risiko

- **Model lokal kecil sering salah memakai alat.** Mitigasinya: daftar alat dibuat ringkas, perceive dipotong, dan `test_agent_model` menolak model tanpa tool calling.
- **Biaya token di loop panjang.** Mitigasinya: batas langkah, `maxCredits`, dan ringkasan perceive.
- **Situs yang mendeteksi skrip halaman (fallback Fury).** Untuk sementara sama dengan alat MCP. Masalah ini hilang begitu Fury punya domain native.
