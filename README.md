# Ruztpi Player (`rplay`)

Pemutar musik MP3 dan Ogg Vorbis yang ringan untuk Raspberry Pi 1 (Alpine Linux, X11).

![Tampilan Ruztpi Player](docs/tampilan.png)

- Daftar putar, acak, ulang, geser posisi, volume.
- **Tambah...** menambah satu atau banyak lagu (Ctrl+klik, Shift+klik, Ctrl+A); **Folder...** menambah seluruh isi folder. Keduanya memakai dialog bersama Ruztpi.
- Daftar putar hanya berisi lagu yang Anda tambahkan.
- Judul dan artis dari tag ID3 atau Vorbis.
- Satu jendela saja: `rplay lagu.mp3` saat pemutar sudah terbuka menambahkan lagu ke jendela itu.

## Tombol papan ketik

| Tombol | Fungsi |
|---|---|
| Spasi | putar atau jeda |
| `n`, `p`, `s` | berikutnya, sebelumnya, berhenti |
| Kiri, kanan | mundur atau maju 10 detik |
| Atas, bawah, Enter | pilih dan putar |
| `+`, `-` | volume |
| `a`, `r` | acak, ulang |
| `o`, `f` | tambah lagu, tambah folder |
| Delete | hapus dari daftar |
| Ctrl+Q | keluar |

## Kebutuhan

`libmpg123` dan `libvorbisfile` untuk membaca berkas, `aplay` (paket `alsa-utils`) untuk suara,
dan font DejaVu.

```sh
apk add cargo mpg123-dev libvorbis-dev
cargo build --release
apk add alsa-utils mpg123-libs libvorbis font-dejavu
```

Pengaturan disimpan di `~/.config/rplay.conf`. Saat pertama dipakai, dialog membuka `~/Media`, atau `~/Musik` dan `~/Music` bila itu yang ada.

## Lisensi

MIT. `src/draw.rs` berasal dari `rcontrol` (oldraspi-cpanel). Dialog Buka dari [oldraspi-common](https://github.com/dev-sutriadi/oldraspi-common).
