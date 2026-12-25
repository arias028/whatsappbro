# ArchiveTune Parity Plan for `wamusic` (`music/`)

Dokumen ini merangkum seluruh aspek di `wamusic` (`music/`) yang perlu disamakan dengan `ArchiveTune-main/`, mencakup **Backend & InnerTube API**, **Queue & Radio**, **Stream & Preload**, **Lyrics**, serta **UI, Menu, dan Penamaan Fitur**.

---

## 1. InnerTube API & Client Order

| Aspek | Kondisi `wamusic` Saat Ini | Target `ArchiveTune-main` | File Terkait |
| :--- | :--- | :--- | :--- |
| **Endpoint `next`** | `WEB_REMIX` (`music.youtube.com/youtubei/v1/next`) untuk radio; `ANDROID_VR` (`youtubei.googleapis.com/youtubei/v1/next`) untuk `album_queue`. | Konsisten memakai `YouTube.next(endpoint, continuation, followAutomixPreview)` dengan `WatchEndpoint(videoId, playlistId, params)`. | `music/src/ytmapi.rs`, `music/src/innertube.rs`, `music/src/ytm.rs` |
| **Stream Client Order** | `VISIONOS`, `ANDROID_VR`, `IOS`, `TVHTML5` dengan per-client cooldown. | Samakan urutan fallback client, header, dan cooldown dengan `YoutubeiStreamRepository.kt` (`buildStreamClientOrder`). | `music/src/innertube.rs` |
| **Album Songs** | `album_queue` via `ANDROID_VR`. | `YouTube.albumSongs(playlistId)` + lanjut ke `YouTubeAlbumRadio` saat antrean album berjalan. | `music/src/innertube.rs`, `music/src/ytm.rs` |

---

## 2. Queue, Radio & Autoplay

### 2.1. Album Radio (`YouTubeAlbumRadio`)
- **Masalah saat ini**: `wamusic` tidak memiliki *album radio* khusus. `top_up()` di `music/src/ui/playback.rs` hanya memicu `Req::AutoRadio` di lagu paling akhir (`queue.at_end()`) menggunakan `video_id` lagu terakhir (`RDAMVM{video_id}`).
- **Target ArchiveTune** (`YouTubeAlbumRadio.kt`):
  - Saat memutar album, gunakan `WatchEndpoint(playlistId = playlistId, params = "wAEB")`.
  - Muat lagu-lagu album terlebih dahulu (`albumSongs`), lalu panggil `YouTube.next(endpoint, continuation)` dan buang sejumlah `albumSongCount` item pertama (`drop(albumSongCount)`) untuk mendapatkan rekomendasi lanjutan yang relevan dengan album tersebut.
  - Tandai item lanjutan sebagai `recommended = true` dan dukung paging lewat `continuation`.

### 2.2. Song & Playlist Radio (`YouTubeQueue`)
- **Masalah saat ini**: `Worker::radio` di `music/src/backend/worker.rs` memfilter hasil `ytm::radio` dengan `recommend::user_radio` yang membuang semua item video (`!t.has_video()`). Untuk genre tertentu (mis. dangdut) yang banyak berupa *music video*, hasil tersisa sering `< RADIO_MIN` (4), sehingga jatuh ke fallback `up_next` atau `artist.top` yang kurang relevan.
- **Target ArchiveTune** (`YouTubeQueue.kt`):
  - Gunakan `YouTube.next(endpoint, continuation, followAutomixPreview)` secara langsung tanpa membuang rekomendasi utama hanya karena `has_video()`.
  - Simpan `continuation` token untuk *lazy-loading* halaman berikutnya (`hasNextPage()` / `nextPage()`).
  - Untuk playlist yang di-shuffle, ikuti pola `YouTubePlaylistShuffleQueue` (kecuali prefix `RD` yang tetap memakai `YouTubeQueue`).

### 2.3. Queue Chips
- **Target ArchiveTune**: Simpan dan tampilkan `queueChips` (`QueueChip`) dari respons `next` agar pengguna bisa memfilter mood/topik antrean langsung di tampilan Queue, sama seperti di `ArchiveTune`.

---

## 3. Stream Resolution, Preloading & Audio Engine

- **Preload Lagu Berikutnya**: Samakan perilaku `music/src/backend/worker.rs` (`Prefetch` / `StageNext`) dengan `NextStreamPreloader.kt` di `ArchiveTune-main` agar transisi antar lagu (termasuk hasil radio/album) mulus tanpa jeda.
- **Audio & Loudness**: Pertahankan normalisasi loudness (`loudnessDb` / `audioConfig`) dan crossfade/automix sesuai pengaturan playback.

---

## 4. Lyrics & Translations

- **Target ArchiveTune**: Samakan prioritas provider lirik (`YouTubeLyricsProvider.kt`, `YouTubeSubtitleLyricsProvider.kt`, dan provider eksternal) serta dukungan terjemahan/romanisasi lirik dengan `music/src/lyrics/`.

---

## 5. UI, Struktur Menu & Penamaan Fitur

Samakan struktur navigasi, penamaan menu, dan kontrol pemutar dengan `ArchiveTune-main`:
- **Navigasi Utama**: Home, Explore, Library (Songs, Artists, Albums, Playlists), Search.
- **Player & Queue**:
  - Tampilkan **Queue Chips** di atas daftar antrean.
  - Bedakan secara visual antara lagu dari sumber utama (album/playlist) dan lagu rekomendasi/radio (`recommended`).
  - Menu konteks lagu, album, artis, dan playlist (`YouTubeSongMenu`, `YouTubeAlbumMenu`, `YouTubeArtistMenu`, `YouTubePlaylistMenu`) disamakan opsi dan penamaannya (Play, Play Next, Add to Queue, Start Radio, Go to Artist/Album, Download, Share).
- **Settings**: Kelompokkan pengaturan mengikuti struktur `ArchiveTune` (Appearance, Content, Player & Audio, Storage, Privacy, About) dengan nilai default yang sama (termasuk `autoplay` aktif secara default).

---

## 6. Urutan Implementasi yang Disarankan

1. **Fase 1 — Queue & Radio Core**: Implementasikan `YouTubeAlbumRadio` (`playlistId` + `params = "wAEB"` + `drop(albumSongCount)`) dan perbaiki `Worker::radio` / `ytm::radio` agar tidak membuang rekomendasi relevan.
2. **Fase 2 — Continuation & Queue Chips**: Tambahkan dukungan `continuation` pada queue dan simpan `queueChips` dari respons `next`.
3. **Fase 3 — UI & Penamaan Menu**: Tambahkan UI Queue Chips, penanda lagu rekomendasi, serta samakan struktur menu & Settings dengan `ArchiveTune-main`.
4. **Fase 4 — Verifikasi**: Uji skenario putar album hingga habis, putar lagu dangdut/genre spesifik untuk mengecek relevansi lagu berikutnya, dan uji navigasi menu.
