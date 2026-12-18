//! Pembungkus perintah ADB. Semua panggilan punya batas waktu supaya OBS tidak pernah macet menunggu adb.
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::Duration;

static ADB: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Dipanggil plugin sekali: lokasi adb.exe yang ikut terpasang bersama plugin.
pub fn set_path(p: PathBuf) {
    *ADB.lock().unwrap() = Some(p);
}

fn adb_path() -> PathBuf {
    if let Some(p) = ADB.lock().unwrap().clone() {
        return p;
    }
    PathBuf::from(if cfg!(windows) { "adb.exe" } else { "adb" })
}

pub fn command(args: &[&str]) -> Command {
    let mut c = Command::new(adb_path());
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Jalankan adb dengan batas waktu. Keluaran = stdout + stderr.
pub fn run_t(args: &[&str], secs: u64) -> Result<String, String> {
    let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let refs: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
        let res = command(&refs).stdin(Stdio::null()).output().map_err(|e| {
            format!("adb tidak ditemukan ({e}). Pasang ulang plugin: folder 'adb' harus ikut terpasang.")
        });
        let _ = tx.send(res);
    });
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(Ok(out)) => {
            let mut s = String::from_utf8_lossy(&out.stdout).to_string();
            s.push_str(&String::from_utf8_lossy(&out.stderr));
            Ok(s)
        }
        Ok(Err(e)) => Err(e),
        Err(_) => Err(format!("adb tidak menjawab dalam {secs} detik (IP salah / HP tidak satu jaringan?)")),
    }
}

pub fn run(args: &[&str]) -> Result<String, String> {
    run_t(args, 20)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub serial: String,
    pub state: String,
    pub wifi: bool,
}

impl Device {
    pub fn ready(&self) -> bool {
        self.state == "device"
    }
}

pub fn devices() -> Vec<Device> {
    let Ok(txt) = run_t(&["devices"], 8) else { return vec![] };
    txt.lines()
        .skip(1)
        .filter_map(|line| {
            let mut it = line.split_whitespace();
            let (serial, state) = (it.next()?, it.next()?);
            if serial.starts_with('*') {
                return None;
            }
            let wifi = serial.contains(':') || serial.contains("_adb-tls");
            Some(Device { serial: serial.to_string(), state: state.to_string(), wifi })
        })
        .collect()
}

/// "192.168.1.5" -> "192.168.1.5:5555"; "192.168.1.5:37215" tetap.
pub fn normalize_addr(a: &str) -> String {
    let a = a.trim();
    if a.contains(':') { a.to_string() } else { format!("{a}:5555") }
}

/// `adb connect` ke IP (tanpa internet; hanya LAN). Mengembalikan serial perangkat.
pub fn connect_ip(addr: &str) -> Result<String, String> {
    let addr = normalize_addr(addr);
    let out = run_t(&["connect", &addr], 8)?;
    let low = out.to_lowercase();
    if low.contains("connected to") || low.contains("already connected") {
        Ok(addr)
    } else if low.contains("refused") {
        Err(format!(
            "HP menolak {addr}. Debugging nirkabel mati, port salah (port berubah tiap dinyalakan ulang), atau belum pairing. ({})",
            out.trim()
        ))
    } else {
        Err(format!("Gagal menyambung ke {addr}: {}", out.trim()))
    }
}

/// Cari HP lewat mDNS (debugging nirkabel) lalu connect. Dipakai kalau alamat dikosongkan dan tidak ada USB.
pub fn connect_mdns() -> usize {
    let Ok(txt) = run_t(&["mdns", "services"], 8) else { return 0 };
    let mut n = 0;
    for line in txt.lines() {
        if !line.contains("_adb-tls-connect") {
            continue;
        }
        if let Some(addr) = line.split_whitespace().last() {
            if addr.contains(':') {
                if let Ok(o) = run_t(&["connect", addr], 8) {
                    if o.contains("connected to") || o.contains("already connected") {
                        n += 1;
                    }
                }
            }
        }
    }
    n
}

pub fn pair(addr: &str, code: &str) -> Result<String, String> {
    run_t(&["pair", addr.trim(), code.trim()], 15).map(|s| s.trim().to_string())
}

/// Ambil IP WiFi HP (HP tersambung lewat USB).
fn phone_ip(serial_args: &[&str]) -> Option<String> {
    let mut args: Vec<&str> = serial_args.to_vec();
    args.extend(["shell", "ip", "-o", "-4", "addr", "show"]);
    let out = run_t(&args, 8).ok()?;
    parse_ip(&out)
}

pub fn parse_ip(out: &str) -> Option<String> {
    let mut best: Option<(u8, String)> = None;
    for line in out.lines() {
        let mut it = line.split_whitespace();
        let _idx = it.next();
        let (Some(iface), Some(fam), Some(cidr)) = (it.next(), it.next(), it.next()) else { continue };
        if fam != "inet" || iface == "lo" {
            continue;
        }
        let ip = cidr.split('/').next().unwrap_or("").to_string();
        let rank = if iface.starts_with("wlan") { 0 } else if iface.starts_with("swlan") || iface.starts_with("ap") { 1 } else if iface.starts_with("rmnet") || iface.starts_with("ccmni") { 9 } else { 5 };
        if best.as_ref().map_or(true, |(r, _)| rank < *r) {
            best = Some((rank, ip));
        }
    }
    best.map(|(_, ip)| ip)
}

/// HP dicolok USB: aktifkan `adb tcpip 5555` supaya seterusnya cukup IP saja. Mengembalikan "IP:5555".
pub fn enable_tcpip() -> Result<String, String> {
    let usb: Vec<Device> = devices().into_iter().filter(|d| !d.wifi).collect();
    let dev = match usb.as_slice() {
        [] => return Err("Tidak ada HP lewat USB. Colok kabel dan aktifkan Debugging USB (izinkan di layar HP).".into()),
        [d] => d.clone(),
        _ => return Err("Ada lebih dari satu HP lewat USB. Sisakan satu saja.".into()),
    };
    if !dev.ready() {
        return Err("HP belum mengizinkan debugging USB. Cek layar HP lalu tekan Izinkan.".into());
    }
    let ip = phone_ip(&["-s", &dev.serial]).ok_or("IP WiFi HP tidak ketemu. Pastikan HP tersambung ke WiFi / hotspot yang sama dengan PC.")?;
    let out = run_t(&["-s", &dev.serial, "tcpip", "5555"], 10)?;
    if out.to_lowercase().contains("error") {
        return Err(format!("adb tcpip gagal: {}", out.trim()));
    }
    std::thread::sleep(Duration::from_millis(1500)); // adbd HP restart di port baru
    Ok(format!("{ip}:5555"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addr_default_port() {
        assert_eq!(normalize_addr(" 192.168.1.5 "), "192.168.1.5:5555");
        assert_eq!(normalize_addr("192.168.1.5:37215"), "192.168.1.5:37215");
    }

    #[test]
    fn ip_parse_prefers_wlan() {
        let o = "1: lo    inet 127.0.0.1/8 scope host lo\n\
                 25: rmnet_data1    inet 10.5.3.2/30 scope global rmnet_data1\n\
                 30: wlan0    inet 192.168.1.23/24 brd 192.168.1.255 scope global wlan0\n";
        assert_eq!(parse_ip(o).as_deref(), Some("192.168.1.23"));
        assert_eq!(parse_ip("1: lo    inet 127.0.0.1/8 scope host lo\n"), None);
    }
}
