//! Satu sesi: sambung ke HP -> push server scrcpy -> baca H.264 mentah lewat adb forward -> decode -> RGBA / PCM ke OBS.
use crate::adb;
use crate::sink::{Config, Sink};
use openh264::decoder::Decoder;
use openh264::formats::YUVSource;
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SERVER_JAR: &[u8] = include_bytes!("../assets/scrcpy-server.jar");
/// Versi server harus sama persis dengan versi scrcpy-server.jar yang ditanam.
const SERVER_VERSION: &str = "5.1";
const REMOTE_JAR: &str = "/data/local/tmp/sepscreen-server.jar";

const ST_CONNECT: i32 = 0;
const ST_OK: i32 = 1;
const ST_ERR: i32 = 2;

fn server_args(cfg: &Config) -> Vec<String> {
    let mut v = vec![
        format!("max_size={}", cfg.max_size),
        format!("video_bit_rate={}", cfg.bitrate_mbps.max(1) * 1_000_000),
        format!("max_fps={}", cfg.fps.max(1)),
    ];
    if cfg.audio {
        v.push("audio=true".into());
        v.push("audio_codec=raw".into());
    } else {
        v.push("audio=false".into());
    }
    v
}

fn sleep_checked(stop: &AtomicBool, ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Loop utama: sambung, streaming, kalau putus coba lagi sampai dihentikan.
pub fn worker(cfg: Config, sink: Arc<Sink>, stop: Arc<AtomicBool>) {
    // jeda awal: kalau pengguna masih mengetik IP di properti OBS, jangan langsung menyambung ke IP setengah jadi
    sleep_checked(&stop, 900);
    while !stop.load(Ordering::Relaxed) {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session(&cfg, &sink, &stop)))
            .unwrap_or_else(|_| Err("Kesalahan internal pada plugin.".into()));
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if let Err(e) = res {
            sink.set_status(ST_ERR, &format!("{e}  (mencoba lagi...)"));
        }
        sleep_checked(&stop, 3000);
    }
}

fn resolve_serial(cfg: &Config, sink: &Sink, stop: &AtomicBool) -> Result<String, String> {
    let addr = cfg.address.trim();
    if !addr.is_empty() {
        let norm = adb::normalize_addr(addr);
        sink.set_status(ST_CONNECT, &format!("Menyambung ke {norm}..."));
        let serial = adb::connect_ip(addr)?;
        for _ in 0..20 {
            if stop.load(Ordering::Relaxed) {
                return Err("dihentikan".into());
            }
            if let Some(d) = adb::devices().into_iter().find(|d| d.serial == serial) {
                match d.state.as_str() {
                    "device" => return Ok(serial),
                    "unauthorized" => return Err(format!("{norm}: HP belum mengizinkan. Lihat layar HP, tekan Izinkan (centang 'selalu').")),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        return Err(format!("{norm}: perangkat tidak siap (offline)."));
    }
    // alamat kosong: pakai HP yang sudah terdeteksi (USB dulu), lalu coba cari lewat mDNS
    sink.set_status(ST_CONNECT, "Mencari HP...");
    let pick = || {
        let l = adb::devices();
        l.iter().find(|d| !d.wifi && d.ready()).or_else(|| l.iter().find(|d| d.wifi && d.ready())).map(|d| d.serial.clone())
    };
    if let Some(s) = pick() {
        return Ok(s);
    }
    if adb::connect_mdns() > 0 {
        if let Some(s) = pick() {
            return Ok(s);
        }
    }
    Err("Tidak ada HP. Isi alamat IP HP di properti source, atau colok USB.".into())
}

fn session(cfg: &Config, sink: &Arc<Sink>, stop: &Arc<AtomicBool>) -> Result<(), String> {
    let serial = resolve_serial(cfg, sink, stop)?;
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    sink.set_status(ST_CONNECT, "Mengirim server ke HP...");
    let local_jar = std::env::temp_dir().join(format!("sepscreen-server-{}.jar", std::process::id()));
    std::fs::write(&local_jar, SERVER_JAR).map_err(|e| format!("Gagal menulis file sementara: {e}"))?;
    let out = adb::run(&["-s", &serial, "push", local_jar.to_str().unwrap(), REMOTE_JAR])?;
    if out.contains("error") || out.contains("failed") {
        return Err(format!("adb push gagal: {}", out.trim()));
    }

    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| e.to_string())?;
    let fwd = format!("tcp:{port}");
    adb::run(&["-s", &serial, "forward", &fwd, "localabstract:scrcpy"])?;

    sink.set_status(ST_CONNECT, "Menjalankan server di HP...");
    let extra = server_args(cfg);
    let classpath = format!("CLASSPATH={REMOTE_JAR}");
    let mut args: Vec<&str> = vec![
        "-s", &serial, "shell", &classpath, "app_process", "/", "com.genymobile.scrcpy.Server",
        SERVER_VERSION, "tunnel_forward=true", "control=false", "cleanup=false",
        "raw_stream=true", "video_codec_options=i-frame-interval=2",
    ];
    args.extend(extra.iter().map(|x| x.as_str()));
    let mut child: Child = adb::command(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;

    let log = Arc::new(Mutex::new(String::new()));
    for pipe in [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let log = log.clone();
        std::thread::spawn(move || {
            let mut p = pipe;
            let mut buf = [0u8; 1024];
            while let Ok(n) = p.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut l = log.lock().unwrap();
                if l.len() < 4000 {
                    l.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            }
        });
    }

    let result = stream(port, cfg, sink, stop, &log, &serial);

    let _ = child.kill();
    let _ = child.wait();
    let _ = adb::run_t(&["-s", &serial, "forward", "--remove", &fwd], 5);
    result
}

fn last_log(log: &Arc<Mutex<String>>) -> String {
    let l = log.lock().unwrap();
    let t: Vec<&str> = l.lines().filter(|x| !x.trim().is_empty()).collect();
    t.iter().rev().take(3).rev().cloned().collect::<Vec<_>>().join(" | ")
}

fn stream(
    port: u16,
    cfg: &Config,
    sink: &Arc<Sink>,
    stop: &Arc<AtomicBool>,
    log: &Arc<Mutex<String>>,
    serial: &str,
) -> Result<(), String> {
    sink.set_status(ST_CONNECT, "Menunggu video dari HP...");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut first: Vec<u8> = Vec::new();
    let mut sock: Option<TcpStream> = None;
    let mut audio_sock: Option<TcpStream> = None;
    while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
        // urutan server: socket video dulu, baru audio; server baru mulai kirim setelah keduanya tersambung
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = s.set_nodelay(true);
            let _ = s.set_read_timeout(Some(Duration::from_millis(2500)));
            let a = if cfg.audio { TcpStream::connect(("127.0.0.1", port)).ok() } else { None };
            let mut b = [0u8; 65536];
            if let Ok(n) = s.read(&mut b) {
                if n > 0 {
                    first.extend_from_slice(&b[..n]);
                    sock = Some(s);
                    audio_sock = a;
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut sock = sock.ok_or_else(|| {
        let l = last_log(log);
        if l.is_empty() { "Server di HP tidak merespon.".to_string() } else { format!("Server HP gagal: {l}") }
    })?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(20)));

    // semua thread sesi berhenti lewat flag ini (dipasang saat sesi berakhir, apa pun sebabnya)
    let sess = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();
    if let Some(a) = audio_sock {
        let (sink, sess, stop) = (sink.clone(), sess.clone(), stop.clone());
        handles.push(std::thread::spawn(move || audio_loop(a, sink, sess, stop)));
    }

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let backlog = Arc::new(AtomicUsize::new(0));
    {
        let (sink, backlog, sess) = (sink.clone(), backlog.clone(), sess.clone());
        let label = serial.to_string();
        handles.push(std::thread::spawn(move || decode_loop(rx, sink, backlog, sess, label)));
    }

    let mut pend: Vec<u8> = Vec::new();
    let push = |data: &[u8], pend: &mut Vec<u8>, flush: bool| {
        pend.extend_from_slice(data);
        split_nals(pend, flush, |nal| {
            backlog.fetch_add(1, Ordering::Relaxed);
            let _ = tx.send(nal);
        });
    };
    push(&first, &mut pend, false);

    let mut buf = vec![0u8; 128 * 1024];
    while !stop.load(Ordering::Relaxed) {
        match sock.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => push(&buf[..n], &mut pend, false),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                // jeda singkat: anggap paket terakhir sudah lengkap supaya frame tidak tertahan
                if pend.len() > 4 {
                    push(&[], &mut pend, true);
                }
            }
            Err(_) => break,
        }
    }
    sess.store(true, Ordering::Relaxed);
    drop(tx);
    for h in handles {
        let _ = h.join();
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let l = last_log(log);
    Err(if l.is_empty() { "Koneksi ke HP terputus.".into() } else { format!("Koneksi terputus: {l}") })
}

fn audio_loop(mut sock: TcpStream, sink: Arc<Sink>, sess: Arc<AtomicBool>, stop: Arc<AtomicBool>) {
    let _ = sock.set_read_timeout(Some(Duration::from_millis(100)));
    let mut buf = [0u8; 16384];
    let mut left: Vec<u8> = Vec::new();
    let start = Instant::now();
    let mut got = false;
    while !sess.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
        match sock.read(&mut buf) {
            Ok(0) => {
                sink.set_audio_note("Audio dari HP berhenti (butuh Android 11 ke atas).");
                break;
            }
            Ok(n) => {
                got = true;
                left.extend_from_slice(&buf[..n]);
                let usable = left.len() / 4 * 4; // 2 kanal x i16
                if usable > 0 {
                    sink.audio(&left[..usable], (usable / 4) as u32);
                    left.drain(..usable);
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                if !got && start.elapsed() > Duration::from_secs(6) {
                    sink.set_audio_note("Belum ada audio dari HP (butuh Android 11 ke atas).");
                }
            }
            Err(_) => break,
        }
    }
}

fn find_start(b: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 3 <= b.len() {
        if b[i] == 0 && b[i + 1] == 0 && b[i + 2] == 1 {
            return if i > 0 && b[i - 1] == 0 && i - 1 >= from.saturating_sub(1) {
                Some((i - 1, 4))
            } else {
                Some((i, 3))
            };
        }
        i += 1;
    }
    None
}

/// Pecah aliran Annex-B jadi NAL lengkap. Sisa NAL terakhir disimpan di `pend` (kecuali `flush`).
pub(crate) fn split_nals(pend: &mut Vec<u8>, flush: bool, mut emit: impl FnMut(Vec<u8>)) {
    let mut starts: Vec<usize> = Vec::new();
    let mut from = 0;
    while let Some((p, len)) = find_start(pend, from) {
        starts.push(p);
        from = p + len;
    }
    if starts.is_empty() {
        if pend.len() > 4 * 1024 * 1024 {
            pend.clear();
        }
        return;
    }
    for w in starts.windows(2) {
        emit(pend[w[0]..w[1]].to_vec());
    }
    let last = *starts.last().unwrap();
    if flush {
        emit(pend[last..].to_vec());
        pend.clear();
    } else {
        pend.drain(..last);
    }
}

fn nal_type(nal: &[u8]) -> u8 {
    let off = if nal.len() > 3 && nal[2] == 1 { 3 } else { 4 };
    nal.get(off).map(|b| b & 0x1f).unwrap_or(0)
}

fn decode_loop(rx: mpsc::Receiver<Vec<u8>>, sink: Arc<Sink>, backlog: Arc<AtomicUsize>, sess: Arc<AtomicBool>, label: String) {
    let Ok(mut dec) = Decoder::new() else {
        sink.set_status(ST_ERR, "Gagal membuat decoder H.264.");
        return;
    };
    let mut skipping = false;
    let mut rgba: Vec<u8> = Vec::new();
    let mut announced = false;
    while let Ok(nal) = rx.recv() {
        if sess.load(Ordering::Relaxed) {
            break;
        }
        let left = backlog.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
        let t = nal_type(&nal);
        // antrean menumpuk -> loncat ke keyframe berikutnya supaya tidak makin telat (anti slow-motion)
        if left > 45 {
            skipping = true;
        }
        if skipping {
            if t == 5 {
                skipping = false;
            } else if t != 7 && t != 8 {
                continue;
            }
        }
        if let Ok(Some(yuv)) = dec.decode(&nal) {
            if left == 0 {
                let (w, h) = yuv.dimensions();
                rgba.resize(w * h * 4, 0);
                yuv.write_rgba8(&mut rgba);
                sink.video(&rgba, w as u32, h as u32);
                if !announced {
                    announced = true;
                    sink.set_status(ST_OK, &format!("Tersambung: {label} ({w}x{h})"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::encoder::Encoder;
    use openh264::formats::{RgbSliceU8, YUVBuffer};

    #[test]
    fn encode_split_decode_roundtrip() {
        let (w, h) = (128usize, 96usize);
        let mut enc = Encoder::new().unwrap();
        let mut stream: Vec<u8> = Vec::new();
        for i in 0..6u8 {
            let rgb: Vec<u8> = (0..w * h * 3).map(|k| (k as u8).wrapping_add(i * 20)).collect();
            let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (w, h)));
            stream.extend_from_slice(&enc.encode(&yuv).unwrap().to_vec());
        }
        let mut dec = Decoder::new().unwrap();
        let mut pend = Vec::new();
        let mut nals = Vec::new();
        for chunk in stream.chunks(37) {
            pend.extend_from_slice(chunk);
            split_nals(&mut pend, false, |n| nals.push(n));
        }
        split_nals(&mut pend, true, |n| nals.push(n));
        let mut frames = 0;
        for n in &nals {
            if let Ok(Some(f)) = dec.decode(n) {
                assert_eq!(f.dimensions(), (w, h));
                let mut out = vec![0u8; w * h * 4];
                f.write_rgba8(&mut out);
                frames += 1;
            }
        }
        assert!(frames >= 5, "hanya {frames} frame ter-decode dari {} NAL", nals.len());
    }
}
