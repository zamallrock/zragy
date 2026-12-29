<p align="center">
  <img src="assets/logo.png" alt="Logo ZRagy" width="340" />
</p>

<h1 align="center">ZRagy</h1>

<p align="center">
  <a href="README.md">English</a> | <strong>Bahasa Indonesia</strong>
</p>

<p align="center">
  <strong>ZRagy</strong> adalah plugin Pure Rust (<code>std</code>-only, 0 crate eksternal) untuk <strong>Antigravity Desktop</strong> (macOS, Linux, Windows) dan <strong>Antigravity ZR (Android)</strong>. Plugin ini mengarahkan chat harian ke kuota Gemini Web kamu (Free, Pro, atau Ultra) sambil menjaga tiap percakapan tetap tersinkron dalam satu thread di kedua sisi. Klien MCP stdio lain bisa menjalankan <code>zragy-mcp</code> secara mandiri.
</p>

<p align="center">
  <a href="https://github.com/zamallrock/zragy/releases/latest"><img src="https://img.shields.io/github/v/release/zamallrock/zragy?label=release&color=6D28D9" alt="Rilis terbaru"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-std--only-B7410E?logo=rust&logoColor=white" alt="Pure Rust (std-only)"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/dependencies-0%20crates-16A34A" alt="0 crate eksternal"></a>
  <img src="https://img.shields.io/badge/Desktop%20%2B%20Android-compatible-0E7490" alt="Desktop dan Android">
  <a href="https://zamallrock.github.io/zragy/"><img src="https://img.shields.io/badge/docs-GitHub%20Pages-690AAE?logo=githubpages&logoColor=white" alt="Dokumentasi ZRagy"></a>
  <a href="https://glama.ai/mcp/servers/zamallrock/zragy"><img src="https://glama.ai/mcp/servers/zamallrock/zragy/badges/score.svg" alt="Skor MCP Glama"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache%202.0-FBBF24" alt="Lisensi Apache 2.0"></a>
  <a href="https://www.tensorblock.co/mcp/servers/github-zamallrock-zragy-3c6e8f43"><img src="https://mcp-index.tensorblock.co/v1/servers/github-zamallrock-zragy-3c6e8f43/badge.svg" alt="Terindeks di TensorBlock MCP Index"></a>
</p>

---

## Kenapa Pakai ZRagy

<img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/mascot-smirk.webp" alt="Maskot ZRagy" align="right" width="112" />

- **Pakai kuota Gemini Web terpisah (0 token Antigravity):** Gemini Web dan Antigravity punya kuota sendiri-sendiri. Chat biasa, tanya jawab, pencarian web, dan diskusi file langsung lewat `zragy-hook` (`/agent` dengan fallback `/app`), jadi kuota Antigravity lokal tetap utuh untuk edit kode, build, dan tes. Saat kuota lokal habis pun chat biasa tetap jalan.
- **Satu thread di dua sisi, plus Auto-Handoff:** Tiap chat Antigravity terikat 1-ke-1 ke satu thread Gemini Web (`c_xxx`) dengan sinkronisasi delta `last_synced_step_index`. Kalau pesanmu butuh tool lokal (`@local`, path file, `git`, `cargo`, slash command bawaan, atau minta edit kode), eksekusi langsung pindah ke Antigravity Lokal tanpa perlu `/zragy-off`. Pesan biasa berikutnya balik lagi ke thread Gemini Web yang sama.
- **Model mengikuti akun, dukung file & multi-akun:** Command `/zragy-<model>` disinkronkan dari akun Google aktif kamu (Free, Pro, atau Ultra). Upload file mendukung gambar, PDF, dokumen Office/ODF/RTF, video, dan kode hingga `25 MB`. Kamu juga bisa menghubungkan beberapa akun pribadi dengan opsi fallback saat HTTP `429`.
- **Tiga binary Rust kecil:** `zragy`, `zragy-hook`, dan `zragy-mcp` dibangun hanya memakai standard library Rust tanpa dependensi crate luar.

<details>
<summary><strong>Bukti dari log engine Antigravity (0 token lokal pada chat biasa)</strong></summary>

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/zero-token-proof.png" alt="Bukti log transcript.jsonl Antigravity: 0 token Antigravity pada chat biasa ZRagy vs Auto-Handoff Lokal" width="100%" />
</p>

- Pada chat biasa (`0` token Antigravity), `zragy-hook` menangkap `PreInvocation`, mengirim prompt langsung ke Gemini Web, menampilkan balasan lewat `metadata.user_markdown`, lalu mengembalikan `"terminationBehavior": "terminate"` sebelum LLM Antigravity dipanggil (`model: null`, tanpa `PLANNER_RESPONSE`).
- Token lokal baru terpakai saat `@local` / Auto-Handoff (edit file, `git`, terminal) dengan `terminate: false`, atau saat memanggil `/zragy-veo` (lewat panggilan MCP `flash_lite`). Pesan biasa berikutnya langsung kembali ke `0` token lokal.
</details>

## Instalasi & Login

Plugin hook `PreInvocation` ini dibuat khusus untuk Antigravity Desktop dan Antigravity ZR (Android). Kalau kamu memakai klien MCP lain (Claude Desktop, Cursor, Windsurf), langsung ke bagian [MCP Mandiri (`mcpServers`)](#mcp-mandiri-mcpservers) di Referensi Developer di bawah.

### Antigravity Desktop (macOS, Linux, Windows)

1. Pasang plugin:
   ```bash
   agy plugin install https://github.com/zamallrock/zragy
   ```
2. Jalankan setup:
   - Di **Windows**, jalankan `/zragy-setup` sekali (atau `scripts\zragy-setup.cmd`) untuk mengunduh `zragy-windows-x86_64.zip` dan mengarahkan `hooks.json` / `mcp_config.json` ke binary `.exe` langsung, lalu restart Antigravity Desktop.
   - Di **macOS / Linux**, `scripts/zragy-run.sh` mengunduh binary prebuilt saat pertama dijalankan (atau build lokal kalau `cargo` tersedia).
3. Login dan cek status: jalankan `/zragy-login` untuk login di jendela browser terisolasi per akun (loopback CDP, refresh `--headless=new`, fallback `/zragy-login /path/to/cookies.txt`), lalu jalankan `/zragy-status` untuk memastikan akun dan daftar model sudah masuk. Ulangi `/zragy-login` untuk menambah akun pribadi lain, pindah akun lewat `zragy_account` atau `~/.config/zragy/bin/zragy account use <email>`, dan logout dengan `/zragy-logout`.

### Antigravity ZR (Android)

Paket ARM64 Android tersedia di [antigravity-android-zr-plugins](https://github.com/zamallrock/antigravity-android-zr-plugins):

1. Buka **Plugins > Marketplace > Built for Antigravity ZR**, lalu ketuk **Add** pada **ZRagy** (ARM64 siap pakai, tanpa root, tanpa unduhan tambahan).
2. Buka **Settings > Application ZR > ZRagy (Gemini Web)**, lalu ketuk **+ Add Gemini Web Account** untuk login lewat WebView bawaan (file kredensial `0600`, model otomatis sinkron, fallback impor `cookies.txt` juga tersedia).
3. Ketuk baris akun untuk pindah akun (titik hijau = aktif, fallback HTTP `429` opsional). Aktifkan **Auto-enable on new chats** kalau mau ZRagy langsung aktif di chat baru (`initialNumSteps <= 3`, tetap kalah oleh `/zragy-off`).

## Cara Kerja Chat & Auto-Handoff

Aktifkan ZRagy sekali per chat dengan `/zragy` (`auto-best`) atau pilih model spesifik seperti `/zragy-neon`.

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/chat-handoff-desktop.png" alt="Chat Desktop ZRagy: Tanpa Handoff vs Dengan Auto-Handoff" width="100%" />
</p>

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/chat-handoff-android.png" alt="Chat Android ZRagy: Tanpa Handoff vs Dengan Auto-Handoff" width="600" />
</p>

| Tanda di Balasan Chat | Yang Menjalankan | Kuota Dipakai | Status Relay Sesudahnya |
| :--- | :--- | :--- | :--- |
| Diakhiri `> [ZRagy \| model \| /agent \| 0 Antigravity tokens]` | **Gemini Web** | Gemini Web (`0` token Antigravity) | Tetap **ON** |
| Diakhiri `> [ZRagy \| banana \| mcp]` atau `> [ZRagy \| veo \| mcp]` | **Gemini Web (MCP)** | Kuota media Gemini Web + panggilan MCP `flash_lite` | Tetap **ON** |
| Tanpa footer + tool lokal (`@local` / path file / Auto-Handoff) | **Antigravity Lokal** | Antigravity | Tetap **ON** (chat biasa berikutnya balik ke Gemini Web) |
| Tanpa footer setelah `/zragy-off` | **Antigravity Lokal** | Antigravity | **OFF** (tetap lokal sampai `/zragy` dinyalakan lagi) |

## Slash Command & Penyimpanan

### Command Inti Relay & Akun

| Command | Fungsi |
| :--- | :--- |
| `/zragy-setup` | **Khusus Desktop Windows.** Unduh `zragy-windows-x86_64.zip` dan arahkan hook/MCP ke file `.exe`. |
| `/zragy-login` | **Khusus Desktop.** Login lewat profil browser terisolasi (atau path `cookies.txt`) lalu sinkronkan model. |
| `/zragy` | Nyalakan relay Gemini Web dengan `auto-best` (tier tertinggi di akun aktif). |
| `/zragy-<slug>` | Command model sesuai akun aktif (contoh: `auto`, `helium`, `neon`, `carbon`, `deep-think`, `ultra`). Slug lama ikut dibersihkan saat ganti akun. |
| `@local <prompt>` | Jalankan pesan itu saja di Antigravity Lokal; relay tetap ON. |
| `/zragy-status` | Cek status ON/OFF, `Direct 0-token`, model, akun aktif, dukungan `/agent`, transport terakhir, hitungan harian, thread terikat, dan delta yang belum disinkron (0 token lokal). |
| `/zragy-doctor [--network]` | Cek kondisi instalasi (manifest, hook, MCP, binary, izin file, context budget) pada 0 token lokal; tambah `--network` untuk tes sesi live. Di CLI tersedia juga `--json`. |
| `/zragy-off` | Matikan relay dan balik ke Antigravity lokal (ikatan thread Gemini Web tetap disimpan). |
| `/zragy-reset` | Lepas ID thread Gemini Web yang terikat dan majukan `last_synced_step_index` untuk mulai sesi bersih (0 token lokal). |
| `/zragy-logout` | **Khusus Desktop.** Logout akun aktif (atau `<email>` / `all`), hapus profil browser-nya, pindah ke akun cadangan kalau ada, lalu sinkron ulang model. |

### Command Media Opsional

Fitur ini cuma jalan kalau kamu memanggilnya sendiri:

- `/zragy-banana`: bikin atau edit gambar lewat Gemini Web (`FEATURE_MODE_IMAGE_GENERATION = 14`, preview langsung 0-token di chat).
- `/zragy-veo`: bikin video `720p` MP4 lewat Gemini Web (`FEATURE_MODE_VIDEO_GENERATION = 11`, poster + tautan preview). Di CLI, `zragy veo` maupun `zragy video` keduanya bisa dipakai.
- `/zragy save` (`1..N` atau `all`): salin preview dari `~/.config/zragy/cache/previews/` ke `Pictures/ZRagy/` atau `Movies/ZRagy/` (0 token lokal).

### Lokasi Penyimpanan

| Data | Path Desktop | Path Android |
| :--- | :--- | :--- |
| Konfigurasi, akun, ikatan relay | `~/.config/zragy/` | `$HOME/.config/zragy/` |
| Profil browser Desktop | `~/.config/zragy/profiles/<email>/` | Tidak ada (Android pakai WebView) |
| Cache preview opsional (maks 40 file) | `~/.config/zragy/cache/previews/` | `$HOME/.config/zragy/cache/previews/` |
| Gambar tersimpan (`/zragy save`) | `~/Pictures/ZRagy/` | `/storage/emulated/0/Pictures/ZRagy/` |
| Video tersimpan (`/zragy save`) | `~/Movies/ZRagy/` | `/storage/emulated/0/Movies/ZRagy/` |

## Keamanan & Pemecahan Masalah

- **Redaksi secret sebelum kirim:** Sebelum menyinkronkan `prior_context` atau `local_context` ke Gemini Web, `zragy-hook` otomatis menyensor blok private key PEM, token berawalan (`ghp_`, `AIza`, `ya29.`, `sk-`, `Bearer`), cookie sesi Google, dan pasangan `key=value` yang sensitif.
- **Isolasi ketat lintas akun:** Saat ganti akun (manual maupun saat failover HTTP `429`), ZRagy membuka thread baru di akun tujuan tanpa membawa konteks atau riwayat dari akun sebelumnya.
- **Blokir upload & batas unduhan:** `upload_file` memeriksa symlink dan menolak file kredensial Unix maupun Windows (`.env*`, `.netrc`, `_netrc`, `.git-credentials`, `.npmrc`, `.pypirc`, `hosts.yml`, `cookies*`, `Login Data`, `Local State`, `NTUSER.DAT`, `keychain.db`, `.gemini/config/config.json`, `.docker/config.json`, `.cargo/credentials*`, `credentials*`, `secrets.*`, `service-account.json`, `token.json`, `.keystore`, `.jks`, `.p12`, `.pfx`, `.p8`, `.pem`, `.key`, `.ovpn`, `.pass`, `.kdbx`, serta direktori `~/.config/zragy/`, `~/.ssh/`, dan `~/.keys/`). Unduhan media hanya menerima domain `https://` Google yang terverifikasi, redirect HTTPS saja (`max-redirs = 5`), dan cookie minimal.
- **Kredensial & riwayat Gemini Web:** Folder memakai izin `0700` dan file `0600` (tulis atomik, cek symlink). Cookie dikirim ke `curl` lewat stdin (`--config -`), dan sesi diperbarui via `RotateCookies`. Prompt serta file yang kamu kirim saat ZRagy aktif tersimpan di riwayat Gemini Web akun Google kamu (`https://gemini.google.com/app`), jadi hindari mengirim rahasia dan jangan pernah commit `~/.config/zragy/accounts/`. Baca [Disclaimer](#disclaimer) sebelum dipakai.
- **Solusi masalah umum:**
  - *Daftar model tidak sesuai akun aktif:* Jalankan `zragy sync` atau `zragy sync-skills` (atau ketuk baris akun di Settings Android).
  - *Balasan error generik HTTP 200 dari Gemini Web:* ZRagy otomatis coba ulang 1 kali (mengarahkan prompt gambar ke Nano Banana 3 tanpa menimpa thread teks utama, atau fallback ke `/app`).
  - *Sesi habis atau HTTP 403:* Login ulang lewat `/zragy-login` (Desktop) atau WebView (Android), atau jalankan `zragy refresh-cookies`.
  - *Video Veo masih `pending`:* Jalankan `zragy veo-fetch <conversation_id>` (atau panggil `zragy_generate_video` dengan `conversation_id`).
  - *Auto-enable aktif di chat yang tidak diinginkan:* Ketik `/zragy-off` di chat itu (`explicit_off = true`) atau matikan Auto-enable di Settings.

<details>
<summary><strong>Referensi Developer: Binary, 9 MCP Tools, CLI & Build dari Source</strong></summary>

### Arsitektur & Binary

| Binary | Peran |
| :--- | :--- |
| `zragy` | CLI untuk status, doctor, sinkron model/skill, chat, riwayat, konfigurasi, akun, dan media. |
| `zragy-hook` | Hook `PreInvocation` (timeout `180s`) dengan output protojson ketat, debounce `invocationNum == 0`, guard subagent/wakeup, relay 0-token langsung (`ZRAGY_HOOK_DIRECT=0` mematikannya), Auto-Handoff, sinkron delta, dan command lokal. |
| `zragy-mcp` | Server MCP stdio JSON-RPC 2.0 dengan 9 tool. |

### MCP Tools (9)

| Tool | Fungsi |
| :--- | :--- |
| `zragy_relay_chat` | Chat, pencarian web, atau upload file multimodal (`files: [...]`) dengan `feature_mode` opsional dan failover `429`. |
| `zragy_history` | Daftar (`list`), baca (`read`), atau ikat (`bind`) percakapan `c_xxx` Gemini Web. |
| `zragy_model` | Daftar (`list`), set default (`set`), atau sinkron model dan slash skill dinamis (`sync`). |
| `zragy_account` | Daftar (`list`), pindah (`use`), hapus (`remove`), atau login Desktop (`login`, `cookies_path` opsional). |
| `zragy_status` | Ringkasan status sesi dalam JSON (kirim `doctor: true` dan `network: true` opsional untuk diagnostik). |
| `zragy_task_start` | Jalankan kueri Gemini Web terpisah tanpa mengubah status relay chat aktif. |
| `zragy_task_status` | Cek metadata ikatan untuk session key mandiri. |
| `zragy_generate_image` | Bikin/edit gambar opsional Nano Banana 3 (`prompt`, `aspect_ratio`, `files`, `session_key`). |
| `zragy_generate_video` | Bikin video opsional Google Veo (`prompt`, `files`, `conversation_id`, `wait_secs`). |

### MCP Mandiri (`mcpServers`)

Antigravity otomatis mengatur `mcp_config.json` saat `agy plugin install`. Kalau mau menghubungkan `zragy-mcp` dari Claude Desktop, Cursor, Windsurf, atau host MCP stdio lain, login dulu sekali lewat `zragy login`, lalu arahkan config ke binary native (atau image dari `Dockerfile` di root repo):

```json
{
  "mcpServers": {
    "zragy": {
      "command": "/path/to/zragy-mcp",
      "args": []
    }
  }
}
```

Environment variable opsional: `ZRAGY_HOME` (ubah `~/.config/zragy`), `ZRAGY_BROWSER` (path Chromium kustom untuk login Desktop), `ZRAGY_MEDIA_DIR` / `ZRAGY_VIDEO_DIR` (folder simpan media kustom), dan `ZRAGY_HOOK_DIRECT=0` (matikan mode hook 0-token langsung di Antigravity).

### Referensi CLI

```bash
zragy version
zragy status
zragy doctor [--network] [--json]
zragy login
zragy login --cookies /path/to/cookies.txt --email you@gmail.com
zragy logout [<email>|all]
zragy refresh-cookies
zragy sync
zragy sync-skills

# Chat dan analisis file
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
zragy veo "Logo neon ungu berputar perlahan di ruang angkasa"   # alias: zragy video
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

## Direktori MCP Glama

<a href="https://glama.ai/mcp/servers/zamallrock/zragy">
  <img width="380" height="200" src="https://glama.ai/mcp/servers/zamallrock/zragy/badge" alt="Server MCP ZRagy" />
</a>

Lihat skema tool, cek kualitas live, dan metadata server di [Glama](https://glama.ai/mcp/servers/zamallrock/zragy).

## Disclaimer

<details>
<summary><strong>Baca Disclaimer (Proyek Tidak Resmi, Eksekusi Lokal, ToS &amp; Garansi)</strong></summary>

- **Proyek independen tidak resmi:** ZRagy adalah proyek komunitas open-source independen yang tidak resmi (*unofficial*), tidak berafiliasi dengan, tidak didukung oleh, dan tidak disponsori oleh Google. "Google" dan "Gemini" adalah merek dagang milik Google LLC.
- **Berjalan murni lokal:** ZRagy hanya berjalan lokal di perangkat pengguna memakai sesi login Gemini Web milik pengguna sendiri, bukan layanan *hosted*, proxy bersama, atau *reselling*.
- **Batas ekstensi standar Antigravity:** ZRagy hanya berintegrasi lewat antarmuka ekstensi standar Antigravity (`hooks`, `plugins`, `skills`, dan `MCP`). ZRagy tidak membaca atau memakai ulang token OAuth Antigravity, tidak mem-proxy model Antigravity ke luar, dan tidak memodifikasi runtime resmi Antigravity.
- **Risiko Terms of Service & kompatibilitas:** Karena ZRagy berinteraksi dengan antarmuka Gemini Web secara tidak resmi (bukan Gemini API resmi), perubahan di sisi layanan dapat memengaruhi kompatibilitas sewaktu-waktu. Kepatuhan terhadap Ketentuan Layanan Google serta segala risiko *rate limit*, verifikasi, atau pembatasan akun sepenuhnya menjadi tanggung jawab pengguna.
- **Tanpa garansi:** Perangkat lunak ini disediakan sebagaimana adanya (*as is*), tanpa garansi dalam bentuk apa pun, sesuai [Apache License 2.0](LICENSE).

</details>

## Lisensi

Copyright 2026 zamallrock. Berlisensi [Apache License 2.0](LICENSE).
