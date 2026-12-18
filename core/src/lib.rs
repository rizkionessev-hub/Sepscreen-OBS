//! SepScreen core: API C yang dipanggil plugin OBS (plugin/sepscreen-source.c).
//! Semua fungsi aman dipanggil dari thread UI OBS: tidak ada yang memblokir lebih dari beberapa detik.
mod adb;
mod sink;
mod stream;

use sink::{AudioCb, Config, LogCb, Sink, VideoCb};
use std::ffi::{c_char, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct Client {
    stop: Arc<AtomicBool>,
    sink: Arc<Sink>,
}

#[repr(C)]
pub struct SepConfig {
    pub address: *const c_char,
    pub max_size: u32,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub audio: i32,
}

unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
}

/// Tulis string ke buffer C (selalu diakhiri NUL, dipotong di batas karakter UTF-8).
unsafe fn put(out: *mut c_char, len: usize, s: &str) {
    if out.is_null() || len == 0 {
        return;
    }
    let mut n = s.len().min(len - 1);
    while n > 0 && !s.is_char_boundary(n) {
        n -= 1;
    }
    std::ptr::copy_nonoverlapping(s.as_ptr(), out as *mut u8, n);
    *out.add(n) = 0;
}

/// Lokasi adb.exe yang ikut terpasang bersama plugin.
#[no_mangle]
pub unsafe extern "C" fn sep_set_adb_path(path: *const c_char) {
    let p = cstr(path);
    if !p.is_empty() {
        adb::set_path(PathBuf::from(p));
    }
}

/// Mulai menyambung di thread latar (tidak memblokir). Hentikan dengan `sep_stop`.
#[no_mangle]
pub unsafe extern "C" fn sep_start(
    cfg: *const SepConfig,
    video: VideoCb,
    audio: AudioCb,
    log: LogCb,
    user: *mut c_void,
) -> *mut Client {
    let c = &*cfg;
    let config = Config {
        address: cstr(c.address),
        max_size: c.max_size,
        fps: c.fps,
        bitrate_mbps: c.bitrate_mbps,
        audio: c.audio != 0,
    };
    let sink = Arc::new(Sink::new(video, audio, log, user));
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (sink, stop) = (sink.clone(), stop.clone());
        std::thread::spawn(move || {
            let _ = catch_unwind(AssertUnwindSafe(|| stream::worker(config, sink, stop)));
        });
    }
    Box::into_raw(Box::new(Client { stop, sink }))
}

/// Hentikan dan bebaskan. Setelah fungsi ini kembali, tidak ada callback lagi. Tidak menunggu adb selesai.
#[no_mangle]
pub unsafe extern "C" fn sep_stop(c: *mut Client) {
    if c.is_null() {
        return;
    }
    let c = Box::from_raw(c);
    c.stop.store(true, Ordering::Relaxed);
    c.sink.kill();
}

/// Isi `out` dengan status terakhir. Mengembalikan 0 = menyambung, 1 = tersambung, 2 = galat.
#[no_mangle]
pub unsafe extern "C" fn sep_status(c: *const Client, out: *mut c_char, len: usize) -> i32 {
    if c.is_null() {
        put(out, len, "Belum aktif.");
        return 0;
    }
    let (lv, s) = (*c).sink.status_text();
    put(out, len, &s);
    lv
}

/// Pairing debugging nirkabel (Android 11+). Memblokir paling lama ~15 detik. 0 = berhasil.
#[no_mangle]
pub unsafe extern "C" fn sep_pair(addr: *const c_char, code: *const c_char, out: *mut c_char, len: usize) -> i32 {
    let (a, k) = (cstr(addr), cstr(code));
    let r = catch_unwind(|| {
        if a.trim().is_empty() || k.trim().is_empty() {
            return Err("Isi 'IP:port pairing' dan kode 6 digit dulu.".to_string());
        }
        adb::pair(&a, &k)
    })
    .unwrap_or_else(|_| Err("Kesalahan internal.".into()));
    match r {
        Ok(m) => {
            put(out, len, &m);
            if m.to_lowercase().contains("successfully paired") { 0 } else { 1 }
        }
        Err(e) => {
            put(out, len, &e);
            1
        }
    }
}

/// HP dicolok USB: aktifkan port tetap 5555. Berhasil -> `out` = "IP:5555" (0). Gagal -> pesan (1).
#[no_mangle]
pub unsafe extern "C" fn sep_enable_tcpip(out: *mut c_char, len: usize) -> i32 {
    match catch_unwind(adb::enable_tcpip).unwrap_or_else(|_| Err("Kesalahan internal.".into())) {
        Ok(a) => {
            put(out, len, &a);
            0
        }
        Err(e) => {
            put(out, len, &e);
            1
        }
    }
}
