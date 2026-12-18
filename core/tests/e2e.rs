//! Uji ujung-ke-ujung tanpa HP: adb palsu (skrip sh) + server video palsu yang mengirim H.264 asli.
#![cfg(unix)]
use openh264::encoder::Encoder;
use openh264::formats::{RgbSliceU8, YUVBuffer};
use sepscreen_core::*;
use std::ffi::{c_char, c_void, CString};
use std::io::Write;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

static FRAMES: AtomicU32 = AtomicU32::new(0);
static W: AtomicU32 = AtomicU32::new(0);
static H: AtomicU32 = AtomicU32::new(0);
static LEVEL: AtomicU32 = AtomicU32::new(99);

extern "C" fn on_video(_u: *mut c_void, rgba: *const u8, w: u32, h: u32) {
    // buffer harus bisa dibaca penuh
    let s = unsafe { std::slice::from_raw_parts(rgba, (w * h * 4) as usize) };
    assert_eq!(s.len(), (w * h * 4) as usize);
    W.store(w, Ordering::SeqCst);
    H.store(h, Ordering::SeqCst);
    FRAMES.fetch_add(1, Ordering::SeqCst);
}
extern "C" fn on_audio(_u: *mut c_void, _p: *const u8, _f: u32) {}
extern "C" fn on_log(_u: *mut c_void, level: i32, _m: *const c_char) {
    LEVEL.store(level as u32, Ordering::SeqCst);
}

#[test]
fn ip_only_flow_streams_frames_and_stops_cleanly() {
    let dir = std::env::temp_dir().join(format!("sep-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let portfile = dir.join("port");
    let adb = dir.join("adb");
    std::fs::write(
        &adb,
        format!(
            "#!/bin/sh\n\
             case \"$1\" in\n\
               connect) echo \"connected to $2\";;\n\
               devices) echo 'List of devices attached'; printf '10.0.0.9:5555\\tdevice\\n';;\n\
             esac\n\
             case \"$3\" in\n\
               push) echo '1 file pushed';;\n\
               forward) case \"$4\" in --remove) ;; *) echo \"$4\" | sed 's/tcp://' > {pf};; esac;;\n\
               shell) sleep 30;;\n\
             esac\n",
            pf = portfile.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o755)).unwrap();
    let c = CString::new(adb.to_str().unwrap()).unwrap();
    unsafe { sep_set_adb_path(c.as_ptr()) };

    // server video palsu
    let pf = portfile.clone();
    let server = std::thread::spawn(move || {
        let t0 = Instant::now();
        let port: u16 = loop {
            if let Ok(s) = std::fs::read_to_string(&pf) {
                if let Ok(p) = s.trim().parse() {
                    break p;
                }
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "adb forward tidak pernah dipanggil");
            std::thread::sleep(Duration::from_millis(50));
        };
        let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let (mut s, _) = l.accept().unwrap();
        let (w, h) = (128usize, 96usize);
        let mut enc = Encoder::new().unwrap();
        for i in 0..40u8 {
            let rgb: Vec<u8> = (0..w * h * 3).map(|k| (k as u8).wrapping_add(i * 9)).collect();
            let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (w, h)));
            if s.write_all(&enc.encode(&yuv).unwrap().to_vec()).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        std::thread::sleep(Duration::from_secs(1));
    });

    let addr = CString::new("10.0.0.9").unwrap(); // tanpa port -> harus jadi :5555
    let cfg = SepConfig { address: addr.as_ptr(), max_size: 720, fps: 30, bitrate_mbps: 4, audio: 0 };
    let client = unsafe { sep_start(&cfg, on_video, on_audio, on_log, std::ptr::null_mut()) };

    let t0 = Instant::now();
    while FRAMES.load(Ordering::SeqCst) < 5 && t0.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(FRAMES.load(Ordering::SeqCst) >= 5, "frame diterima: {}", FRAMES.load(Ordering::SeqCst));
    assert_eq!((W.load(Ordering::SeqCst), H.load(Ordering::SeqCst)), (128, 96));
    assert_eq!(LEVEL.load(Ordering::SeqCst), 1, "status harus 'tersambung'");

    let mut buf = [0 as c_char; 200];
    let lv = unsafe { sep_status(client, buf.as_mut_ptr(), buf.len()) };
    let txt = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned();
    assert_eq!(lv, 1);
    assert!(txt.contains("10.0.0.9:5555") && txt.contains("128x96"), "status: {txt}");

    unsafe { sep_stop(client) };
    let after = FRAMES.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(FRAMES.load(Ordering::SeqCst), after, "callback masih jalan setelah sep_stop");
    let _ = server.join();
}
