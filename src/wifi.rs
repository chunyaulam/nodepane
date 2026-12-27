use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

fn find_bin(name: &str, fallback: &str) -> String {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            let p = Path::new(dir).join(name);
            if p.is_file() {
                return p.to_string_lossy().to_string();
            }
        }
    }
    if Path::new(fallback).is_file() {
        return fallback.to_string();
    }
    name.to_string()
}

#[derive(Default, Clone, Debug)]
pub struct WifiNet {
    pub ssid: String,
    pub rssi: i32,
    pub secured: bool,
    pub connected: bool,
    pub saved: bool,
}

pub fn demo_wifi_networks() -> Vec<WifiNet> {
    vec![
        WifiNet { ssid: "BELL381".into(), rssi: -49, secured: true, connected: true, saved: true },
        WifiNet { ssid: "Home-5G".into(), rssi: -58, secured: true, connected: false, saved: true },
        WifiNet { ssid: "CoffeeShop".into(), rssi: -67, secured: false, connected: false, saved: false },
        WifiNet { ssid: "Office-WiFi".into(), rssi: -74, secured: true, connected: false, saved: false },
    ]
}

fn wpa_cmd(iface: &str, args: &[&str]) -> Result<String, String> {
    if iface.is_empty() {
        return Err("Wi-Fi interface not configured".into());
    }
    let bin = find_bin("wpa_cli", "/usr/sbin/wpa_cli");
    let out = Command::new(bin)
        .arg("-i")
        .arg(iface)
        .args(args)
        .output()
        .map_err(|e| format!("wpa_cli exec failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        let msg = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return Err(if msg.is_empty() { "wpa_cli failed".into() } else { msg });
    }
    Ok(stdout)
}

fn decode_wpa_ssid(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'x' if i + 3 < bytes.len() => {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 4]) {
                        if let Ok(v) = u8::from_str_radix(hex, 16) {
                            out.push(v);
                            i += 4;
                            continue;
                        }
                    }
                    out.push(bytes[i]);
                    i += 1;
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                }
                b'"' => {
                    out.push(b'"');
                    i += 2;
                }
                _ => {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn to_hex(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn current_ssid(iface: &str) -> String {
    if iface.is_empty() {
        return String::new();
    }
    let Ok(out) = wpa_cmd(iface, &["status"]) else {
        return String::new();
    };
    let mut state = String::new();
    let mut ssid = String::new();
    for line in out.lines() {
        if let Some(v) = line.strip_prefix("wpa_state=") {
            state = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("ssid=") {
            ssid = decode_wpa_ssid(v.trim());
        }
    }
    if state == "COMPLETED" { ssid } else { String::new() }
}

fn saved_network_map(iface: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(out) = wpa_cmd(iface, &["list_networks"]) else {
        return map;
    };
    for line in out.lines().skip(1) {
        let mut parts = line.split('\t');
        let Some(id) = parts.next() else { continue };
        let Some(ssid_raw) = parts.next() else { continue };
        let id = id.trim();
        let ssid = decode_wpa_ssid(ssid_raw.trim());
        if !id.is_empty() && !ssid.is_empty() {
            map.insert(ssid, id.to_string());
        }
    }
    map
}

pub fn scan_networks(iface: &str) -> Result<Vec<WifiNet>, String> {
    let cur = current_ssid(iface);
    let saved_map = saved_network_map(iface);
    let saved_set: HashSet<String> = saved_map.keys().cloned().collect();

    let _ = wpa_cmd(iface, &["scan"]);
    thread::sleep(Duration::from_millis(1500));

    let out = wpa_cmd(iface, &["scan_results"])?;
    let mut by_ssid: HashMap<String, WifiNet> = HashMap::new();

    for line in out.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }
        let rssi = cols[2].trim().parse::<i32>().unwrap_or(-100);
        let flags = cols[3].trim();
        let ssid = decode_wpa_ssid(cols[4].trim());
        if ssid.is_empty() {
            continue;
        }
        let secured = flags.contains("WPA") || flags.contains("WEP") || flags.contains("SAE");
        let connected = !cur.is_empty() && ssid == cur;
        let saved = saved_set.contains(&ssid);

        match by_ssid.get_mut(&ssid) {
            Some(existing) => {
                if rssi > existing.rssi {
                    existing.rssi = rssi;
                }
                existing.secured |= secured;
                existing.connected |= connected;
                existing.saved |= saved;
            }
            None => {
                by_ssid.insert(
                    ssid.clone(),
                    WifiNet {
                        ssid,
                        rssi,
                        secured,
                        connected,
                        saved,
                    },
                );
            }
        }
    }

    let mut list: Vec<WifiNet> = by_ssid.into_values().collect();
    list.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.saved.cmp(&a.saved))
            .then_with(|| b.rssi.cmp(&a.rssi))
            .then_with(|| a.ssid.to_ascii_lowercase().cmp(&b.ssid.to_ascii_lowercase()))
    });
    list.truncate(12);
    Ok(list)
}

fn compute_psk_hex(ssid: &str, password: &str) -> Option<String> {
    let bin = find_bin("wpa_passphrase", "/usr/bin/wpa_passphrase");
    let out = Command::new(bin)
        .arg(ssid)
        .arg(password)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let t = line.trim();
        if let Some(val) = t.strip_prefix("psk=") {
            if val.len() == 64 && val.chars().all(|c| c.is_ascii_hexdigit()) {
                return Some(val.to_string());
            }
        }
    }
    None
}

pub fn connect_network(iface: &str, ssid: &str, password: Option<&str>) -> Result<String, String> {
    if iface.is_empty() {
        return Err("Wi-Fi interface not configured".into());
    }
    if ssid.trim().is_empty() {
        return Err("Empty SSID".into());
    }
    let saved_map = saved_network_map(iface);
    let pw = password.unwrap_or("");
    let existing_id = saved_map.get(ssid).cloned();

    let net_id = if pw.is_empty() {
        if let Some(id) = existing_id {
            id
        } else {
            // Open (unsecured) new network
            let id = wpa_cmd(iface, &["add_network"])?.trim().to_string();
            let ssid_hex = to_hex(ssid);
            let _ = wpa_cmd(iface, &["set_network", &id, "ssid", &ssid_hex])?;
            let _ = wpa_cmd(iface, &["set_network", &id, "key_mgmt", "NONE"])?;
            id
        }
    } else {
        let len = pw.chars().count();
        if !(8..=63).contains(&len) {
            return Err("Password must be 8-63 chars".into());
        }
        let id = match existing_id {
            Some(id) => id,
            None => wpa_cmd(iface, &["add_network"])?.trim().to_string(),
        };
        let ssid_hex = to_hex(ssid);
        let r = wpa_cmd(iface, &["set_network", &id, "ssid", &ssid_hex]);
        if r.is_err() {
            let _ = wpa_cmd(iface, &["remove_network", &id]);
            return Err("Failed setting SSID".into());
        }
        let psk_ok = if let Some(psk_hex) = compute_psk_hex(ssid, pw) {
            wpa_cmd(iface, &["set_network", &id, "psk", &psk_hex])
        } else {
            let quoted = format!("\"{}\"", pw.replace('\\', "\\\\").replace('"', "\\\""));
            wpa_cmd(iface, &["set_network", &id, "psk", &quoted])
        };
        if psk_ok.is_err() {
            let _ = wpa_cmd(iface, &["remove_network", &id]);
            return Err("Failed setting password".into());
        }
        id
    };

    let _ = wpa_cmd(iface, &["enable_network", &net_id]);
    let sel = wpa_cmd(iface, &["select_network", &net_id])?;
    if !sel.trim().eq_ignore_ascii_case("OK") {
        return Err(format!("select_network: {}", sel.trim()));
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(400));
        if current_ssid(iface) == ssid {
            let _ = wpa_cmd(iface, &["save_config"]);
            return Ok(format!("Connected to {ssid}"));
        }
    }

    // Re-enable all saved networks so the device doesn't get stranded if auth failed
    let _ = wpa_cmd(iface, &["enable_network", "all"]);
    Err("Auth failed or timeout".into())
}
