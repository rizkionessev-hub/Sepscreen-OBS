# SepScreen untuk OBS (plugin)

Mirror layar HP Android langsung jadi **source OBS**. Tidak ada jendela lain: **Add Source → SepScreen (HP Android) → isi IP HP**.
Jalannya murni lewat jaringan lokal (ADB), jadi **tetap bisa walau WiFi / hotspot tidak punya internet**. Yang penting HP dan PC satu jaringan.

## Pasang
1. Ambil `SepScreen-OBS-windows-x64.zip` dari GitHub Actions (artifact) atau Releases.
2. Ekstrak **ke folder OBS** (biasanya `C:\Program Files\obs-studio`) sehingga file masuk ke
   `obs-plugins\64bit\sepscreen.dll` dan `data\obs-plugins\sepscreen\adb\` (berisi adb.exe).
3. Buka ulang OBS.

## Pakai (mode "IP doang")
Sekali saja, pakai kabel USB:
1. HP: Opsi Pengembang → aktifkan **Debugging USB**, colok ke PC, izinkan di layar HP.
2. OBS: Sources `+` → **SepScreen (HP Android)** → tombol **"Colok USB sekali: aktifkan port tetap 5555 + isi IP otomatis"**.
   Alamat HP terisi sendiri (misal `192.168.1.23:5555`). Kabel boleh dicabut.

Seterusnya cukup: Add Source → isi IP HP (port 5555 otomatis kalau tidak ditulis) → selesai.
Port 5555 hilang kalau HP di-restart; ulangi langkah USB di atas, atau pakai cara nirkabel di bawah.

### Alternatif tanpa kabel (Android 11+)
HP: Opsi Pengembang → **Debugging nirkabel** → *Pasangkan perangkat dengan kode*.
Di properti source buka grup **Pairing**, isi `IP:port pairing` + kode 6 digit, tekan **Pair** (sekali per PC).
Lalu isi **Alamat HP** dengan `IP:port` yang tampil di layar Debugging nirkabel (port ini berubah tiap dinyalakan ulang).

### Opsi
Resolusi, FPS, Bitrate, Suara HP (Android 11+), Latensi rendah. Kalau WiFi 2,4 GHz patah-patah: 720p, 3 Mbps, 30 fps, matikan Suara HP.
Kalau koneksi putus, plugin otomatis mencoba menyambung lagi tiap 3 detik. Status ada di properti source (tombol *Segarkan status*) dan di log OBS (`[sepscreen]`).

## Build
CI otomatis: push ke `main` (workflow `.github/workflows/build.yml`) → ambil artifact **SepScreen-OBS-windows-x64**.
Cara kerjanya: `core/` (Rust: ADB, server scrcpy, decoder H.264) jadi static lib; `plugin/sepscreen-source.c` mendaftarkan source ke OBS dan menghubungkannya lewat `plugin/sepscreen_core.h`.
Uji inti: `cargo test --release --manifest-path core/Cargo.toml` (termasuk uji ujung-ke-ujung dengan adb palsu di Linux/macOS).

## Catatan
- Hanya menampilkan layar + suara (belum ada kontrol sentuh), sama seperti SepScreen versi aplikasi.
- Satu HP = satu source. Dua source ke HP yang sama akan bentrok.
- Lisensi: kode SepScreen bebas dipakai; scrcpy-server © Genymobile (Apache-2.0); OpenH264 © Cisco (BSD); adb © Google.
