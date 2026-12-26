<p align="center">
  <img src="assets/logo.png" alt="ZRagy Logo" width="340" />
</p>

<h1 align="center">ZRagy</h1>

<p align="center">
  <a href="README.md">English</a> | <strong>Bahasa Indonesia</strong>
</p>

<p align="center">
  <strong>ZRagy</strong> adalah plugin <em>clean-room</em> Pure Rust (<code>std</code>-only, tanpa crate eksternal) untuk <strong>Antigravity Desktop</strong> (macOS, Linux, Windows) dan <strong>Antigravity ZR (Android)</strong>, menghubungkan kuota Gemini Web terpisah (Free, Pro, atau Ultra) dengan percakapan yang terikat dan tetap saling terhubung di kedua sisi.
</p>

<p align="center">
  <a href="https://github.com/zamallrock/zragy/releases/latest"><img src="https://img.shields.io/github/v/release/zamallrock/zragy?label=release&color=6D28D9" alt="Latest release"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-std--only-B7410E?logo=rust&logoColor=white" alt="Pure Rust (std-only)"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/dependencies-0%20crates-16A34A" alt="Zero external crates"></a>
  <img src="https://img.shields.io/badge/Desktop%20%2B%20Android-compatible-0E7490" alt="Desktop and Android">
  <a href="https://zamallrock.github.io/zragy/"><img src="https://img.shields.io/badge/docs-GitHub%20Pages-690AAE?logo=githubpages&logoColor=white" alt="ZRagy Docs"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache%202.0-FBBF24" alt="Apache 2.0 License"></a>
</p>

---

## Mengapa ZRagy?

<img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/mascot-smirk.webp?v=1.3.5-zr" alt="ZRagy Mascot" align="right" width="112" />

- **Kuota Gemini Web terpisah (`0` token Antigravity):** Gemini Web dan Antigravity memakai kumpulan kuota yang benar-benar terpisah. Chat harian, tanya jawab, pencarian web, dan diskusi dokumen/file berjalan langsung di kuota Gemini Web lewat `zragy-hook` (`/agent` dengan fallback `/app`), sehingga token Antigravity lokal tetap utuh untuk coding, build, dan tes (dan tetap jalan meski kuota Antigravity lokal habis).
- **Percakapan terikat 1-ke-1 & tersinkron 2 arah (dengan Auto-Handoff):** Setiap chat Antigravity diikat 1-ke-1 ke satu percakapan Gemini Web (`c_xxx`) dengan sinkronisasi delta berpenanda (`last_synced_step_index`). Kedua sisi tetap berada di thread yang sama: tugas coding lokal (`@local`, path file, `git`, `cargo`, slash command bawaan, atau permintaan edit santai) diserahkan ke Antigravity Lokal tanpa perlu mematikan `/zragy-off`, lalu chat biasa berikutnya langsung lanjut di thread Gemini Web yang sama.
- **Model dinamis sesuai akun, analisis file & failover multi-akun:** Menyinkronkan perintah `/zragy-<model>` secara dinamis dari akun Google aktif (Free, Pro, atau Ultra), mendukung upload file multimodal hingga `25 MB` (gambar, PDF, Word/Excel/PowerPoint/ODF/RTF, video, kode), serta pindah/failover otomatis antar akun saat HTTP `429`.
- **Clean-room Pure Rust (`std`-only):** Tiga binary native kecil hasil strip (`zragy`, `zragy-hook`, `zragy-mcp`) yang dibangun murni dengan standard library Rust tanpa crate eksternal.

<details>
<summary><strong>Bukti log engine Antigravity (0 token Antigravity pada chat biasa ZRagy)</strong></summary>

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/zero-token-proof.png?v=1.3.5-zr" alt="Bukti log transcript.jsonl Antigravity: 0 token Antigravity pada chat biasa ZRagy vs Auto-Handoff Lokal" width="100%" />
</p>

- **Chat biasa ZRagy (`0` token Antigravity):** `zragy-hook` berjalan di fase `PreInvocation`, mengirim pesan langsung ke Gemini Web, menyuntikkan balasan lewat `metadata.user_markdown`, lalu mengembalikan `"terminationBehavior": "terminate"` sebelum LLM Antigravity dipanggil (`model: null`, tanpa `PLANNER_RESPONSE`).
- **Kapan token lokal tetap terpakai:** Hanya saat `@local` / Auto-Handoff (edit file, `git`, terminal) ketika `terminate` bernilai `false`, atau `/zragy-veo` (jembatan ringan `flash_lite` MCP). Pesan obrolan biasa berikutnya langsung kembali ke `0` token Antigravity.
</details>

## Instalasi & Login

### Antigravity Desktop (macOS, Linux, Windows)

1. **Instal:**
   ```bash
   agy plugin install https://github.com/zamallrock/zragy
   ```
2. **Setup:** Di **Windows**, jalankan `/zragy-setup` sekali (atau `scripts\zragy-setup.cmd`) untuk mengunduh `zragy-windows-x86_64.zip` dan mengatur `hooks.json` / `mcp_config.json` agar langsung menjalankan file `.exe` native, lalu restart Antigravity Desktop. Di **macOS / Linux**, `scripts/zragy-run.sh` mengunduh binary native siap pakai secara otomatis (atau mengompilasi lokal bila `cargo` tersedia).
3. **Login & multi-akun:** Jalankan `/zragy-login` untuk masuk lewat jendela browser terisolasi per akun (loopback CDP, dengan refresh `--headless=new` dan fallback `/zragy-login /path/to/cookies.txt`). Ulangi untuk menambah akun lain, ganti lewat `zragy_account` atau `~/.config/zragy/bin/zragy account use <email>`, dan keluar dengan `/zragy-logout`.

### Antigravity ZR (Android)

Paket ARM64 Android dikelola terpisah di [antigravity-android-zr-plugins](https://github.com/zamallrock/antigravity-android-zr-plugins):

1. Buka **Plugins > Marketplace > Built for Antigravity ZR**, lalu ketuk **Add** pada **ZRagy** (binary ARM64 siap pakai, tanpa root, tanpa unduhan tambahan).
2. Buka **Settings > Application ZR > ZRagy (Gemini Web)**, lalu ketuk **+ Add Gemini Web Account** untuk login lewat WebView bawaan (kredensial disimpan dengan izin `0600` dan daftar model disinkronkan otomatis; impor `cookies.txt` tersedia sebagai fallback).
3. Ketuk baris akun untuk berpindah secara instan (titik hijau = aktif, failover otomatis saat HTTP `429`). Opsional: aktifkan **Auto-enable on new chats** (`initialNumSteps <= 3`, tetap menghormati `/zragy-off`).

## Cara Kerja Chat & Auto-Handoff

Aktifkan ZRagy sekali per chat dengan `/zragy` (auto-best) atau `/zragy-<model>` (misalnya `/zragy-neon`).

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/chat-handoff-desktop.png" alt="Chat Desktop ZRagy: Tanpa Handoff vs Dengan Auto-Handoff" width="100%" />
</p>

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/chat-handoff-android.png" alt="Chat Android ZRagy: Tanpa Handoff vs Dengan Auto-Handoff" width="600" />
</p>

| Penanda Balasan di Chat | Eksekutor | Kuota Terpakai | Status Relay Sesudahnya |
| :--- | :--- | :--- | :--- |
| Diakhiri `> [ZRagy \| model \| /agent \| 0 Antigravity tokens]` | **Gemini Web** | Kuota Gemini Web (`0` token Antigravity) | Tetap **ON** |
| Diakhiri `> [ZRagy \| banana \| mcp]` atau `> [ZRagy \| veo \| mcp]` | **Gemini Web (MCP)** | Kuota media Gemini Web + jembatan ringan `flash_lite` | Tetap **ON** |
| Tanpa footer + tool lokal (`@local` / path file / Auto-Handoff) | **Antigravity Lokal** | Kuota Antigravity | Tetap **ON** (chat biasa berikutnya kembali ke Gemini Web) |
| Tanpa footer setelah `/zragy-off` | **Antigravity Lokal** | Kuota Antigravity | **OFF** (tetap lokal sampai `/zragy` diaktifkan lagi) |

## Slash Commands & Penyimpanan

### Perintah Inti Relay & Akun

| Perintah | Fungsi |
| :--- | :--- |
| `/zragy-setup` | **Khusus Desktop Windows.** Unduh `zragy-windows-x86_64.zip` dan atur hook/MCP `.exe` langsung. |
| `/zragy-login` | **Khusus Desktop.** Login lewat jendela browser terisolasi (atau path `cookies.txt`) dan sinkronkan model. |
| `/zragy` | Aktifkan relay Gemini Web dengan `auto-best` (tier tertinggi yang tersedia). |
| `/zragy-<slug>` | Perintah model dinamis sesuai akun aktif (contoh: `auto`, `helium`, `neon`, `carbon`, `deep-think`, `ultra`). Model yang tidak tersedia dihapus otomatis saat ganti akun. |
| `@local <prompt>` | Lewati ZRagy untuk satu giliran dan jalankan langsung di Antigravity Lokal sambil menjaga relay tetap ON. |
| `/zragy-status` | Tampilkan status ON/OFF, `Direct 0-token`, model, akun aktif, dukungan `/agent`, transport terakhir, hitungan harian, ikatan thread, dan delta belum tersinkron (0 token lokal). |
| `/zragy-off` | Matikan relay segera dan kembali ke Antigravity lokal (ikatan thread Gemini Web tetap disimpan). |
| `/zragy-reset` | Hapus ID thread Gemini Web yang terikat dan majukan `last_synced_step_index` agar sesi baru bersih (0 token lokal). |
| `/zragy-logout` | **Khusus Desktop.** Keluarkan akun aktif (atau `<email>` / `all`), hapus profilnya, beralih ke akun cadangan bila ada, dan sinkronkan ulang model. |

### Perintah Media Opsional

Fitur tambahan ini bersifat opsional dan hanya aktif bila kamu memanggilnya secara eksplisit:

- `/zragy-banana`: buat/edit gambar opsional lewat Gemini Web (`FEATURE_MODE_IMAGE_GENERATION = 14`, preview langsung 0-token di chat).
- `/zragy-veo` (alias `/zragy-video`): buat video `720p` MP4 opsional lewat Gemini Web (`FEATURE_MODE_VIDEO_GENERATION = 11`, poster + tautan preview).
- `/zragy save` (`1..N` atau `all`): salin media preview opsional dari `~/.config/zragy/cache/previews/` ke `Pictures/ZRagy/` atau `Movies/ZRagy/` (0 token lokal).

### Lokasi Penyimpanan

| Data | Path Desktop | Path Android |
| :--- | :--- | :--- |
| Konfigurasi, akun, ikatan relay | `~/.config/zragy/` | `$HOME/.config/zragy/` |
| Profil browser Desktop | `~/.config/zragy/profiles/<email>/` | Tidak berlaku (Android memakai WebView) |
| Cache preview opsional (maks 40 file) | `~/.config/zragy/cache/previews/` | `$HOME/.config/zragy/cache/previews/` |
| Gambar opsional tersimpan (`/zragy save`) | `~/Pictures/ZRagy/` | `/storage/emulated/0/Pictures/ZRagy/` |
| Video opsional tersimpan (`/zragy save`) | `~/Movies/ZRagy/` | `/storage/emulated/0/Movies/ZRagy/` |

## Keamanan & Pemecahan Masalah

- **Riwayat Gemini Web:** Prompt, file yang diunggah, dan media yang dihasilkan saat ZRagy aktif tersimpan di riwayat Gemini Web akun Google kamu (`https://gemini.google.com/app`) sesuai pengaturan Aktivitas Aplikasi Gemini. Hindari mengirim rahasia penting.
- **Proteksi upload & unduhan:** `upload_file` memeriksa symlink dan memblokir file sensitif (`.env`, `.netrc`, `hosts.yml`, `cookies.txt`, `.keystore`, `.jks`, `.pem`, `.key`, `.pass`, `.kdbx`, `~/.config/zragy/`, `~/.ssh/`, `~/.keys/`). Unduhan media hanya mengizinkan domain `https://` Google terverifikasi dengan redirect HTTPS saja (`max-redirs = 5`) dan cookie minimal.
- **Keamanan kredensial & catatan sesi:** Direktori memakai izin `0700` dan file `0600` (penulisan atomik, proteksi symlink), cookie dikirim ke `curl` hanya melalui stdin (`--config -`), dan ZRagy memanfaatkan sesi pribadi Gemini Web (dengan refresh `RotateCookies`) bukan API berbayar. Patuhi Ketentuan Layanan Google dan jangan pernah commit `~/.config/zragy/accounts/`.
- **Perbaikan cepat:**
  - *Daftar model tidak sesuai akun aktif:* Jalankan `zragy sync` atau `zragy sync-skills` (atau ketuk baris akun di Settings Android).
  - *Error sesi atau HTTP 403:* Segarkan sesi lewat `/zragy-login` (Desktop) atau login ulang WebView (Android).
  - *Video Veo opsional masih `pending`:* Jalankan `zragy veo-fetch <conversation_id>` (atau panggil `zragy_generate_video` dengan `conversation_id`).
  - *Auto Mode aktif di chat yang tidak diinginkan:* Jalankan `/zragy-off` di chat itu (mengunci `explicit_off = true`) atau matikan Auto Mode di Settings.

<details>
<summary><strong>Referensi Developer: Binary, 9 MCP Tools, CLI & Build dari Source</strong></summary>

### Arsitektur & Binary

| Binary | Peran |
| :--- | :--- |
| `zragy` | CLI untuk status, sinkronisasi model/skill, chat, riwayat, konfigurasi, akun, dan utilitas media opsional. |
| `zragy-hook` | Hook `PreInvocation` (timeout `180s`) yang mengeluarkan protojson ketat dengan debounce `invocationNum == 0`, pengaman subagent/wakeup, relay langsung 0-token (`ZRAGY_HOOK_DIRECT=0` menonaktifkan mode langsung), Hybrid Auto-Handoff, sinkronisasi delta 2 arah, dan perintah lokal 0-token. |
| `zragy-mcp` | Server stdio MCP JSON-RPC 2.0 dengan 9 tool. |

### MCP Tools (9)

| Tool | Fungsi |
| :--- | :--- |
| `zragy_relay_chat` | Chat, pencarian web, atau upload Vision/file multimodal (`files: [...]`) dengan `feature_mode` opsional dan failover `429`. |
| `zragy_history` | Daftar (`list`), baca (`read`), atau ikat (`bind`) percakapan `c_xxx` Gemini Web. |
| `zragy_model` | Daftar (`list`), atur default (`set`), atau sinkronkan model dan skill dinamis (`sync`). |
| `zragy_account` | Daftar (`list`), pindah (`use`), hapus (`remove`), atau login Desktop (`login`, `cookies_path` opsional). |
| `zragy_status` | Kembalikan ringkasan status JSON untuk sesi aktif. |
| `zragy_task_start` | Jalankan kueri Gemini Web mandiri tanpa mengubah status relay chat aktif. |
| `zragy_task_status` | Cek metadata ikatan untuk session key mandiri. |
| `zragy_generate_image` | Buat/edit gambar opsional **Nano Banana 3** (`prompt`, `aspect_ratio`, `files`, `session_key`). |
| `zragy_generate_video` | Buat video opsional **Google Veo** (`prompt`, `files`, `conversation_id`, `wait_secs`). |

### Referensi CLI

```bash
zragy version
zragy status
zragy login
zragy login --cookies /path/to/cookies.txt --email you@gmail.com
zragy sync
zragy sync-skills

# Chat dan analisis file multimodal
zragy chat "Jelaskan cara kerja async Rust"
zragy chat --file /path/to/photo.png "Jelaskan gambar ini"

# Riwayat, konfigurasi, dan akun
zragy history list
zragy history read c_xxxxxxxxxxxxxxxx
zragy config set default-relay true
zragy config set default-model auto-best
zragy account list
zragy account use you@gmail.com
zragy account remove you@gmail.com
zragy account import-cookies /path/to/cookies.txt --email you@gmail.com

# Utilitas media opsional
zragy banana "Emblem neon ungu minimalis"
zragy veo "Logo neon ungu berputar perlahan di ruang angkasa"
zragy veo-fetch c_xxxxxxxxxxxxxxxx --wait 60
zragy save latest all
```

### Build dari Source

Kebutuhan: Rust (`rustc` / `cargo`), Python 3, dan `curl`. Tanpa crate eksternal.

```bash
git clone https://github.com/zamallrock/zragy.git
cd zragy
# Di Android saat /storage/emulated/0 bersifat noexec:
# export CARGO_TARGET_DIR="$PREFIX/tmp/zragy-target"
cargo test && cargo build --release && python3 pack_plugin.py
```

Tambahkan `--stage dist/zragy-plugin` ke `pack_plugin.py` untuk instalasi offline `agy plugin install ./dist/zragy-plugin`.

</details>

## Lisensi

Copyright 2026 zamallrock. Berlisensi [Apache License 2.0](LICENSE).
