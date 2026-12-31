# Ruztpi Player (`rplay`)

Pemutar musik MP3 dan Ogg Vorbis serta video MP4 yang ringan untuk Raspberry Pi 1 (Alpine Linux, X11).

![Tampilan Ruztpi Player](docs/tampilan.png)

- Daftar putar, acak, ulang, geser posisi, volume.
- **Tambah...** menambah satu atau banyak lagu (Ctrl+klik, Shift+klik, Ctrl+A); **Folder...** menambah seluruh isi folder. Keduanya memakai dialog bersama Ruztpi.
- Daftar putar hanya berisi lagu yang Anda tambahkan.
- Judul dan artis dari tag ID3 atau Vorbis.
- Video MP4 (H.264) tampil di jendela sesuai bentuk videonya (paling besar 640x360, video potret lebih tinggi) dan diputar tegak menurut catatan rotasi dari ponsel. Di Raspberry Pi videonya diurai oleh chip video. Klik videonya untuk jeda, roda tetikus untuk volume, tutup jendelanya untuk berhenti.
- **YouTube** mencari video dengan kata kunci dan menampilkan 8 hasil, atau menerima tautan. Video yang dipilih diunduh 360p ke `~/Video` (atau `~/Media`), memasukkannya ke daftar putar, lalu memutarnya. Di Pi 1, video tutorial pendek butuh sekitar 2,5 menit.
- Satu jendela saja: `rplay lagu.mp3` saat pemutar sudah terbuka menambahkan lagu ke jendela itu.

## Tombol papan ketik

| Tombol | Fungsi |
|---|---|
| Spasi, `k` | putar atau jeda |
| `n`, `p`, `s` | berikutnya, sebelumnya, berhenti |
| Kiri, kanan, `j`, `l` | mundur atau maju 10 detik |
| `0` sampai `9` | loncat ke 0% sampai 90% |
| `f`, F11 | video layar penuh |
| `m` | bisukan |
| Atas, bawah, Enter | pilih dan putar |
| `+`, `-` | volume |
| `a`, `r` | acak, ulang |
| `y` | buka dari YouTube |
| `o`, `d` | tambah lagu, tambah folder |
| Delete | hapus dari daftar |
| Ctrl+Q | keluar |

Di jendela video: klik dua kali untuk layar penuh, `Esc` keluar dari layar penuh (sekali lagi menutup video), atas dan bawah untuk volume, Page Up dan Page Down untuk maju atau mundur 1 menit, Home untuk kembali ke awal.

## Kebutuhan

`libmpg123` dan `libvorbisfile` untuk membaca berkas, `aplay` (paket `alsa-utils`) untuk suara,
dan font DejaVu.

Video dan YouTube bersifat tambahan dan tidak ikut terpasang bersama pemutar. Saat pertama membuka video atau menekan **YouTube**, pemutar menawarkan **Aktifkan**: ia memasang paket `rplay-video` (sekitar 170 MB) setelah Anda memasukkan kata sandi. Cara lain:

```sh
sudo apk add rplay-video     # aktifkan
sudo apk del rplay-video     # matikan lagi
```

YouTube diambil dengan klien `visionos` milik `yt-dlp`, tanpa menjalankan JavaScript YouTube. YouTube bisa menutup cara ini sewaktu-waktu; perbarui `yt-dlp` bila unduhan gagal.

```sh
apk add cargo mpg123-dev libvorbis-dev
cargo build --release
apk add alsa-utils mpg123-libs libvorbis font-dejavu
```

Pengaturan disimpan di `~/.config/rplay.conf`. Saat pertama dipakai, dialog membuka `~/Media`, atau `~/Musik` dan `~/Music` bila itu yang ada.

## Lisensi

MIT. `src/draw.rs` berasal dari `rcontrol` (oldraspi-cpanel). Dialog Buka dari [oldraspi-common](https://github.com/dev-sutriadi/oldraspi-common).
