//! Jembatan ke plugin OBS: callback video/audio/log yang dijaga supaya TIDAK dipanggil lagi setelah `stop`.
use std::ffi::{c_char, c_void, CString};
use std::sync::{Mutex, RwLock};

pub type VideoCb = extern "C" fn(*mut c_void, *const u8, u32, u32);
pub type AudioCb = extern "C" fn(*mut c_void, *const u8, u32);
pub type LogCb = extern "C" fn(*mut c_void, i32, *const c_char);

#[derive(Clone, Debug)]
pub struct Config {
    pub address: String,
    pub max_size: u32,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub audio: bool,
}

pub struct Sink {
    alive: RwLock<bool>,
    video: VideoCb,
    audio: AudioCb,
    log: LogCb,
    user: usize,
    status: Mutex<(i32, String)>,
    audio_note: Mutex<String>,
}

impl Sink {
    pub fn new(video: VideoCb, audio: AudioCb, log: LogCb, user: *mut c_void) -> Self {
        Sink {
            alive: RwLock::new(true),
            video,
            audio,
            log,
            user: user as usize,
            status: Mutex::new((0, "Memulai...".into())),
            audio_note: Mutex::new(String::new()),
        }
    }

    /// Setelah ini tidak ada callback yang sedang berjalan maupun yang akan berjalan.
    pub fn kill(&self) {
        *self.alive.write().unwrap() = false;
    }

    pub fn video(&self, rgba: &[u8], w: u32, h: u32) {
        let g = self.alive.read().unwrap();
        if *g {
            (self.video)(self.user as *mut c_void, rgba.as_ptr(), w, h);
        }
    }

    pub fn audio(&self, pcm: &[u8], frames: u32) {
        let g = self.alive.read().unwrap();
        if *g {
            (self.audio)(self.user as *mut c_void, pcm.as_ptr(), frames);
        }
    }

    /// level: 0 = menyambung, 1 = tersambung, 2 = galat
    pub fn set_status(&self, level: i32, msg: &str) {
        {
            let mut s = self.status.lock().unwrap();
            if s.0 == level && s.1 == msg {
                return;
            }
            *s = (level, msg.to_string());
        }
        let g = self.alive.read().unwrap();
        if *g {
            if let Ok(c) = CString::new(msg.replace('\0', " ")) {
                (self.log)(self.user as *mut c_void, level, c.as_ptr());
            }
        }
    }

    pub fn set_audio_note(&self, m: &str) {
        *self.audio_note.lock().unwrap() = m.to_string();
    }

    pub fn status_text(&self) -> (i32, String) {
        let (lv, s) = self.status.lock().unwrap().clone();
        let n = self.audio_note.lock().unwrap().clone();
        if lv == 1 && !n.is_empty() { (lv, format!("{s}. {n}")) } else { (lv, s) }
    }
}
