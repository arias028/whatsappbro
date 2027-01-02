# Lyrics Sync Pipeline — Kondisi Saat Ini & Rencana Perbaikan

Dokumen ini dibuat untuk **review teknis** terkait sistem sinkronisasi lirik otomatis antara client **WhatsappBro (`wamusic`)** dan backend **LocalTools (`https://api-tool.ariasdev.id`)**.

---

## 1. Masalah Utama yang Ditemukan

1. **Overlap antar baris (baris `i` belum selesai, baris `i+1` sudah mulai)**
   - Terjadi saat sweep kata baris atas masih berjalan padahal baris bawah sudah mulai aktif/putih.
   - Terjadi baik pada data provider pihak ketiga (`LyricsPlus` / Enhanced LRC) maupun hasil generator `LocalTools` sendiri.
   - Contoh nyata dari hasil `LocalTools` pada lagu *Katresnan* (`Doe08-cUxmQ`):
     ```text
     [00:21.76] <00:21.76>Saben <00:22.16>wayah <00:22.56>mapan <00:22.96>turu <00:23.36>tansah
     [00:22.96] <00:22.96>Tansah <00:24.36>kelingan <00:25.38>esem <00:26.08>lan <00:26.24>guyumu <00:27.56>sayang
     ```
     Kata terakhir baris 1 (`tansah` = `00:23.36`) melewati awal baris 2 (`Tansah` = `00:22.96`).
2. **Durasi kata terakhir / baris meleset pada jeda musik (instrumental gap)**
   - Contoh pada `Doe08-cUxmQ`:
     ```text
     [00:47.48] <00:47.48>Sayang... <00:58.86>crito <01:00.26>tresnone <01:01.66>akdewe
     ```
     Ada jeda 11 detik di dalam satu baris antara `Sayang...` dan `crito`.
3. **Baris pengulangan reff terlewat (skip)**
   - Lagu seperti *Katresnan* (durasi `5:15`) hanya memiliki 19 baris di tab `YouTube Music` (sampai `02:21`).
   - Loop pencocokan ulang saat ini menggunakan threshold kaku (`sc >= 0.50`) dan `rep_cursor += 3`, sehingga beberapa baris reff kedua/ketiga (`03:28` – `04:27`) terlewati.
4. **Tidak ada validasi / hard invariant pada timestamp**
   - Baik di generator backend maupun di parser client (`parse_lrc`), tidak ada penegakan wajib agar:
     - `line[i].start < line[i+1].start`
     - `word[k].start < word[k+1].start`
     - `line[i].end <= line[i+1].start` (untuk lirik non-duet/single-voice)
     - `word[k].end <= word[k+1].start`
     - `word[-1].end <= line[i].end <= line[i+1].start`
5. **Alignment masih berbasis heuristic ASR + fuzzy matching, bukan forced alignment**
   - Whisper mentranskripsikan audio secara bebas terlebih dahulu, lalu hasilnya dicocokkan secara greedy ke teks lirik asli. Kesalahan ejaan bahasa daerah (Jawa/dangdut) atau musik pengiring keras langsung menggeser timing.

---

## 2. Arsitektur & Implementasi Saat Ini

### 2.1 Komponen

| Layer | File | Peran |
|---|---|---|
| Client — API & Provider | `music/src/lyrics.rs` | Definisi `Provider::LocalToolsSynced` (`"LocalTools"`), `LOCALTOOLS_API = "https://api-tool.ariasdev.id"`, `fetch_localtools_sync`, `start_localtools_sync`, `poll_localtools_sync`. |
| Client — Parser LRC | `music/src/lyrics/parsers.rs` | `parse_lrc()` memparsing format Enhanced LRC (`[mm:ss.xx] <mm:ss.xx>kata`) menjadi `Line` dan `Vec<Part>`. |
| Client — Backend Worker | `music/src/backend/worker.rs` | Selalu mengecek cache S3 `LocalTools` via GET ringan untuk setiap lagu; menjalankan task async `Req::SyncLyrics` dan polling status tiap `1.5s`. |
| Client — Pemilihan Sumber | `music/src/ui/lyric_prefs.rs` | `choose()` otomatis memprioritaskan sumber paling sync (`Sync::Word > Sync::Line > Sync::None`), lalu fallback ke urutan `self.order` kecuali ada pin manual. |
| Client — UI | `music/src/ui/nowplaying/lyrics_panel.rs` | Tombol `Sync lyrics` / `Retry sync` pada lirik plain + tombol `Re-sync lyrics` (`force: true`) di menu `⋯ → Lyrics options`. |
| Backend — Router | `LocalTools/backend/app/routers/lyrics.py` | `GET /api/v1/lyrics/{video_id}`, `GET /api/v1/lyrics/status/{video_id}`, `POST /api/v1/lyrics/sync` (mendukung `force: bool`). |
| Backend — Service | `LocalTools/backend/app/services/lyrics_sync_service.py` | Download audio (`yt-dlp`), decode 16 kHz mono f32 (`ffmpeg`), transkripsi GPU (`faster-whisper` `large-v3-turbo`, `cuda/float16`, `word_timestamps=True`, `vad_filter=False`), alignment ke Enhanced LRC, simpan ke S3 (`{S3_PREFIX}/lyrics/{video_id}.lrc`). |

### 2.2 Alur Data Saat Ini

```text
User buka lagu di WhatsappBro
  │
  ├── Fetch paralel: LyricsPlus, Better Lyrics, LRCLib, YouTube Music, dll.
  ├── Cek GET https://api-tool.ariasdev.id/api/v1/lyrics/{video_id} (S3 cache)
  └── lyric_prefs.choose() memilih sumber paling sync (Word > Line > None)

User klik "Sync lyrics" atau "Re-sync lyrics" (force=true)
  │
  ├── Ambil `plain_lyrics`:
  │     - Sync lyrics   : baris lirik yang sedang tampil
  │     - Re-sync lyrics: prioritas YouTube Music plain, fallback sumber non-kosong pertama
  ├── POST /api/v1/lyrics/sync { video_id, plain_lyrics, title, artist, duration_ms, force }
  └── Backend worker thread:
        1. Cek S3 cache (lewati jika force=true)
        2. Download audio via yt-dlp (--remote-components ejs:github + --js-runtimes node)
        3. Decode audio → 16 kHz mono float32 via ffmpeg (imageio-ffmpeg)
        4. Transkripsi via faster-whisper large-v3-turbo (GPU RTX 3050 float16, word_timestamps=True)
        5. Alignment greedy forward-monotonic + fuzzy matching (_word_sim / SequenceMatcher)
        6. Loop pencocokan ulang jika masih ada vokal > 10s setelah baris terakhir plain_lyrics
        7. Output Enhanced LRC (`[mm:ss.xx] <mm:ss.xx>kata`) → Upload ke S3
```

### 2.3 Akar Masalah Spesifik di Kode Saat Ini

1. **`_format_enhanced_line()` di `lyrics_sync_service.py` tidak punya batas atas `hard_end` (`next_line_start`)**:
   - `line_end = max(line_start + 0.4 * n, line_end)` memaksa akhir baris melewati awal baris berikutnya jika barisnya panjang.
   - `end_t = max(ts[l_i] + 0.35 * (n - l_i), line_end)` mendorong timestamp kata terakhir melewati `next_line_start`.
   - `if ts[i] <= ts[i - 1]: ts[i] = ts[i - 1] + 0.08` bisa mendorong kata melewati `next_line_start` tanpa clamp balik.
   - Hanya menyimpan `word.start` (data `word.end` dari Whisper dibuang).
2. **`parse_lrc()` di `music/src/lyrics/parsers.rs` memperbolehkan overlap antar baris**:
   ```rust
   if !a.parts.is_empty() {
       let mut c = next_start;
       for f in &a.parts {
           c = c.max(f.start);
       }
       let last = a.parts.last_mut().unwrap();
       last.dur = (next_start - last.start).max(0);
       a.dur = (c - a.start).max(0);
   }
   ```
   - Jika ada `f.start > next_start`, `a.dur` justru diperpanjang melewati `next_start`.
   - `Part` sebelum elemen terakhir tidak di-clamp agar `f.start + f.dur <= next_start`.
   - Artinya meskipun bug ini diperbaiki di backend `LocalTools`, sumber pihak ketiga seperti `LyricsPlus` tetap bisa menyebabkan dua baris aktif bersamaan.
3. **Alignment greedy lokal rentan error berantai**:
   - Sekali `cursor` meloncat terlalu jauh (atau tertahan pada kata pendek berulang seperti `"sing"`, `"lan"`, `"aku"`), baris sesudahnya kehilangan jendela pencarian yang tepat.
4. **Loop pengulangan reff (`rep_cursor`) terlalu kasar**:
   - Threshold statis `0.50` dan langkah lompat `rep_cursor += 3` mudah melewatkan bait yang ejaan transkripsi Whisper-nya sedikit berbeda.
5. **Tidak ada pemisahan vokal & tidak ada metadata kualitas**:
   - Musik dangdut/koplo (kendang, bass, melodi) ikut masuk ke Whisper.
   - Hasil S3 hanya menyimpan string `.lrc` mentah tanpa `version`, `method`, `coverage`, atau `confidence`.

---

## 3. Invariant Timing yang Wajib Ditegakkan

Untuk lirik *single-voice* (selain duet `v1`/`v2` atau background vocal `bg: true`), semua sumber lirik — baik dari `LocalTools` maupun provider pihak ketiga — wajib memenuhi invariant berikut:

1. **Monotonicity baris**:
   $$L_i.\text{start} < L_{i+1}.\text{start}$$
2. **Non-overlap baris (aturan utama yang diminta)**:
   $$L_i.\text{end} \le L_{i+1}.\text{start}$$
   Dengan opsi gap napas kecil (mis. `LINE_END_GAP = 0.05s` atau `50 ms` bila ruang mencukupi).
3. **Bounded word timestamps di dalam baris**:
   $$L_i.\text{start} \le W_{i,0}.\text{start} < W_{i,1}.\text{start} < \dots < W_{i,n-1}.\text{start} \le W_{i,n-1}.\text{end} \le L_i.\text{end} \le L_{i+1}.\text{start}$$
4. **Non-overlap kata berurutan**:
   $$W_{i,k}.\text{end} \le W_{i,k+1}.\text{start}$$
5. **Minimum durasi masuk akal**:
   - Setiap kata minimal `40–60 ms` jika ruang baris mencukupi; jika ruang antar baris sempit, distribusikan secara **proporsional (compress)** di dalam rentang `[L_i.start, L_{i+1}.start]`, **bukan** mendorong keluar melewati `L_{i+1}.start`.

---

## 4. Rencana Perbaikan Bertahap (Prioritas & Detail Implementasi)

### Phase 1 — Quick Win & Hard Guarantee (Wajib, Risiko Rendah)

#### 1A. Hard clamp di Client (`music/src/lyrics/parsers.rs` — `parse_lrc()`)
Menjaga tampilan karaoke dari overlap untuk **semua** sumber (`LocalTools`, `LyricsPlus`, `Musixmatch`, dll.).

Aturan yang ditambahkan pada loop normalisasi baris `l`:
- Tentukan batas keras `hard_end = next_start` (kecuali jika ada `bg` / agent berbeda).
- Untuk baris `l` yang memiliki `parts` (non-`bg`):
  - Jika ada `part.start >= hard_end`, clamp atau redistribusi ulang semua `part` dalam baris `l` secara proporsional ke dalam rentang `[a.start, hard_end]` sehingga tidak ada satupun kata yang melewati `hard_end`.
  - Pastikan untuk setiap kata `k`:
    - `parts[k].end = parts[k].start + parts[k].dur`
    - Jika `parts[k].end > next_part_or_hard_end`, set `parts[k].dur = (limit - parts[k].start).max(0)`.
  - Terakhir, paksa `a.dur = (hard_end - a.start).max(0)`.

> **Catatan untuk reviewer**: apakah clamp ini sebaiknya diterapkan untuk semua provider di `parse_lrc()`, atau hanya di renderer (`karaoke`), atau keduanya?
> - Rekomendasi: **di parser (`parse_lrc`)** supaya konsisten secara data, sambil tetap menyisakan dukungan overlap hanya untuk `bg: true` / `agent` berbeda (duet).

#### 1B. Hard clamp & pakai `word.end` di Backend (`lyrics_sync_service.py`)
1. Ubah struktur kata dari `(start, end, word)` yang saat ini dibuang `end`-nya menjadi tetap menyimpan `word.end`.
2. Ubah signature `_format_enhanced_line(line, line_start, hard_end, raw_word_ts)`:
   - **Hapus** semua aturan `max(line_start + 0.4 * n, line_end)` yang melampaui `hard_end`.
   - Setelah seluruh kata mendapat timestamp `[t_0, ..., t_{n-1}]`:
     - Jika ada kata yang `< line_start` atau `>= hard_end`, lakukan **clamp + proportional re-spread** di dalam `[line_start, hard_end - MIN_TAIL_MS]`.
     - Gunakan langkah minimal adaptif `step = min(0.08, max(0.02, avail / max(1, n)))` agar tidak pernah mendorong melewati `hard_end`.
3. Tambahkan **final sanity validator** `_validate_lrc_entries(entries)` sebelum upload ke S3:
   - Assert/clamp seluruh invariant di Bagian 3.
   - Buang atau perbaiki baris kosong / timestamp mundur.

#### 1C. Batasi jeda instrumental di dalam satu baris
- Jika jarak antara dua kata berurutan dalam satu baris `> 2.5s` (seperti `Sayang... <00:58.86>crito`), cek apakah seharusnya:
  - Kata pertama memang di-stretch (`Sayang...` vokal panjang), sehingga timestamp `crito` tetap benar tapi kata pertama diberi durasi wajar, **bukan** menyebar kata tengah ke jeda kosong.
  - Interpolasi kata yang belum cocok tidak boleh melewati gap hening Whisper (`> 1.5s`).

---

### Phase 2 — Upgrade Algoritma Alignment (Akurasi Tinggi)

#### 2A. Ganti Greedy Matching dengan Global Dynamic Programming (Sequence Alignment)
Masalah greedy: satu salah tebak awal menggeser `cursor` selamanya.

**Solusi**: gunakan **banded Needleman–Wunsch / Viterbi DP** antara:
- `L = [line_0, line_1, ..., line_{M-1}]` (atau token lirik `T_0..T_{P-1}`)
- `A = [word_0, word_1, ..., word_{N-1}]` (kata hasil Whisper)

Fungsi skor:
- `match(t, w) = word_sim(t, w) - 0.55` (positif jika mirip ≥ 0.55, negatif jika tidak)
- `skip_lyric` penalty: kecil (Whisper boleh melewatkan kata/suku kata tertentu)
- `skip_asr` penalty: kecil (Whisper boleh menyisipkan kata ad-lib / halusinasi)
- Constraint wajib: jalur optimal bersifat **strictly non-decreasing** dalam indeks waktu.

#### 2B. Deteksi Pengulangan Reff (Repeated Chorus / Section Detection)
Untuk lagu yang `plain_lyrics`-nya terpotong (seperti *Katresnan*):
1. Jalankan alignment DP untuk bait pertama `plain_lyrics` (`0..last_aligned_word`).
2. Cek sisa audio: jika masih ada `>= 3` segmen Whisper / `>= 10s` vokal setelah `last_aligned_word`:
   - Pecah sisa ASR words per **Whisper segment** (bukan sliding window fixed `cursor += 3`).
   - Untuk tiap segmen Whisper, cari baris terbaik di `plain_lyrics` menggunakan `_line_sim` dengan threshold bertingkat (prioritaskan urutan berlanjut `prev_line_idx + 1` dengan bonus +0.12 — karena reff hampir selalu berurutan!).
   - Jika suatu segmen tidak cocok dengan `plain_lyrics` (mis. ad-lib / bait baru yang tidak ada di tab lirik), lewati atau fallback ke teks Whisper yang difilter (opsional, perlu konfirmasi reviewer).

#### 2C. Perbaiki Download Audio (Hilangkan Ketergantungan `yt-dlp` jika memungkinkan)
- Saat ini backend masih mengunduh audio via `yt-dlp` (sempat kena HTTP `403` pada strategi default sebelum fallback ke `--remote-components ejs:github`).
- **Perbaikan**: client `wamusic` sudah punya stream audio aktif (URL / bytes dari `innertube`). Kirim `audio_url` (jika tidak IP-locked) atau pertimbangkan fallback upload audio terkompresi/Opus kecil dari client jika `yt-dlp` gagal.

---

### Phase 3 — Pipeline Audio & Metadata "High-End" (Opsional / Jangka Panjang)

1. **Vocal Stem Separation sebelum Alignment** (mis. `demucs` / `htdemucs` di RTX 3050):
   - Memisahkan vokal dari kendang/bass/gitar dangdut.
   - Meningkatkan akurasi deteksi onset kata secara signifikan, terutama saat instrumen keras.
   - Tradeoff: menambah waktu proses ±10–25 detik per lagu di RTX 3050 dan dependensi model tambahan (~80–300 MB).
2. **True Forced Alignment (`stable-ts` / `ctc-forced-aligner` / MMS)**:
   - Alih-alih ASR bebas lalu dicocokkan ke teks, model forced alignment langsung menghitung probabilitas posisi tiap karakter/kata `plain_lyrics` pada spektrogram vokal.
   - Sangat kuat untuk bahasa Jawa/Indonesia karena tidak bergantung pada tebakan ejaan ASR.
   - Tradeoff: butuh `torch` + `torchaudio` yang kompatibel dengan Python di venv backend (catatan: venv saat ini menggunakan **Python 3.14.7**, perlu cek ketersediaan wheel `torch`/`torchaudio` atau buat venv khusus Python 3.11/3.12).
3. **Skema S3 JSON v2 (Metadata + End Timestamps eksplisit)**:
   - Format Enhanced LRC hanya menyimpan `start`, tidak menyimpan `end`.
   - Opsi: simpan sidecar metadata `{prefix}/lyrics/{video_id}.meta.json` atau format v2 JSON:
     ```json
     {
       "version": 2,
       "video_id": "Doe08-cUxmQ",
       "method": "whisper-large-v3-turbo+dp-v2",
       "duration_ms": 315360,
       "coverage_ratio": 0.94,
       "matched_lines": 28,
       "total_lines": 32,
       "lrc": "...",
       "lines": [
         {
           "start_ms": 21760,
           "end_ms": 23500,
           "text": "Saben wayah mapan turu tansah",
           "words": [
             { "start_ms": 21760, "end_ms": 22120, "text": "Saben" }
           ]
         }
       ]
     }
     ```
   - Keuntungan:
     - Client tetap backward-compatible dengan `.lrc` lama.
     - Bisa memicu re-sync otomatis atau menampilkan indikator kualitas (mis. jika `coverage_ratio < 0.70`).
     - Mendukung `end_ms` eksplisit per kata sehingga efek sapuan putih berhenti tepat saat vokalis selesai bernyanyi (tidak melar sampai baris berikutnya).

---

## 5. Rencana Verifikasi & Regression Testing

1. **Unit Test Invariant (Python & Rust)**
   - Python (`pytest`): uji `_validate_lrc_entries()` dan `_format_enhanced_line()` dengan kasus ekstrem:
     - Baris sangat panjang (12+ kata) dalam durasi 1.5 detik → harus tetap `word[-1].end <= next_line_start`.
     - Dua kata dengan timestamp sama dari Whisper → tidak boleh melebihi `next_line_start`.
     - Lagu dengan jeda instrumental 10+ detik di tengah baris.
     - Lagu dengan 2–3 kali pengulangan reff.
   - Rust (`cargo test`): uji `parse_lrc()` dengan input LRC yang sengaja overlap (seperti `Doe08-cUxmQ` versi lama) → pastikan hasil `Line` dan `Part` selalu memenuhi `part.start + part.dur <= next_line.start` dan `line.start + line.dur <= next_line.start`.
2. **Golden Test Songs**
   - `Doe08-cUxmQ` (*Katresnan* — Jawa/dangdut, 5:15, lirik YouTube Music terpotong di tengah).
   - `oPslvGYu8pg` (*Tresno Liyane 2* — perbandingan referensi dengan `LyricsPlus`).
   - 1 lagu pop Indonesia bertempo lambat + 1 lagu cepat (uji durasi kata pendek vs panjang).
3. **Metrik yang Dicatat**
   - `overlap_violations`: **wajib = 0** (hard fail jika > 0).
   - `line_coverage`: rasio baris yang ter-match langsung oleh ASR/aligner.
   - `audio_coverage`: `(last_lyric_end / song_duration)` — deteksi dini kasus lirik berhenti di tengah lagu.
   - `median_abs_error_ms`: dibandingkan terhadap ground truth / `LyricsPlus` pada sampel lagu.

---

## 6. Pertanyaan Terbuka untuk Senior Reviewer

1. **Apakah non-overlap `end(line[i]) <= start(line[i+1])` diberlakukan keras untuk semua sumber di `parse_lrc()`**, atau hanya untuk hasil `LocalTools`? (Saat ini `LyricsPlus` pun terbukti bisa overlap.)
2. **Handling lirik yang tidak lengkap di `plain_lyrics`** (mis. YouTube Music hanya punya 19 baris dari 5:15 lagu):
   - Apakah cukup mengulang baris dari `plain_lyrics` yang cocok dengan segmen Whisper, atau boleh menambahkan teks Whisper jika ada bait baru yang tidak ada di `plain_lyrics`?
3. **Perlu migrasi ke format JSON v2 dengan `end_ms` eksplisit**, atau cukup tetap Enhanced LRC (`<mm:ss.xx>`) yang di-clamp keras?
4. **Untuk Phase 3 (Forced Alignment)**: apakah layak menyiapkan venv terpisah Python 3.11/3.12 untuk `torch` + `stable-ts`/`ctc-forced-aligner` + `demucs`, atau cukup optimasi `faster-whisper large-v3-turbo` + DP global + stem separation dulu?
5. **Batas toleransi jeda antar kata di dalam satu baris**: jika ada jeda > 2.5 detik di dalam satu baris, apakah kata sebelumnya dibiarkan stretch penuh atau diberi `end_ms` agar efek putih berhenti lebih cepat?
