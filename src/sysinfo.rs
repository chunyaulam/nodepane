use std::collections::VecDeque;
use std::ffi::{CStr, CString};
use std::fs;
use std::io::{Read, Write};
use std::mem::MaybeUninit;
use std::os::unix::net::UnixStream;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::ResolvedConfig;

pub const HISTORY_LEN: usize = 60;

pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[allow(dead_code)]
pub fn is_screen_on(run_dir: &str) -> bool {
    match fs::read_to_string(format!("{run_dir}/state")) {
        Ok(s) => s.trim().eq_ignore_ascii_case("on"),
        Err(_) => true,
    }
}

pub fn read_deadline(run_dir: &str) -> i64 {
    fs::read_to_string(format!("{run_dir}/deadline"))
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0)
}

pub fn write_deadline(run_dir: &str, epoch: i64) {
    let _ = fs::create_dir_all(run_dir);
    let tmp = format!("{run_dir}/.deadline.tmp");
    let dst = format!("{run_dir}/deadline");
    if fs::write(&tmp, format!("{epoch}\n")).is_ok() {
        let _ = fs::rename(tmp, dst);
    }
}

pub fn read_brightness_pct(cfg: &ResolvedConfig) -> i32 {
    let Some(path) = cfg.backlight_brightness_path.as_deref() else {
        return 100;
    };
    let raw = fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or((cfg.backlight_max * 30) / 100);
    let max_b = cfg.backlight_max.max(1);
    ((raw as i64 * 100 + (max_b as i64 / 2)) / max_b as i64).clamp(1, 100) as i32
}

pub fn set_brightness_pct(cfg: &ResolvedConfig, pct: i32) {
    let Some(path) = cfg.backlight_brightness_path.as_deref() else {
        return;
    };
    let clamped = pct.clamp(1, 100);
    let max_b = cfg.backlight_max.max(1);
    let raw = ((clamped as i64 * max_b as i64 + 50) / 100).clamp(1, max_b as i64);
    let _ = fs::write(path, format!("{raw}\n"));
}

pub fn load_timeout_secs(state_dir: &str) -> i32 {
    match fs::read_to_string(format!("{state_dir}/timeout"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
    {
        Some(v @ (0 | 30 | 60 | 120 | 180 | 300)) => v,
        _ => 60,
    }
}

pub fn save_timeout_secs(state_dir: &str, secs: i32) {
    let _ = fs::create_dir_all(state_dir);
    let _ = fs::write(format!("{state_dir}/timeout"), format!("{secs}\n"));
}

pub fn load_saved_brightness(cfg: &ResolvedConfig) -> i32 {
    match fs::read_to_string(format!("{}/brightness", cfg.state_dir))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
    {
        Some(v) if (5..=100).contains(&v) => v,
        _ => read_brightness_pct(cfg).clamp(5, 100),
    }
}

pub fn save_brightness(state_dir: &str, val: i32) {
    let _ = fs::create_dir_all(state_dir);
    let _ = fs::write(format!("{state_dir}/brightness"), format!("{}\n", val.clamp(5, 100)));
}

pub fn is_landscape_saved(state_dir: &str) -> bool {
    fs::read_to_string(format!("{state_dir}/orientation"))
        .map(|s| s.trim().eq_ignore_ascii_case("landscape"))
        .unwrap_or(false)
}

pub fn load_night_red(state_dir: &str) -> (i32, i32, i32, i32) {
    let raw = match fs::read_to_string(format!("{state_dir}/night_red")) {
        Ok(r) => r,
        Err(_) => return (1, 22, 7, 0), // default: Auto 22:00-07:00, Deep Red (0% blue)
    };
    let mut parts = raw.split_whitespace();
    let mode = parts.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(1).clamp(0, 2);
    let start = parts.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(0).clamp(0, 23);
    let end = parts.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(6).clamp(0, 23);
    let color = parts.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(0).clamp(0, 7);
    (mode, start, end, color)
}

pub fn save_night_red(state_dir: &str, mode: i32, start: i32, end: i32, color: i32) {
    let _ = fs::create_dir_all(state_dir);
    let m = mode.clamp(0, 2);
    let st = start.clamp(0, 23);
    let en = end.clamp(0, 23);
    let col = color.clamp(0, 7);
    let _ = fs::write(format!("{state_dir}/night_red"), format!("{m} {st} {en} {col}\n"));
}

pub fn load_clock_font(state_dir: &str) -> i32 {
    fs::read_to_string(format!("{state_dir}/clock_font"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .map(|v| v.clamp(0, 2))
        .unwrap_or(0)
}

pub fn save_clock_font(state_dir: &str, font: i32) {
    let _ = fs::create_dir_all(state_dir);
    let _ = fs::write(format!("{state_dir}/clock_font"), format!("{}\n", font.clamp(0, 2)));
}

pub fn load_accent_theme(state_dir: &str) -> i32 {
    fs::read_to_string(format!("{state_dir}/accent_theme"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .map(|v| v.clamp(0, 11))
        .unwrap_or(0) // default: Amber Gold (0% blue)
}

pub fn save_accent_theme(state_dir: &str, theme: i32) {
    let _ = fs::create_dir_all(state_dir);
    let _ = fs::write(format!("{state_dir}/accent_theme"), format!("{}\n", theme.clamp(0, 11)));
}

pub fn load_ss_card_style(state_dir: &str) -> i32 {
    fs::read_to_string(format!("{state_dir}/ss_card_style"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .map(|v| v.clamp(0, 1))
        .unwrap_or(0) // 0 = Tinted, 1 = Outline
}

pub fn save_ss_card_style(state_dir: &str, style: i32) {
    let _ = fs::create_dir_all(state_dir);
    let _ = fs::write(format!("{state_dir}/ss_card_style"), format!("{}\n", style.clamp(0, 1)));
}

pub fn load_ss_clock_style(state_dir: &str) -> i32 {
    fs::read_to_string(format!("{state_dir}/ss_clock_style"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .map(|v| v.clamp(0, 1))
        .unwrap_or(0) // 0 = Stacked (max size, 0% overlap), 1 = Inline
}

pub fn save_ss_clock_style(state_dir: &str, style: i32) {
    let _ = fs::create_dir_all(state_dir);
    let _ = fs::write(format!("{state_dir}/ss_clock_style"), format!("{}\n", style.clamp(0, 1)));
}

pub fn load_ext_mode(state_dir: &str) -> i32 {
    fs::read_to_string(format!("{state_dir}/ext_mode"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .map(|v| v.clamp(0, 4))
        .unwrap_or(2) // default: 1080p
}

pub fn save_ext_mode(state_dir: &str, mode: i32) {
    let _ = fs::create_dir_all(state_dir);
    let _ = fs::write(format!("{state_dir}/ext_mode"), format!("{}\n", mode.clamp(0, 4)));
}

const S10_POWER_CONF: &str = "/etc/s10-power.conf";

pub fn load_power_profile() -> Option<i32> {
    let text = fs::read_to_string(S10_POWER_CONF).ok()?;
    for line in text.lines() {
        let t = line.trim();
        if let Some(val) = t.strip_prefix("PROFILE=") {
            let v = val.trim().trim_matches('"').trim_matches('\'').to_ascii_lowercase();
            return Some(if v == "normal" || v == "0" { 0 } else { 1 });
        }
    }
    Some(1)
}

pub fn save_power_profile(mode: i32) {
    let val = if mode == 0 { "normal" } else { "power" };
    let existing = fs::read_to_string(S10_POWER_CONF).unwrap_or_default();
    let mut found = false;
    let mut out = String::new();
    for line in existing.lines() {
        if line.trim_start().starts_with("PROFILE=") {
            out.push_str(&format!("PROFILE={val}\n"));
            found = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !found {
        out.push_str(&format!("PROFILE={val}\n"));
    }
    let tmp = format!("{S10_POWER_CONF}.tmp");
    if fs::write(&tmp, out).is_ok() {
        let _ = fs::rename(&tmp, S10_POWER_CONF);
    }
    let _ = Command::new("/usr/bin/systemctl")
        .args(["kill", "-s", "HUP", "s10-power-guard.service"])
        .status();
}

pub fn ext_display_state() -> (bool, usize) {
    let Ok(rd) = fs::read_dir("/sys/class/drm") else {
        return (false, 0);
    };
    for ent in rd.flatten() {
        let name = ent.file_name();
        let s = name.to_string_lossy();
        if s.starts_with("card") && (s.contains("-DP-") || s.contains("-HDMI-")) {
            let st_path = ent.path().join("status");
            if let Ok(st) = fs::read_to_string(st_path) {
                if st.trim() == "connected" {
                    let edid_len = fs::metadata(ent.path().join("edid"))
                        .map(|m| m.len() as usize)
                        .unwrap_or(0);
                    return (true, edid_len);
                }
            }
        }
    }
    (false, 0)
}

#[allow(dead_code)]
pub fn is_ext_display_connected() -> bool {
    ext_display_state().0
}

pub fn current_local_hour() -> i32 {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm = MaybeUninit::<libc::tm>::uninit();
    unsafe { libc::localtime_r(&now, tm.as_mut_ptr()) };
    let tm = unsafe { tm.assume_init() };
    tm.tm_hour as i32
}

pub fn is_night_red_now(mode: i32, start: i32, end: i32) -> bool {
    match mode {
        0 => false,
        2 => true,
        _ => {
            let h = current_local_hour();
            if start == end {
                true
            } else if start < end {
                h >= start && h < end
            } else {
                h >= start || h < end
            }
        }
    }
}

pub fn save_orientation(state_dir: &str, landscape: bool) {
    let _ = fs::create_dir_all(state_dir);
    let v = if landscape { "landscape\n" } else { "portrait\n" };
    let _ = fs::write(format!("{state_dir}/orientation"), v);
}

pub fn load_landscape_flip(state_dir: &str) -> bool {
    fs::read_to_string(format!("{state_dir}/landscape_flip"))
        .map(|s| {
            let t = s.trim();
            t == "1" || t.eq_ignore_ascii_case("true")
        })
        .unwrap_or(false)
}

pub fn save_landscape_flip(state_dir: &str, flip: bool) {
    let _ = fs::create_dir_all(state_dir);
    let _ = fs::write(format!("{state_dir}/landscape_flip"), if flip { "1\n" } else { "0\n" });
}

fn read_trim(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn read_i64(path: &str) -> Option<i64> {
    read_trim(path)?.parse::<i64>().ok()
}

fn read_u64(path: &str) -> Option<u64> {
    read_trim(path)?.parse::<u64>().ok()
}

#[derive(Default, Clone)]
pub struct Snapshot {
    pub time_text: String,
    pub date_short: String,
    pub uptime_text: String,

    pub cpu_pct: f32,
    pub load_1m: String,
    pub c_cur_ghz: [f32; 3],
    pub c_ratio: [f32; 3],
    pub cpu_hist: Vec<f32>,

    pub bat_pct: f32,
    pub bat_pct_int: i32,
    pub bat_plugged: bool,
    pub pwr_mode: i32,
    pub pwr_throttled: bool,
    pub pwr_watts: f32,
    pub bat_v: f32,
    pub bat_temp_c: f32,

    pub ram_used_gib: f32,
    pub ram_total_gib: f32,
    pub swap_used_gib: f32,
    pub swap_total_gib: f32,
    pub disk_used_gib: f32,
    pub disk_total_gib: f32,

    pub temp_cpu_c: f32,
    pub temp_gpu_c: f32,
    pub temp_wlan_c: f32,
    pub temp_pmic_c: f32,

    pub wifi_up: bool,
    pub wifi_ip: String,
    pub wifi_ssid: String,
    pub wan_ip: String,
    pub vpn_tag: String,
    pub vpn_ip: String,
    pub wifi_sig: String,
    pub rx_bps: f32,
    pub tx_bps: f32,
    pub rx_hist: Vec<f32>,
    pub tx_hist: Vec<f32>,
    pub usb_up: bool,

    pub docker: DockerInfo,
    pub failed_units: i32,
}

#[derive(Default, Clone, Debug)]
pub struct DockerContainer {
    pub name: String,
    pub state: String,
    pub status: String,
}

#[derive(Default, Clone, Debug)]
pub struct DockerInfo {
    pub daemon_up: bool,
    pub running: i32,
    pub total: i32,
    pub items: Vec<DockerContainer>,
}

pub fn demo_docker_info() -> DockerInfo {
    DockerInfo {
        daemon_up: true,
        running: 3,
        total: 4,
        items: vec![
            DockerContainer { name: "nginx-proxy".into(), state: "running".into(), status: "Up 3d".into() },
            DockerContainer { name: "portainer".into(), state: "running".into(), status: "Up 3d".into() },
            DockerContainer { name: "redis-cache".into(), state: "running".into(), status: "Up 14h".into() },
            DockerContainer { name: "backup-job".into(), state: "exited".into(), status: "Exited".into() },
        ],
    }
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && matches!(b[*i], b' ' | b'\n' | b'\r' | b'\t') {
        *i += 1;
    }
}

fn parse_json_str(b: &[u8], i: &mut usize) -> Option<String> {
    skip_ws(b, i);
    if *i >= b.len() || b[*i] != b'"' {
        return None;
    }
    *i += 1;
    let mut out = String::new();
    while *i < b.len() {
        let ch = b[*i];
        *i += 1;
        if ch == b'"' {
            return Some(out);
        }
        if ch == b'\\' && *i < b.len() {
            let esc = b[*i];
            *i += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'b' => out.push('\x08'),
                b'f' => out.push('\x0c'),
                b'u' if *i + 4 <= b.len() => {
                    if let Ok(hex) = std::str::from_utf8(&b[*i..*i + 4]) {
                        if let Ok(code) = u32::from_str_radix(hex, 16) {
                            if let Some(c) = char::from_u32(code) {
                                out.push(c);
                            }
                        }
                    }
                    *i += 4;
                }
                _ => out.push(esc as char),
            }
        } else if ch < 0x80 {
            out.push(ch as char);
        } else {
            // Preserve valid UTF-8 sequences
            let start = *i - 1;
            let width = if ch & 0xE0 == 0xC0 { 2 } else if ch & 0xF0 == 0xE0 { 3 } else if ch & 0xF8 == 0xF0 { 4 } else { 1 };
            let end = (start + width).min(b.len());
            if let Ok(s) = std::str::from_utf8(&b[start..end]) {
                out.push_str(s);
            }
            *i = end;
        }
    }
    None
}

fn skip_json_value(b: &[u8], i: &mut usize) {
    skip_ws(b, i);
    if *i >= b.len() {
        return;
    }
    match b[*i] {
        b'"' => {
            let _ = parse_json_str(b, i);
        }
        b'{' | b'[' => {
            let mut depth = 0i32;
            let mut in_str = false;
            while *i < b.len() {
                let c = b[*i];
                *i += 1;
                if in_str {
                    if c == b'\\' && *i < b.len() {
                        *i += 1;
                    } else if c == b'"' {
                        in_str = false;
                    }
                } else {
                    match c {
                        b'"' => in_str = true,
                        b'{' | b'[' => depth += 1,
                        b'}' | b']' => {
                            depth -= 1;
                            if depth <= 0 {
                                return;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {
            while *i < b.len() && !matches!(b[*i], b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t') {
                *i += 1;
            }
        }
    }
}

fn shorten_docker_status(raw: &str) -> String {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("Up ") {
        let rest = rest.split(" (").next().unwrap_or(rest).trim();
        let lower = rest.to_ascii_lowercase();
        if lower.starts_with("less than a second") {
            return "Up <1s".into();
        }
        if lower.starts_with("about a minute") {
            return "Up 1m".into();
        }
        if lower.starts_with("about an hour") {
            return "Up 1h".into();
        }
        let mut parts = rest.split_whitespace();
        if let (Some(n), Some(unit)) = (parts.next(), parts.next()) {
            let u = unit.to_ascii_lowercase();
            let abbr = if u.starts_with("second") {
                "s"
            } else if u.starts_with("minute") {
                "m"
            } else if u.starts_with("hour") {
                "h"
            } else if u.starts_with("day") {
                "d"
            } else if u.starts_with("week") {
                "w"
            } else if u.starts_with("month") {
                "mo"
            } else {
                ""
            };
            if !abbr.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                return format!("Up {n}{abbr}");
            }
        }
        return format!("Up {rest}");
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("exited") {
        "Exited".into()
    } else if lower.starts_with("restarting") {
        "Restart".into()
    } else if lower.starts_with("paused") {
        "Paused".into()
    } else if lower.starts_with("created") {
        "Created".into()
    } else if lower.starts_with("dead") {
        "Dead".into()
    } else if s.len() > 10 {
        s[..10].to_string()
    } else {
        s.to_string()
    }
}

fn parse_docker_containers(body: &[u8]) -> Vec<DockerContainer> {
    let mut out = Vec::new();
    let mut i = 0usize;
    skip_ws(body, &mut i);
    if i >= body.len() || body[i] != b'[' {
        return out;
    }
    i += 1;
    loop {
        skip_ws(body, &mut i);
        if i >= body.len() || body[i] == b']' {
            break;
        }
        if body[i] == b',' {
            i += 1;
            continue;
        }
        if body[i] != b'{' {
            skip_json_value(body, &mut i);
            continue;
        }
        i += 1;
        let mut name = String::new();
        let mut state = String::new();
        let mut status = String::new();
        loop {
            skip_ws(body, &mut i);
            if i >= body.len() || body[i] == b'}' {
                if i < body.len() {
                    i += 1;
                }
                break;
            }
            if body[i] == b',' {
                i += 1;
                continue;
            }
            let Some(key) = parse_json_str(body, &mut i) else {
                break;
            };
            skip_ws(body, &mut i);
            if i < body.len() && body[i] == b':' {
                i += 1;
            }
            match key.as_str() {
                "Names" => {
                    skip_ws(body, &mut i);
                    if i < body.len() && body[i] == b'[' {
                        i += 1;
                        let mut first = true;
                        loop {
                            skip_ws(body, &mut i);
                            if i >= body.len() || body[i] == b']' {
                                if i < body.len() {
                                    i += 1;
                                }
                                break;
                            }
                            if body[i] == b',' {
                                i += 1;
                                continue;
                            }
                            if first {
                                if let Some(n) = parse_json_str(body, &mut i) {
                                    name = n.trim_start_matches('/').to_string();
                                } else {
                                    skip_json_value(body, &mut i);
                                }
                                first = false;
                            } else {
                                skip_json_value(body, &mut i);
                            }
                        }
                    } else {
                        skip_json_value(body, &mut i);
                    }
                }
                "State" => {
                    if let Some(st) = parse_json_str(body, &mut i) {
                        state = st.to_ascii_lowercase();
                    } else {
                        skip_json_value(body, &mut i);
                    }
                }
                "Status" => {
                    if let Some(st) = parse_json_str(body, &mut i) {
                        status = shorten_docker_status(&st);
                    } else {
                        skip_json_value(body, &mut i);
                    }
                }
                _ => skip_json_value(body, &mut i),
            }
        }
        if !name.is_empty() {
            if status.is_empty() {
                status = state.clone();
            }
            out.push(DockerContainer { name, state, status });
        }
    }
    out.sort_by(|a, b| {
        let rank = |st: &str| match st {
            "running" => 0u8,
            "restarting" | "paused" => 1u8,
            _ => 2u8,
        };
        rank(&a.state)
            .cmp(&rank(&b.state))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    out
}

pub fn read_docker_info(sock_path: &str) -> DockerInfo {
    if sock_path.is_empty() {
        return DockerInfo::default();
    }
    let mut stream = match UnixStream::connect(sock_path) {
        Ok(s) => s,
        Err(_) => return DockerInfo::default(),
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let req = b"GET /containers/json?all=true HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    if stream.write_all(req).is_err() {
        return DockerInfo::default();
    }
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let max_bytes: usize = 512 * 1024;
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(max_bytes.saturating_sub(buf.len()));
                buf.extend_from_slice(&tmp[..take]);
                if buf.len() >= max_bytes {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let Some(hdr_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return DockerInfo::default();
    };
    let header = &buf[..hdr_end];
    if !header.starts_with(b"HTTP/1.0 200") && !header.starts_with(b"HTTP/1.1 200") {
        return DockerInfo::default();
    }
    let body = &buf[hdr_end + 4..];
    let items = parse_docker_containers(body);
    let running = items.iter().filter(|c| c.state == "running").count() as i32;
    let total = items.len() as i32;
    DockerInfo {
        daemon_up: true,
        running,
        total,
        items,
    }
}

struct ThermalPaths {
    cpu: Vec<PathBuf>,
    gpu: Vec<PathBuf>,
    wlan: Vec<PathBuf>,
    pmic: Vec<PathBuf>,
}

impl ThermalPaths {
    fn discover(cfg: &ResolvedConfig) -> Self {
        let mut out = Self {
            cpu: Vec::new(),
            gpu: Vec::new(),
            wlan: Vec::new(),
            pmic: Vec::new(),
        };
        if !cfg.has_thermal {
            return out;
        }
        let Ok(entries) = fs::read_dir("/sys/class/thermal") else {
            return out;
        };
        let matches_any = |ty: &str, prefixes: &[String]| -> bool {
            let low = ty.to_ascii_lowercase();
            prefixes.iter().any(|p| !p.is_empty() && low.contains(&p.to_ascii_lowercase()))
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("thermal_zone") {
                continue;
            }
            let Ok(ty) = fs::read_to_string(p.join("type")) else {
                continue;
            };
            let ty = ty.trim();
            let tp = p.join("temp");
            if matches_any(ty, &cfg.thermal_cpu_prefixes) {
                out.cpu.push(tp);
            } else if matches_any(ty, &cfg.thermal_gpu_prefixes) {
                out.gpu.push(tp);
            } else if matches_any(ty, &cfg.thermal_wlan_prefixes) {
                out.wlan.push(tp);
            } else if matches_any(ty, &cfg.thermal_pmic_prefixes) {
                out.pmic.push(tp);
            }
        }
        out
    }

    fn max_c(paths: &[PathBuf]) -> f32 {
        let mut best = 0.0f32;
        for p in paths {
            if let Ok(s) = fs::read_to_string(p) {
                if let Ok(mc) = s.trim().parse::<f32>() {
                    let c = mc / 1000.0;
                    if c > best && c < 150.0 {
                        best = c;
                    }
                }
            }
        }
        best
    }
}

pub struct Telemetry {
    cfg: ResolvedConfig,
    thermals: ThermalPaths,
    prev_cpu: Option<(u64, u64)>,
    prev_net: Option<(Instant, u64, u64)>,
    wifi_sig_cache: String,
    wifi_ssid_cache: String,
    last_iw: Option<Instant>,
    disk_cache: (f32, f32),
    last_disk: Option<Instant>,
    docker_cache: DockerInfo,
    last_docker: Option<Instant>,
    wan_ip_shared: Arc<Mutex<String>>,
    wan_fetching: Arc<AtomicBool>,
    last_wan: Option<Instant>,
    failed_cache: i32,
    last_failed: Option<Instant>,
    max_freq_khz: [f32; 3],
    cpu_hist: VecDeque<f32>,
    rx_hist: VecDeque<f32>,
    tx_hist: VecDeque<f32>,
}

impl Telemetry {
    pub fn new(cfg: &ResolvedConfig) -> Self {
        let mut max_freq_khz = [1_000_000.0_f32; 3];
        for (i, pol) in cfg.cpu_policies.iter().take(3).enumerate() {
            let p1 = format!("/sys/devices/system/cpu/cpufreq/{pol}/cpuinfo_max_freq");
            let p2 = format!("/sys/devices/system/cpu/cpufreq/{pol}/scaling_max_freq");
            if let Some(v) = read_u64(&p1).or_else(|| read_u64(&p2)) {
                if v > 0 {
                    max_freq_khz[i] = v as f32;
                }
            }
        }
        Self {
            cfg: cfg.clone(),
            thermals: ThermalPaths::discover(cfg),
            prev_cpu: None,
            prev_net: None,
            wifi_sig_cache: String::new(),
            wifi_ssid_cache: String::new(),
            last_iw: None,
            disk_cache: (0.0, 0.0),
            last_disk: None,
            docker_cache: DockerInfo::default(),
            last_docker: None,
            wan_ip_shared: Arc::new(Mutex::new(String::new())),
            wan_fetching: Arc::new(AtomicBool::new(false)),
            last_wan: None,
            failed_cache: 0,
            last_failed: None,
            max_freq_khz,
            cpu_hist: VecDeque::from(vec![0.0; HISTORY_LEN]),
            rx_hist: VecDeque::from(vec![0.0; HISTORY_LEN]),
            tx_hist: VecDeque::from(vec![0.0; HISTORY_LEN]),
        }
    }

    pub fn sample(&mut self, query_iw: bool) -> Snapshot {
        let mut s = Snapshot::default();
        let (time_text, date_short) = format_local_time();
        s.time_text = time_text;
        s.date_short = date_short;

        if let Some(up) = read_trim("/proc/uptime")
            .and_then(|t| t.split_whitespace().next().and_then(|n| n.parse::<f64>().ok()))
        {
            let secs = up as u64;
            let days = secs / 86400;
            let hrs = (secs % 86400) / 3600;
            let mins = (secs % 3600) / 60;
            s.uptime_text = if days > 0 {
                format!("{days}d {hrs}h")
            } else if hrs > 0 {
                format!("{hrs}h {mins}m")
            } else {
                format!("{mins}m")
            };
        }

        if let Some((total, idle)) = read_cpu_stat() {
            if let Some((pt, pi)) = self.prev_cpu {
                let dt = total.saturating_sub(pt);
                let di = idle.saturating_sub(pi);
                if dt > 0 {
                    s.cpu_pct = ((dt.saturating_sub(di)) as f32 / dt as f32).clamp(0.0, 1.0);
                }
            }
            self.prev_cpu = Some((total, idle));
        }
        self.cpu_hist.pop_front();
        self.cpu_hist.push_back(s.cpu_pct);
        s.cpu_hist = self.cpu_hist.iter().copied().collect();

        if let Some(la) = read_trim("/proc/loadavg") {
            if let Some(first) = la.split_whitespace().next() {
                s.load_1m = format!("load {first}");
            }
        }

        for (i, pol) in self.cfg.cpu_policies.iter().take(3).enumerate() {
            let p = format!("/sys/devices/system/cpu/cpufreq/{pol}/scaling_cur_freq");
            if let Some(khz) = read_u64(&p) {
                s.c_cur_ghz[i] = khz as f32 / 1_000_000.0;
                s.c_ratio[i] = (khz as f32 / self.max_freq_khz[i]).clamp(0.0, 1.0);
            }
        }

        let (ram_u, ram_t, sw_u, sw_t) = read_meminfo();
        s.ram_used_gib = ram_u;
        s.ram_total_gib = ram_t;
        s.swap_used_gib = sw_u;
        s.swap_total_gib = sw_t;

        let now_disk = Instant::now();
        if self.last_disk.map(|t| now_disk.duration_since(t).as_secs() >= 60).unwrap_or(true) {
            self.disk_cache = read_disk_root();
            self.last_disk = Some(now_disk);
        }
        s.disk_used_gib = self.disk_cache.0;
        s.disk_total_gib = self.disk_cache.1;

        if self.cfg.has_battery {
            if let Some(bat_dir) = self.cfg.battery_dir.as_deref() {
                let cap = read_i64(&format!("{bat_dir}/capacity")).unwrap_or(0);
                s.bat_pct_int = cap.clamp(0, 100) as i32;
                s.bat_pct = s.bat_pct_int as f32 / 100.0;
                let bat_status = read_trim(&format!("{bat_dir}/status")).unwrap_or_default();
                let bat_pwr_uw = read_i64(&format!("{bat_dir}/power_now")).unwrap_or(0);
                let (usb_online, chg_status, chg_en, chg_cc_ua, chg_pwr_uw) =
                    if let Some(chg_dir) = self.cfg.charger_dir.as_deref() {
                        (
                            read_i64(&format!("{chg_dir}/online")).unwrap_or(0) > 0,
                            read_trim(&format!("{chg_dir}/status")).unwrap_or_default(),
                            read_i64(&format!("{chg_dir}/charge_enabled")).unwrap_or(1),
                            read_i64(&format!("{chg_dir}/constant_charge_current"))
                                .unwrap_or(self.cfg.throttle_current_ua.saturating_add(1)),
                            read_i64(&format!("{chg_dir}/power_now")).unwrap_or(0),
                        )
                    } else {
                        (false, String::new(), 1, self.cfg.throttle_current_ua.saturating_add(1), 0)
                    };
                s.bat_plugged = bat_status.eq_ignore_ascii_case("Charging")
                    || usb_online
                    || chg_status.eq_ignore_ascii_case("Charging")
                    || chg_status.eq_ignore_ascii_case("Not charging");
                if usb_online && (chg_en == 0 || chg_status.eq_ignore_ascii_case("Not charging")) {
                    s.pwr_mode = 2; // USB bypass (BUCK direct power)
                    s.pwr_watts = (chg_pwr_uw.abs() as f32) / 1_000_000.0;
                } else if usb_online || bat_status.eq_ignore_ascii_case("Charging") {
                    s.pwr_mode = 1; // Charging
                    s.pwr_watts = (chg_pwr_uw.abs() as f32) / 1_000_000.0;
                    s.pwr_throttled = chg_cc_ua <= self.cfg.throttle_current_ua;
                } else {
                    s.pwr_mode = 0; // Discharging on battery
                    s.pwr_watts = -((bat_pwr_uw.abs() as f32) / 1_000_000.0);
                }
                s.bat_v = read_i64(&format!("{bat_dir}/voltage_now")).unwrap_or(0) as f32 / 1_000_000.0;
                s.bat_temp_c = read_i64(&format!("{bat_dir}/temp")).unwrap_or(0) as f32 / 10.0;
            }
        }

        if self.cfg.has_thermal {
            s.temp_cpu_c = ThermalPaths::max_c(&self.thermals.cpu);
            s.temp_gpu_c = ThermalPaths::max_c(&self.thermals.gpu);
            s.temp_wlan_c = ThermalPaths::max_c(&self.thermals.wlan);
            s.temp_pmic_c = ThermalPaths::max_c(&self.thermals.pmic);
        }

        let net_if = self.cfg.primary_iface.as_str();
        let wifi_if = self.cfg.wifi_iface.as_str();
        let sec_if = self.cfg.secondary_iface.as_str();
        if !net_if.is_empty() {
            let st = read_trim(&format!("/sys/class/net/{net_if}/operstate")).unwrap_or_default();
            s.wifi_up = st == "up";
            s.wifi_ip = get_ipv4(net_if).unwrap_or_else(|| if s.wifi_up { "no IP".into() } else { "offline".into() });
        } else {
            s.wifi_up = false;
            s.wifi_ip = "offline".into();
        }

        s.usb_up = if !sec_if.is_empty() {
            read_trim(&format!("/sys/class/net/{sec_if}/operstate")).unwrap_or_default() == "up"
        } else {
            false
        };

        let rx = if !net_if.is_empty() { read_u64(&format!("/sys/class/net/{net_if}/statistics/rx_bytes")).unwrap_or(0) } else { 0 };
        let tx = if !net_if.is_empty() { read_u64(&format!("/sys/class/net/{net_if}/statistics/tx_bytes")).unwrap_or(0) } else { 0 };
        let inst = Instant::now();
        if let Some((pt, prx, ptx)) = self.prev_net {
            let secs = inst.duration_since(pt).as_secs_f32().max(0.1);
            s.rx_bps = rx.saturating_sub(prx) as f32 / secs;
            s.tx_bps = tx.saturating_sub(ptx) as f32 / secs;
        }
        self.prev_net = Some((inst, rx, tx));
        self.rx_hist.pop_front();
        self.rx_hist.push_back(s.rx_bps);
        self.tx_hist.pop_front();
        self.tx_hist.push_back(s.tx_bps);
        s.rx_hist = self.rx_hist.iter().copied().collect();
        s.tx_hist = self.tx_hist.iter().copied().collect();

        if self.cfg.has_wifi && !wifi_if.is_empty() && query_iw && s.wifi_up {
            let need = self
                .last_iw
                .map(|t| inst.duration_since(t).as_secs() >= 5)
                .unwrap_or(true);
            if need {
                self.wifi_sig_cache = query_wifi_sig(wifi_if);
                self.wifi_ssid_cache = crate::wifi::current_ssid(wifi_if);
                self.last_iw = Some(inst);
            }
        } else if !s.wifi_up || !self.cfg.has_wifi {
            self.wifi_sig_cache.clear();
            self.wifi_ssid_cache.clear();
        }
        s.wifi_sig = self.wifi_sig_cache.clone();
        s.wifi_ssid = self.wifi_ssid_cache.clone();

        if self.cfg.has_docker {
            if self.last_docker.map(|t| inst.duration_since(t).as_secs() >= 5).unwrap_or(true) {
                self.docker_cache = read_docker_info(&self.cfg.docker_sock);
                self.last_docker = Some(inst);
            }
            s.docker = self.docker_cache.clone();
        }

        if let Some((tag, ip)) = get_vpn_ipv4() {
            s.vpn_tag = tag;
            s.vpn_ip = ip;
        }

        let net_online = s.wifi_up || s.usb_up;
        if net_online {
            if query_iw {
                let cached = self.wan_ip_shared.lock().map(|g| g.clone()).unwrap_or_default();
                let interval = if cached.is_empty() { 30 } else { 300 };
                let due = self.last_wan.map(|t| inst.duration_since(t).as_secs() >= interval).unwrap_or(true);
                if due && !self.wan_fetching.swap(true, Ordering::AcqRel) {
                    self.last_wan = Some(inst);
                    let shared = self.wan_ip_shared.clone();
                    let flag = self.wan_fetching.clone();
                    thread::spawn(move || {
                        let ip = fetch_wan_ip();
                        if let Ok(mut g) = shared.lock() {
                            *g = ip;
                        }
                        flag.store(false, Ordering::Release);
                    });
                }
            }
            s.wan_ip = self.wan_ip_shared.lock().map(|g| g.clone()).unwrap_or_default();
        } else {
            if let Ok(mut g) = self.wan_ip_shared.lock() {
                g.clear();
            }
            self.last_wan = None;
        }

        if self.last_failed.map(|t| inst.duration_since(t).as_secs() >= 15).unwrap_or(true) {
            self.failed_cache = read_failed_units();
            self.last_failed = Some(inst);
        }
        s.failed_units = self.failed_cache;

        s
    }
}

pub fn fmt_rate(bps: f32) -> String {
    if bps >= 1_048_576.0 {
        format!("{:.1}M/s", bps / 1_048_576.0)
    } else if bps >= 1024.0 {
        format!("{:.0}K/s", bps / 1024.0)
    } else {
        format!("{:.0}B/s", bps)
    }
}

fn read_cpu_stat() -> Option<(u64, u64)> {
    let text = fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?;
    let mut vals = line.split_whitespace().skip(1).filter_map(|s| s.parse::<u64>().ok());
    let user = vals.next()?;
    let nice = vals.next()?;
    let system = vals.next()?;
    let idle = vals.next()?;
    let iowait = vals.next().unwrap_or(0);
    let irq = vals.next().unwrap_or(0);
    let softirq = vals.next().unwrap_or(0);
    let steal = vals.next().unwrap_or(0);
    Some((user + nice + system + idle + iowait + irq + softirq + steal, idle + iowait))
}

fn read_meminfo() -> (f32, f32, f32, f32) {
    let Ok(text) = fs::read_to_string("/proc/meminfo") else {
        return (0.0, 0.0, 0.0, 0.0);
    };
    let mut mem_total = 0u64;
    let mut mem_avail = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(k) = it.next() else { continue };
        let Some(v) = it.next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        match k {
            "MemTotal:" => mem_total = v,
            "MemAvailable:" => mem_avail = v,
            "SwapTotal:" => swap_total = v,
            "SwapFree:" => swap_free = v,
            _ => {}
        }
    }
    let kib_to_gib = 1024.0 * 1024.0;
    (
        mem_total.saturating_sub(mem_avail) as f32 / kib_to_gib,
        mem_total as f32 / kib_to_gib,
        swap_total.saturating_sub(swap_free) as f32 / kib_to_gib,
        swap_total as f32 / kib_to_gib,
    )
}

pub fn fetch_wan_ip() -> String {
    for url in ["https://api.ipify.org", "https://ifconfig.me/ip"] {
        if let Ok(out) = Command::new("/usr/bin/curl")
            .args(["-fsS", "--max-time", "3", "-4", url])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if let Ok(ip) = s.parse::<Ipv4Addr>() {
                    return ip.to_string();
                }
            }
        }
    }
    String::new()
}

fn read_failed_units() -> i32 {
    let Ok(out) = Command::new("/usr/bin/systemctl")
        .args(["--failed", "--no-legend", "--no-pager", "--plain"])
        .output()
    else {
        return 0;
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count() as i32
}

fn get_vpn_ipv4() -> Option<(String, String)> {
    let mut best: Option<(u8, String, String)> = None;
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
            return None;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let entry = &*cur;
            if !entry.ifa_name.is_null()
                && !entry.ifa_addr.is_null()
                && (entry.ifa_flags & libc::IFF_UP as u32) != 0
                && (*entry.ifa_addr).sa_family as i32 == libc::AF_INET
            {
                let name = CStr::from_ptr(entry.ifa_name).to_string_lossy();
                let hit = if name.starts_with("tailscale") {
                    Some((0u8, "TS"))
                } else if name.starts_with("zt") {
                    Some((1u8, "ZT"))
                } else if name.starts_with("wg") {
                    Some((2u8, "WG"))
                } else if name.starts_with("tun") || name.starts_with("tap") || name.starts_with("utun") {
                    Some((3u8, "VPN"))
                } else {
                    None
                };
                if let Some((prio, tag)) = hit {
                    let sin = &*(entry.ifa_addr as *const libc::sockaddr_in);
                    let b = sin.sin_addr.s_addr.to_ne_bytes();
                    let ip = format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]);
                    if best.as_ref().map(|(bp, _, _)| prio < *bp).unwrap_or(true) {
                        best = Some((prio, tag.to_string(), ip));
                    }
                }
            }
            cur = entry.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    best.map(|(_, tag, ip)| (tag, ip))
}

fn read_disk_root() -> (f32, f32) {
    let path = CString::new("/").unwrap();
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return (0.0, 0.0);
    }
    let st = unsafe { stat.assume_init() };
    let bsize = st.f_frsize as f64;
    let total = (st.f_blocks as f64) * bsize;
    let avail = (st.f_bavail as f64) * bsize;
    let gib = 1024.0 * 1024.0 * 1024.0;
    (((total - avail).max(0.0) / gib) as f32, (total / gib) as f32)
}

fn get_ipv4(ifname: &str) -> Option<String> {
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
            return None;
        }
        let mut cur = ifap;
        let mut result = None;
        while !cur.is_null() {
            let entry = &*cur;
            if !entry.ifa_name.is_null() && !entry.ifa_addr.is_null() {
                let name = CStr::from_ptr(entry.ifa_name).to_string_lossy();
                if name == ifname && (*entry.ifa_addr).sa_family as i32 == libc::AF_INET {
                    let sin = &*(entry.ifa_addr as *const libc::sockaddr_in);
                    let bytes = sin.sin_addr.s_addr.to_ne_bytes();
                    result = Some(format!("{}.{}.{}.{}", bytes[0], bytes[1], bytes[2], bytes[3]));
                    break;
                }
            }
            cur = entry.ifa_next;
        }
        libc::freeifaddrs(ifap);
        result
    }
}

fn query_wifi_sig(iface: &str) -> String {
    if iface.is_empty() {
        return String::new();
    }
    let bin = if let Ok(path_var) = std::env::var("PATH") {
        path_var
            .split(':')
            .map(|d| Path::new(d).join("iw"))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| "/usr/sbin/iw".to_string())
    } else {
        "/usr/sbin/iw".to_string()
    };
    let Ok(out) = Command::new(bin).args(["dev", iface, "link"]).output() else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut sig = String::new();
    let mut band = "";
    for line in text.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("signal: ") {
            sig = v.replace(" dBm", "dBm");
        } else if let Some(v) = t.strip_prefix("freq: ") {
            if let Ok(f) = v.parse::<f32>() {
                band = if f >= 5000.0 { "5G" } else { "2.4G" };
            }
        }
    }
    if !band.is_empty() && !sig.is_empty() {
        format!("{band} {sig}")
    } else {
        sig
    }
}

pub fn format_local_time() -> (String, String) {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm = MaybeUninit::<libc::tm>::uninit();
    unsafe { libc::localtime_r(&now, tm.as_mut_ptr()) };
    let tm = unsafe { tm.assume_init() };
    let weekdays = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let wd = weekdays.get(tm.tm_wday as usize).copied().unwrap_or("");
    let mo = months.get(tm.tm_mon as usize).copied().unwrap_or("");
    (format!("{:02}:{:02}", tm.tm_hour, tm.tm_min), format!("{wd}, {mo} {:02}, {}", tm.tm_mday, tm.tm_year + 1900))
}

pub fn format_local_date_parts() -> (String, String, String) {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm = MaybeUninit::<libc::tm>::uninit();
    unsafe { libc::localtime_r(&now, tm.as_mut_ptr()) };
    let tm = unsafe { tm.assume_init() };
    let weekdays = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let wd = weekdays.get(tm.tm_wday as usize).copied().unwrap_or("");
    let mo = months.get(tm.tm_mon as usize).copied().unwrap_or("");
    (format!("{:02}", tm.tm_mday), wd.to_string(), format!("{mo} {}", tm.tm_year + 1900))
}
