mod config;
mod sysinfo;
mod weather;
mod wifi;

use slint::{Color, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::mem::MaybeUninit;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use config::{load_margins, save_margins, ResolvedConfig, SafeArea};
use sysinfo::{
    demo_docker_info, ext_display_state, fetch_wan_ip, fmt_rate, format_local_time,
    is_landscape_saved, is_lite_mode_saved, is_night_red_now, load_clock_font, load_ext_mode,
    load_night_red, load_saved_brightness, load_timeout_secs, now_epoch, read_brightness_pct,
    read_deadline, save_brightness, save_clock_font, save_ext_mode, save_lite_mode,
    save_night_red, save_orientation, save_timeout_secs, set_brightness_pct, write_deadline,
    Snapshot, Telemetry,
};
use weather::WeatherFetcher;

const DIM_SECS: i64 = 10;
const SS_POSITIONS: [(f32, f32); 12] = [
    ( 0.00,  0.00), ( 0.65, -0.55), (-0.70,  0.45), ( 0.45,  0.75),
    (-0.55, -0.70), ( 0.90,  0.15), (-0.85, -0.20), ( 0.25, -0.90),
    (-0.20,  0.90), ( 0.75,  0.55), (-0.65, -0.45), ( 0.15,  0.30),
];

extern "C" {
    fn nodepane_drm_set_dpms(on: libc::c_int, card_path: *const libc::c_char) -> libc::c_int;
    fn nodepane_drm_ext_set_mode(
        card_path: *const libc::c_char,
        preset: libc::c_int,
        label_out: *mut libc::c_char,
        label_cap: libc::c_int,
    ) -> libc::c_int;
    fn nodepane_drm_ext_cleanup(card_path: *const libc::c_char) -> libc::c_int;
    fn malloc_trim(pad: libc::size_t) -> libc::c_int;
}

fn apply_ext_mode(cfg: &ResolvedConfig, preset: i32) -> (libc::c_int, String) {
    let c_card = CString::new(cfg.drm_card.as_str()).unwrap_or_else(|_| CString::new("auto").unwrap());
    let mut buf = [0u8; 64];
    let rc = unsafe {
        nodepane_drm_ext_set_mode(
            c_card.as_ptr(),
            preset,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len() as libc::c_int,
        )
    };
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let label = String::from_utf8_lossy(&buf[..end]).into_owned();
    eprintln!("ext-dp: preset={preset} -> '{label}' (rc={rc})");
    (rc, label)
}

fn cleanup_ext_mode(cfg: &ResolvedConfig) {
    let c_card = CString::new(cfg.drm_card.as_str()).unwrap_or_else(|_| CString::new("auto").unwrap());
    unsafe { nodepane_drm_ext_cleanup(c_card.as_ptr()); }
}

fn write_state(cfg: &ResolvedConfig, on: bool) {
    let _ = fs::create_dir_all(&cfg.run_dir);
    let _ = fs::write(cfg.state_path(), if on { "on\n" } else { "off\n" });
}

fn write_pid(cfg: &ResolvedConfig) {
    let _ = fs::create_dir_all(&cfg.run_dir);
    let _ = fs::write(cfg.pid_path(), format!("{}\n", std::process::id()));
}

fn dim_level(saved: i32) -> i32 {
    ((saved * 25) / 100).max(5)
}

fn split_hh_mm(t: &str) -> (&str, &str) {
    t.split_once(':').unwrap_or(("--", "--"))
}

fn ss_sub_from_snap(s: &Snapshot) -> String {
    let label = match s.pwr_mode {
        2 => "BYPASS",
        1 if s.pwr_throttled => "THROTTLE",
        1 => "CHARGE",
        _ => "BAT",
    };
    let watts = match s.pwr_mode {
        2 => format!("{:.1}W", s.pwr_watts),
        1 => format!("+{:.1}W", s.pwr_watts),
        _ => format!("-{:.1}W", s.pwr_watts.abs()),
    };
    format!("{}% {} {}", s.bat_pct_int, label, watts)
}

slint::include_modules!();

fn liquid_wave(ratio: f32, phase: f32, amp: f32, freq: f32) -> String {
    let r = ratio.clamp(0.0, 1.0);
    let fill = 0.20 + r * 0.66;
    let base_y = 160.0 * (1.0 - fill);
    let steps = 20usize;
    let dx = 200.0 / steps as f32;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let x = i as f32 * dx;
        let t = x / 200.0 * std::f32::consts::TAU * freq + phase;
        let y = (base_y + t.sin() * amp + (t * 0.5 + 1.1).cos() * (amp * 0.4)).clamp(4.0, 158.0);
        pts.push((x, y));
    }
    cubic_area_path(&pts, 200.0, 160.0)
}

fn smooth_series(values: &[f32], passes: usize) -> Vec<f32> {
    let mut cur = values.to_vec();
    if cur.len() < 3 {
        return cur;
    }
    for _ in 0..passes {
        let mut next = cur.clone();
        for i in 1..(cur.len() - 1) {
            next[i] = 0.22 * cur[i - 1] + 0.56 * cur[i] + 0.22 * cur[i + 1];
        }
        next[0] = 0.72 * cur[0] + 0.28 * cur[1];
        let n = cur.len();
        next[n - 1] = 0.28 * cur[n - 2] + 0.72 * cur[n - 1];
        cur = next;
    }
    cur
}

fn smooth_wave_area(values: &[f32], max_v: f32, passes: usize, min_floor: f32) -> String {
    if values.len() < 2 {
        return "M 0 80 L 0 74 L 200 74 L 200 80 Z".to_string();
    }
    let smoothed = smooth_series(values, passes);
    let out_n = 21usize;
    let m = max_v.max(1e-3);
    let mut pts = Vec::with_capacity(out_n);
    let last_idx = (smoothed.len() - 1) as f32;
    for i in 0..out_n {
        let pos = (i as f32 / (out_n - 1) as f32) * last_idx;
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(smoothed.len() - 1);
        let frac = pos - lo as f32;
        let v = smoothed[lo] * (1.0 - frac) + smoothed[hi] * frac;
        let norm = (v / m).clamp(0.0, 1.0);
        let h_frac = min_floor + norm * (0.86 - min_floor);
        let x = i as f32 * (200.0 / (out_n - 1) as f32);
        let y = (80.0 * (1.0 - h_frac)).clamp(4.0, 78.0);
        pts.push((x, y));
    }
    cubic_area_path(&pts, 200.0, 80.0)
}

fn cubic_area_path(pts: &[(f32, f32)], w: f32, h: f32) -> String {
    let n = pts.len();
    if n < 2 {
        return format!("M 0 {h:.1} L {w:.1} {h:.1} Z");
    }
    let mut path = String::with_capacity(n * 32 + 32);
    let _ = write!(path, "M {:.1} {:.1}", pts[0].0, pts[0].1);
    for i in 0..(n - 1) {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < n { pts[i + 2] } else { pts[n - 1] };
        let c1x = p1.0 + (p2.0 - p0.0) / 6.0;
        let c1y = (p1.1 + (p2.1 - p0.1) / 6.0).clamp(0.0, h);
        let c2x = p2.0 - (p3.0 - p1.0) / 6.0;
        let c2y = (p2.1 - (p3.1 - p1.1) / 6.0).clamp(0.0, h);
        let _ = write!(
            path,
            " C {c1x:.1} {c1y:.1} {c2x:.1} {c2y:.1} {:.1} {:.1}",
            p2.0, p2.1
        );
    }
    let _ = write!(path, " L {w:.1} {h:.1} L 0 {h:.1} Z");
    path
}

fn temp_color(c: f32) -> Color {
    if c >= 70.0 {
        Color::from_rgb_u8(251, 113, 133)
    } else if c >= 50.0 {
        Color::from_rgb_u8(251, 191, 36)
    } else if c >= 38.0 {
        Color::from_rgb_u8(52, 211, 153)
    } else {
        Color::from_rgb_u8(56, 189, 248)
    }
}

fn temp_ratio(c: f32) -> f32 {
    ((c - 20.0) / 65.0).clamp(0.06, 1.0)
}

fn bat_temp_color(c: f32) -> Color {
    if c >= 42.0 {
        Color::from_rgb_u8(251, 113, 133)
    } else if c >= 36.0 {
        Color::from_rgb_u8(251, 191, 36)
    } else if c >= 25.0 {
        Color::from_rgb_u8(52, 211, 153)
    } else {
        Color::from_rgb_u8(56, 189, 248)
    }
}

fn bat_temp_ratio(c: f32) -> f32 {
    ((c - 15.0) / 35.0).clamp(0.06, 1.0)
}

fn apply_deadline(run_dir: &str, timeout_secs: i32) {
    if timeout_secs > 0 {
        write_deadline(run_dir, now_epoch() + timeout_secs as i64);
    } else {
        write_deadline(run_dir, 0);
    }
}

fn pin_to_cpus(cpus: &[usize]) {
    if cpus.is_empty() {
        return;
    }
    unsafe {
        let mut set = MaybeUninit::<libc::cpu_set_t>::zeroed().assume_init();
        libc::CPU_ZERO(&mut set);
        for cpu in cpus {
            libc::CPU_SET(*cpu, &mut set);
        }
        let rc = libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set);
        if rc != 0 {
            eprintln!("lite-mode: sched_setaffinity({cpus:?}) failed: rc={rc}");
        }
    }
}

fn htop_bar(ratio: f32, width: usize) -> String {
    let r = ratio.clamp(0.0, 1.0);
    let filled = ((r * width as f32).round() as usize).min(width);
    let mut s = String::with_capacity(width * 3);
    for _ in 0..filled {
        s.push('█');
    }
    for _ in filled..width {
        s.push('░');
    }
    s
}

fn htop_sparkline(values: &[f32], max_val: f32, width: usize) -> String {
    const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if width == 0 {
        return String::new();
    }
    let denom = max_val.max(0.0001);
    let mut s = String::with_capacity(width * 3);
    let n = values.len();
    if n == 0 {
        for _ in 0..width {
            s.push(BLOCKS[0]);
        }
        return s;
    }
    for i in 0..width {
        let idx = if width == 1 {
            n - 1
        } else {
            (i * (n - 1)) / (width - 1)
        };
        let norm = (values[idx] / denom).clamp(0.0, 1.0);
        let level = ((norm * 7.0).round() as usize).min(7);
        s.push(BLOCKS[level]);
    }
    s
}

fn docker_state_color(state: &str) -> Color {
    match state {
        "running" => Color::from_rgb_u8(0x34, 0xd3, 0x99),
        "restarting" | "paused" => Color::from_rgb_u8(0xfb, 0xbf, 0x24),
        "dead" => Color::from_rgb_u8(0xf8, 0x71, 0x71),
        _ => Color::from_rgb_u8(0x64, 0x74, 0x8b),
    }
}

fn to_ui_data(s: &Snapshot, phase: f32, lite_mode: bool) -> DashboardData {
    let dk = &s.docker;
    let slot_cap = if dk.items.len() > 4 { 3 } else { 4 };
    let slot_name = |idx: usize| -> String {
        if idx < slot_cap {
            dk.items.get(idx).map(|c| c.name.clone()).unwrap_or_default()
        } else {
            String::new()
        }
    };
    let slot_status = |idx: usize| -> String {
        if idx < slot_cap {
            dk.items.get(idx).map(|c| c.status.clone()).unwrap_or_default()
        } else {
            String::new()
        }
    };
    let slot_color = |idx: usize| -> Color {
        if idx < slot_cap {
            dk.items.get(idx).map(|c| docker_state_color(&c.state)).unwrap_or_else(|| Color::from_rgb_u8(0x64, 0x74, 0x8b))
        } else {
            Color::from_rgb_u8(0x64, 0x74, 0x8b)
        }
    };
    let ram_ratio = if s.ram_total_gib > 0.0 {
        (s.ram_used_gib / s.ram_total_gib).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let disk_ratio = if s.disk_total_gib > 0.0 {
        (s.disk_used_gib / s.disk_total_gib).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let max_cpu = s.cpu_hist.iter().copied().fold(0.35_f32, f32::max);
    let max_rx = s.rx_hist.iter().copied().fold(4096.0_f32, f32::max);

    let cpu_hot = if s.cpu_pct >= 0.80 {
        2
    } else if s.cpu_pct >= 0.50 {
        1
    } else {
        0
    };

    DashboardData {
        time_text: s.time_text.clone().into(),
        date_short: s.date_short.clone().into(),
        uptime_text: s.uptime_text.clone().into(),

        cpu_text: format!("{:.0}%", s.cpu_pct * 100.0).into(),
        cpu_sub: s.load_1m.clone().into(),
        cpu_hot,
        cpu_wave: if lite_mode { String::new() } else { smooth_wave_area(&s.cpu_hist, max_cpu, 3, 0.14) }.into(),
        c0_ratio: s.c_ratio[0],
        c0_text: format!("{:.1}G", s.c_cur_ghz[0]).into(),
        c1_ratio: s.c_ratio[1],
        c1_text: format!("{:.1}G", s.c_cur_ghz[1]).into(),
        c2_ratio: s.c_ratio[2],
        c2_text: format!("{:.1}G", s.c_cur_ghz[2]).into(),

        bat_pct: s.bat_pct_int,
        bat_ratio: s.bat_pct,
        bat_plugged: s.bat_plugged,
        pwr_mode: s.pwr_mode,
        pwr_label: match s.pwr_mode {
            2 => "BYPASS",
            1 if s.pwr_throttled => "THROTTLE",
            1 => "CHARGE",
            _ => "BAT",
        }.into(),
        pwr_watts: match s.pwr_mode {
            2 => format!("{:.1}W", s.pwr_watts),
            1 => format!("+{:.1}W", s.pwr_watts),
            _ => format!("-{:.1}W", s.pwr_watts.abs()),
        }.into(),
        pwr_color: match s.pwr_mode {
            2 => Color::from_rgb_u8(0x38, 0xbd, 0xf8),
            1 if s.pwr_throttled => Color::from_rgb_u8(0xfb, 0x92, 0x3c),
            1 => Color::from_rgb_u8(0xfd, 0xe0, 0x47),
            _ => Color::from_rgb_u8(0x8e, 0xa0, 0xba),
        },
        bat_v_text: format!("{:.2}V", s.bat_v).into(),

        ram_text: format!("{:.0}%", ram_ratio * 100.0).into(),
        ram_sub: {
            let sw_mib = s.swap_used_gib * 1024.0;
            if sw_mib >= 100.0 {
                format!("{:.1}/{:.1}G · z{:.1}G", s.ram_used_gib, s.ram_total_gib, s.swap_used_gib)
            } else if sw_mib >= 10.0 {
                format!("{:.1}/{:.1}G · z{:.0}M", s.ram_used_gib, s.ram_total_gib, sw_mib)
            } else {
                format!("{:.1}/{:.1}G", s.ram_used_gib, s.ram_total_gib)
            }
        }.into(),
        ram_wave: if lite_mode {
            String::new()
        } else {
            liquid_wave(ram_ratio, phase * 0.8 + 0.6, 8.0, 1.2)
        }.into(),

        disk_text: format!("{:.0}%", disk_ratio * 100.0).into(),
        disk_sub: format!("{:.0}/{:.0}G", s.disk_used_gib, s.disk_total_gib).into(),
        disk_ratio,

        t_cpu_val: format!("{:.0}°", s.temp_cpu_c).into(),
        t_cpu_ratio: temp_ratio(s.temp_cpu_c),
        t_cpu_color: temp_color(s.temp_cpu_c),
        t_gpu_val: format!("{:.0}°", s.temp_gpu_c).into(),
        t_gpu_ratio: temp_ratio(s.temp_gpu_c),
        t_gpu_color: temp_color(s.temp_gpu_c),
        t_wlan_val: format!("{:.0}°", s.temp_wlan_c).into(),
        t_wlan_ratio: temp_ratio(s.temp_wlan_c),
        t_wlan_color: temp_color(s.temp_wlan_c),
        t_pmic_val: format!("{:.0}°", s.temp_pmic_c).into(),
        t_pmic_ratio: temp_ratio(s.temp_pmic_c),
        t_pmic_color: temp_color(s.temp_pmic_c),
        t_bat_val: format!("{:.0}°", s.bat_temp_c).into(),
        t_bat_ratio: bat_temp_ratio(s.bat_temp_c),
        t_bat_color: bat_temp_color(s.bat_temp_c),

        wifi_up: s.wifi_up,
        wifi_ip: s.wifi_ip.clone().into(),
        wifi_ssid: s.wifi_ssid.clone().into(),
        wan_ip: s.wan_ip.clone().into(),
        vpn_tag: s.vpn_tag.clone().into(),
        vpn_ip: s.vpn_ip.clone().into(),
        wifi_sig: s.wifi_sig.clone().into(),
        rx_text: fmt_rate(s.rx_bps).into(),
        tx_text: fmt_rate(s.tx_bps).into(),
        net_wave: if lite_mode { String::new() } else { smooth_wave_area(&s.rx_hist, max_rx, 3, 0.14) }.into(),
        usb_up: s.usb_up,

        dk_up: dk.daemon_up,
        dk_total: dk.total,
        dk_ratio: if dk.total > 0 { (dk.running as f32 / dk.total as f32).clamp(0.0, 1.0) } else { 0.0 },
        dk_count: if dk.daemon_up { format!("{}/{}", dk.running, dk.total) } else { "--".to_string() }.into(),
        dk_sub: if !dk.daemon_up {
            "offline"
        } else if dk.total == 0 {
            "engine ready"
        } else {
            "running"
        }.into(),
        dk_meta: if !dk.daemon_up {
            "daemon stopped".to_string()
        } else if dk.total == 0 {
            "0 containers".to_string()
        } else {
            let stopped = dk.total - dk.running;
            if stopped > 0 { format!("{stopped} stopped") } else { "all active".to_string() }
        }.into(),
        dk_more: if dk.items.len() > 4 {
            format!("+{} more", dk.items.len() - 3)
        } else {
            String::new()
        }.into(),
        dk0_name: slot_name(0).into(), dk0_status: slot_status(0).into(), dk0_color: slot_color(0),
        dk1_name: slot_name(1).into(), dk1_status: slot_status(1).into(), dk1_color: slot_color(1),
        dk2_name: slot_name(2).into(), dk2_status: slot_status(2).into(), dk2_color: slot_color(2),
        dk3_name: slot_name(3).into(), dk3_status: slot_status(3).into(), dk3_color: slot_color(3),
        failed_count: s.failed_units,

        ht_cpu_bar: if lite_mode { htop_bar(s.cpu_pct, 42) } else { String::new() }.into(),
        ht_c0_bar: if lite_mode { htop_bar(s.c_ratio[0], 42) } else { String::new() }.into(),
        ht_c1_bar: if lite_mode { htop_bar(s.c_ratio[1], 42) } else { String::new() }.into(),
        ht_c2_bar: if lite_mode { htop_bar(s.c_ratio[2], 42) } else { String::new() }.into(),
        ht_cpu_spark: if lite_mode { htop_sparkline(&s.cpu_hist, max_cpu, 47) } else { String::new() }.into(),
        ht_ram_bar: if lite_mode { htop_bar(ram_ratio, 30) } else { String::new() }.into(),
        ht_ram_sub: if lite_mode { format!("{:.1}/{:.1}G", s.ram_used_gib, s.ram_total_gib) } else { String::new() }.into(),
        ht_swp_show: s.swap_used_gib * 1024.0 >= 10.0,
        ht_swp_bar: if lite_mode { htop_bar(if s.swap_total_gib > 0.0 { s.swap_used_gib / s.swap_total_gib } else { 0.0 }, 30) } else { String::new() }.into(),
        ht_swp_pct: if lite_mode { format!("{:.0}%", if s.swap_total_gib > 0.0 { (s.swap_used_gib / s.swap_total_gib).clamp(0.0, 1.0) * 100.0 } else { 0.0 }) } else { String::new() }.into(),
        ht_swp_sub: if lite_mode { format!("{:.1}/{:.1}G", s.swap_used_gib, s.swap_total_gib.max(0.1)) } else { String::new() }.into(),
        ht_dsk_bar: if lite_mode { htop_bar(disk_ratio, 30) } else { String::new() }.into(),
        ht_t_cpu_bar: if lite_mode { htop_bar(temp_ratio(s.temp_cpu_c), 42) } else { String::new() }.into(),
        ht_t_gpu_bar: if lite_mode { htop_bar(temp_ratio(s.temp_gpu_c), 42) } else { String::new() }.into(),
        ht_t_wlan_bar: if lite_mode { htop_bar(temp_ratio(s.temp_wlan_c), 42) } else { String::new() }.into(),
        ht_t_pmic_bar: if lite_mode { htop_bar(temp_ratio(s.temp_pmic_c), 42) } else { String::new() }.into(),
        ht_t_bat_bar: if lite_mode { htop_bar(bat_temp_ratio(s.bat_temp_c), 42) } else { String::new() }.into(),
        ht_net_spark: if lite_mode { htop_sparkline(&s.rx_hist, max_rx, 48) } else { String::new() }.into(),
        ht_dk_bar: if lite_mode { htop_bar(if dk.total > 0 { dk.running as f32 / dk.total as f32 } else { 0.0 }, 30) } else { String::new() }.into(),
    }
}

fn block_usr_signals() -> libc::sigset_t {
    unsafe {
        let mut set = MaybeUninit::<libc::sigset_t>::uninit();
        libc::sigemptyset(set.as_mut_ptr());
        libc::sigaddset(set.as_mut_ptr(), libc::SIGUSR1);
        libc::sigaddset(set.as_mut_ptr(), libc::SIGUSR2);
        libc::pthread_sigmask(libc::SIG_BLOCK, set.as_ptr(), std::ptr::null_mut());
        set.assume_init()
    }
}

fn restore_bl(cfg: &ResolvedConfig, saved_bl: &Cell<i32>, dimmed: &Cell<bool>) {
    if !cfg.has_backlight {
        return;
    }
    if dimmed.get() {
        set_brightness_pct(cfg, saved_bl.get());
        dimmed.set(false);
    }
}

fn ensure_dimmed(cfg: &ResolvedConfig, saved_bl: &Cell<i32>, dimmed: &Cell<bool>) {
    if !cfg.has_backlight {
        return;
    }
    if !dimmed.get() {
        let cur = read_brightness_pct(cfg);
        let target = dim_level(if cur > 5 { cur } else { saved_bl.get() });
        if cur > target {
            saved_bl.set(cur);
        }
        set_brightness_pct(cfg, target);
        dimmed.set(true);
    }
}

fn call_drm_dpms(cfg: &ResolvedConfig, on: bool) -> libc::c_int {
    let c_card = CString::new(cfg.drm_card.as_str()).unwrap_or_else(|_| CString::new("auto").unwrap());
    unsafe { nodepane_drm_set_dpms(if on { 1 } else { 0 }, c_card.as_ptr()) }
}

struct Ctl {
    cfg: Rc<ResolvedConfig>,
    ui: slint::Weak<DashboardWindow>,
    awake: Arc<AtomicBool>,
    ss_active: Rc<Cell<bool>>,
    tel: Rc<RefCell<Telemetry>>,
    timeout: Rc<RefCell<i32>>,
    timer: Rc<Timer>,
    saved_bl: Rc<Cell<i32>>,
    dimmed: Rc<Cell<bool>>,
    phase: Rc<Cell<f32>>,
    lite_mode: bool,
}

fn do_wake(ctl: &Ctl, reason: &str) {
    if ctl.awake.load(Ordering::Relaxed) {
        return;
    }
    restore_bl(&ctl.cfg, &ctl.saved_bl, &ctl.dimmed);
    let drm_rc = call_drm_dpms(&ctl.cfg, true);
    ctl.awake.store(true, Ordering::Relaxed);
    ctl.ss_active.set(false);
    write_state(&ctl.cfg, true);
    apply_deadline(&ctl.cfg.run_dir, *ctl.timeout.borrow());
    if let Some(u) = ctl.ui.upgrade() {
        u.set_screensaver_active(false);
        let snap = ctl.tel.borrow_mut().sample(false);
        u.set_d(to_ui_data(&snap, ctl.phase.get(), ctl.lite_mode));
    }
    ctl.timer.restart();
    eprintln!("DPMS -> On ({reason}, rc={drm_rc})");
}

/// Zero-redraw sleep: NEVER calls any Slint property setter here so Slint never
/// queues a present to an Off CRTC (which caused EINVAL os error 22 crash!).
fn do_sleep(ctl: &Ctl) {
    if !ctl.awake.load(Ordering::Relaxed) {
        return;
    }
    ctl.awake.store(false, Ordering::Relaxed);
    ctl.timer.stop();
    write_state(&ctl.cfg, false);
    write_deadline(&ctl.cfg.run_dir, 0);
    let drm_rc = call_drm_dpms(&ctl.cfg, false);
    restore_bl(&ctl.cfg, &ctl.saved_bl, &ctl.dimmed);
    unsafe { malloc_trim(0); }
    eprintln!("DPMS -> Off (rc={drm_rc})");
}

struct HeadlessPlatform {
    window: Rc<slint::platform::software_renderer::MinimalSoftwareWindow>,
}

impl slint::platform::Platform for HeadlessPlatform {
    fn create_window_adapter(
        &self,
    ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }
}

fn apply_cfg_to_ui(ui: &DashboardWindow, cfg: &ResolvedConfig, m: SafeArea) {
    ui.set_device_name(cfg.device_name.clone().into());
    ui.set_has_battery(cfg.has_battery);
    ui.set_has_backlight(cfg.has_backlight);
    ui.set_has_wifi(cfg.has_wifi);
    ui.set_has_docker(cfg.has_docker);
    ui.set_has_power_actions(cfg.has_power_actions);
    ui.set_lite_footer_text(cfg.lite_footer_text.clone().into());
    ui.set_safe_top(m.top);
    ui.set_safe_bottom(m.bottom);
    ui.set_safe_left(m.left);
    ui.set_safe_right(m.right);
}

fn render_headless_preview(cfg: &ResolvedConfig, out_path: &str, landscape: bool, demo_docker: bool, demo_all: bool, lite: bool, preview_wifi: bool, preview_kb: bool, preview_ss: bool, preview_night: bool, preview_settings: bool, preview_confirm: bool, preview_font: i32) -> Result<(), slint::PlatformError> {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::WindowEvent;
    use std::io::Write;

    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(HeadlessPlatform { window: win.clone() }))
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;

    let (w, h): (usize, usize) = if landscape {
        (cfg.preview_height, cfg.preview_width)
    } else {
        (cfg.preview_width, cfg.preview_height)
    };
    let scale = if cfg.scale_factor > 0.0 { cfg.scale_factor } else { 1.0 };
    win.set_size(slint::PhysicalSize::new(w as u32, h as u32));
    win.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });

    let ui = DashboardWindow::new()?;
    let m = load_margins(&cfg.state_dir, cfg.default_safe_area);
    apply_cfg_to_ui(&ui, cfg, m);
    ui.set_is_landscape(landscape);
    ui.set_kms_rotated(landscape);
    ui.set_is_lite_mode(lite);
    ui.set_settings_open(false);
    ui.set_content_opacity(1.0);

    let mut tel = Telemetry::new(cfg);
    let _ = tel.sample(true);
    thread::sleep(Duration::from_millis(150));
    let mut snap = tel.sample(true);
    snap.wan_ip = fetch_wan_ip();
    if demo_docker || demo_all {
        snap.docker = demo_docker_info();
    }
    if demo_all {
        snap.vpn_tag = "TS".into();
        snap.vpn_ip = "100.88.12.42".into();
        snap.swap_used_gib = 0.32;
        snap.cpu_pct = 0.42;
        snap.cpu_hist = vec![
            0.12, 0.16, 0.19, 0.24, 0.31, 0.27, 0.36, 0.48, 0.54, 0.44,
            0.39, 0.42, 0.51, 0.62, 0.56, 0.45, 0.37, 0.41, 0.47, 0.53,
            0.49, 0.42, 0.38, 0.44, 0.46, 0.42,
        ];
        snap.rx_bps = 84_500.0;
        snap.tx_bps = 21_200.0;
        snap.rx_hist = vec![
            8_000.0, 12_000.0, 18_000.0, 14_000.0, 29_000.0, 42_000.0, 68_000.0, 55_000.0,
            34_000.0, 26_000.0, 31_000.0, 48_000.0, 74_000.0, 96_000.0, 88_000.0, 61_000.0,
            45_000.0, 39_000.0, 52_000.0, 66_000.0, 79_000.0, 92_000.0, 86_000.0, 84_500.0,
        ];
    }
    if preview_wifi || preview_kb {
        ui.set_wifi_open(true);
        ui.set_wifi_items(to_wifi_model(&wifi::demo_wifi_networks()));
        if preview_kb {
            ui.set_kb_open(true);
            ui.set_kb_ssid("Office-WiFi".into());
            ui.set_pw_text("s10linux".into());
            ui.set_pw_masked("••••••••".into());
            ui.set_pw_visible(false);
            ui.set_wifi_status("Enter password to connect".into());
            ui.set_wifi_status_color(Color::from_rgb_u8(0x94, 0xa3, 0xb8));
        } else {
            ui.set_wifi_status("4 networks found".into());
            ui.set_wifi_status_color(Color::from_rgb_u8(0x94, 0xa3, 0xb8));
        }
    }
    ui.set_d(to_ui_data(&snap, 0.0, lite));
    ui.set_night_mode(1);
    ui.set_night_start(0);
    ui.set_night_end(6);
    ui.set_night_color(0);
    ui.set_clock_font(preview_font.clamp(0, 2));
    if preview_settings || preview_confirm {
        ui.set_settings_open(true);
    }
    if preview_confirm {
        ui.set_power_confirm_action(2);
    }
    if preview_ss || preview_night {
        let (fx, fy) = SS_POSITIONS[0];
        let wx = WeatherFetcher::fetch_blocking(cfg);
        ui.set_screensaver_active(true);
        ui.set_ss_night_red(preview_night);
        ui.set_ss_x_frac(fx);
        ui.set_ss_y_frac(fy);
        let (hh, mm) = split_hh_mm(&snap.time_text);
        ui.set_ss_hour(hh.into());
        ui.set_ss_min(mm.into());
        ui.set_ss_time(snap.time_text.clone().into());
        ui.set_ss_date(snap.date_short.clone().into());
        ui.set_ss_sub(ss_sub_from_snap(&snap).into());
        if wx.valid {
            ui.set_ss_weather(wx.text.into());
            ui.set_ss_weather_main(wx.main_text.into());
            ui.set_ss_weather_detail(wx.detail_text.into());
            ui.set_ss_weather_icon(wx.icon);
        }
    }

    slint::platform::update_timers_and_animations();
    win.request_redraw();

    let mut buf = vec![slint::Rgb8Pixel::new(0, 0, 0); w * h];
    let t0 = Instant::now();
    let drew = win.draw_if_needed(|renderer| {
        renderer.render(&mut buf, w);
    });
    let render_ms = t0.elapsed().as_secs_f64() * 1000.0;
    // Also benchmark a realistic steady-state Frame 2 (CPU/NET tick, warm glyph cache)
    let mut snap2 = snap.clone();
    snap2.cpu_pct = (snap2.cpu_pct + 0.05).clamp(0.0, 1.0);
    if let Some(last) = snap2.cpu_hist.last_mut() { *last = snap2.cpu_pct; }
    snap2.rx_bps += 4200.0;
    if let Some(last) = snap2.rx_hist.last_mut() { *last = snap2.rx_bps; }
    ui.set_d(to_ui_data(&snap2, 0.45, lite));
    slint::platform::update_timers_and_animations();
    let t1 = Instant::now();
    let drew2 = win.draw_if_needed(|renderer| {
        renderer.render(&mut buf, w);
    });
    let frame2_ms = t1.elapsed().as_secs_f64() * 1000.0;
    eprintln!("headless preview: {w}x{h} landscape={landscape} lite={lite} demo_all={demo_all} drew={drew}/{drew2} f1_ms={render_ms:.2} f2_ms={frame2_ms:.2}");

    let mut file = File::create(out_path)
        .map_err(|e| slint::PlatformError::Other(format!("create {out_path}: {e}")))?;
    writeln!(file, "P6\n{w} {h}\n255")
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    let mut raw = Vec::with_capacity(w * h * 3);
    for px in &buf {
        raw.push(px.r);
        raw.push(px.g);
        raw.push(px.b);
    }
    file.write_all(&raw)
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    eprintln!("wrote {out_path} ({} bytes)", raw.len());
    Ok(())
}

fn rssi_color(rssi: i32) -> Color {
    if rssi >= -60 {
        Color::from_rgb_u8(0x34, 0xd3, 0x99)
    } else if rssi >= -75 {
        Color::from_rgb_u8(0xfb, 0xbf, 0x24)
    } else {
        Color::from_rgb_u8(0x94, 0xa3, 0xb8)
    }
}

fn to_wifi_model(nets: &[wifi::WifiNet]) -> slint::ModelRc<WifiItem> {
    let items: Vec<WifiItem> = nets
        .iter()
        .map(|n| WifiItem {
            ssid: n.ssid.clone().into(),
            rssi_text: format!("{}dBm", n.rssi).into(),
            sig_color: rssi_color(n.rssi),
            secured: n.secured,
            connected: n.connected,
            saved: n.saved,
        })
        .collect();
    slint::ModelRc::new(slint::VecModel::from(items))
}

fn mask_pw(pw: &str) -> String {
    "•".repeat(pw.chars().count())
}

fn spawn_wifi_scan(ui_w: slint::Weak<DashboardWindow>, busy: Arc<AtomicBool>, iface: String) {
    if busy.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Some(u) = ui_w.upgrade() {
        u.set_wifi_scanning(true);
        u.set_wifi_status("Scanning nearby networks...".into());
        u.set_wifi_status_color(Color::from_rgb_u8(0x38, 0xbd, 0xf8));
    }
    thread::spawn(move || {
        let res = wifi::scan_networks(&iface);
        busy.store(false, Ordering::Release);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(u) = ui_w.upgrade() {
                u.set_wifi_scanning(false);
                match res {
                    Ok(list) => {
                        let count = list.len();
                        u.set_wifi_items(to_wifi_model(&list));
                        u.set_wifi_status(format!("{count} networks found").into());
                        u.set_wifi_status_color(Color::from_rgb_u8(0x94, 0xa3, 0xb8));
                    }
                    Err(e) => {
                        u.set_wifi_status(e.into());
                        u.set_wifi_status_color(Color::from_rgb_u8(0xf8, 0x71, 0x71));
                    }
                }
            }
        });
    });
}

fn spawn_wifi_connect(
    ui_w: slint::Weak<DashboardWindow>,
    busy: Arc<AtomicBool>,
    iface: String,
    ssid: String,
    password: Option<String>,
) {
    if busy.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Some(u) = ui_w.upgrade() {
        u.set_wifi_scanning(true);
        u.set_kb_open(false);
        u.set_wifi_status(format!("Connecting to {ssid}...").into());
        u.set_wifi_status_color(Color::from_rgb_u8(0x38, 0xbd, 0xf8));
    }
    thread::spawn(move || {
        let res = wifi::connect_network(&iface, &ssid, password.as_deref());
        let list = wifi::scan_networks(&iface).ok();
        busy.store(false, Ordering::Release);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(u) = ui_w.upgrade() {
                u.set_wifi_scanning(false);
                if let Some(nets) = list {
                    u.set_wifi_items(to_wifi_model(&nets));
                }
                match res {
                    Ok(msg) => {
                        u.set_wifi_status(msg.into());
                        u.set_wifi_status_color(Color::from_rgb_u8(0x34, 0xd3, 0x99));
                    }
                    Err(e) => {
                        u.set_wifi_status(e.into());
                        u.set_wifi_status_color(Color::from_rgb_u8(0xf8, 0x71, 0x71));
                    }
                }
            }
        });
    });
}

fn main() -> Result<(), slint::PlatformError> {
    let args: Vec<String> = std::env::args().collect();
    let config_path = args
        .iter()
        .position(|a| a == "--config")
        .and_then(|pos| args.get(pos + 1).cloned());
    let cfg = Rc::new(ResolvedConfig::load(config_path.as_deref()));
    cfg.log_summary();

    if let Some(pos) = args.iter().position(|a| a == "--preview-ppm") {
        let out_path = args.get(pos + 1).ok_or_else(|| {
            slint::PlatformError::Other("missing output path after --preview-ppm".into())
        })?;
        let landscape = args.iter().any(|a| a == "--landscape");
        let demo_docker = args.iter().any(|a| a == "--demo-docker");
        let demo_all = args.iter().any(|a| a == "--demo-all");
        let lite = args.iter().any(|a| a == "--lite");
        let preview_wifi = args.iter().any(|a| a == "--preview-wifi");
        let preview_kb = args.iter().any(|a| a == "--preview-kb");
        let preview_ss = args.iter().any(|a| a == "--preview-screensaver");
        let preview_night = args.iter().any(|a| a == "--preview-night");
        let preview_settings = args.iter().any(|a| a == "--preview-settings");
        let preview_confirm = args.iter().any(|a| a == "--preview-confirm");
        let preview_font = args
            .iter()
            .position(|a| a == "--preview-font")
            .and_then(|p| args.get(p + 1))
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0);
        return render_headless_preview(&cfg, out_path, landscape, demo_docker, demo_all, lite, preview_wifi, preview_kb, preview_ss, preview_night, preview_settings, preview_confirm, preview_font);
    }

    let sigset = block_usr_signals();
    write_pid(&cfg);

    let landscape = is_landscape_saved(&cfg.state_dir);
    let lite_mode = is_lite_mode_saved(&cfg.state_dir);
    if lite_mode && !cfg.lite_pin_cpus.is_empty() {
        pin_to_cpus(&cfg.lite_pin_cpus);
        eprintln!("lite-mode: pinned to CPUs {:?}, animations off, refresh=3s", cfg.lite_pin_cpus);
    }
    let timeout_secs = Rc::new(RefCell::new(load_timeout_secs(&cfg.state_dir)));
    let (init_nm, init_ns, init_ne, init_nc) = load_night_red(&cfg.state_dir);
    let night_cfg = Rc::new(Cell::new((init_nm, init_ns, init_ne, init_nc)));
    let margins = Rc::new(Cell::new(load_margins(&cfg.state_dir, cfg.default_safe_area)));
    let power_action = Rc::new(Cell::new(0i32));
    let init_bl = load_saved_brightness(&cfg);
    if cfg.has_backlight {
        set_brightness_pct(&cfg, init_bl);
    }
    let saved_bl = Rc::new(Cell::new(init_bl));
    let dimmed = Rc::new(Cell::new(false));
    let phase = Rc::new(Cell::new(0.0_f32));

    unsafe {
        if std::env::var_os("SLINT_SCALE_FACTOR").is_none() && cfg.scale_factor > 0.0 {
            let s = if (cfg.scale_factor - cfg.scale_factor.round()).abs() < 0.001 {
                format!("{}", cfg.scale_factor.round() as i32)
            } else {
                format!("{}", cfg.scale_factor)
            };
            std::env::set_var("SLINT_SCALE_FACTOR", s);
        }
        if lite_mode {
            std::env::set_var("SLINT_BACKEND", "linuxkms-software");
            std::env::set_var("SLINT_KMS_ROTATION", if landscape { cfg.landscape_rotation.to_string() } else { "0".to_string() });
        } else {
            std::env::set_var("SLINT_BACKEND", "linuxkms-femtovg");
            std::env::set_var("SLINT_KMS_ROTATION", "0");
        }
        if std::env::var_os("SLINT_FULLSCREEN").is_none() {
            std::env::set_var("SLINT_FULLSCREEN", "1");
        }
    }

    write_state(&cfg, true);
    apply_deadline(&cfg.run_dir, *timeout_secs.borrow());

    let ui = DashboardWindow::new()?;
    apply_cfg_to_ui(&ui, &cfg, margins.get());
    ui.set_is_landscape(landscape);
    ui.set_is_lite_mode(lite_mode);
    ui.set_kms_rotated(lite_mode && landscape);
    ui.set_timeout_secs(*timeout_secs.borrow());
    ui.set_brightness(init_bl);
    ui.set_settings_open(false);
    ui.set_margins_open(false);
    ui.set_night_mode(init_nm);
    ui.set_night_start(init_ns);
    ui.set_night_end(init_ne);
    ui.set_night_color(init_nc);
    let init_cf = load_clock_font(&cfg.state_dir);
    ui.set_clock_font(init_cf);
    let init_ext_mode = load_ext_mode(&cfg.state_dir);
    let ext_mode = Rc::new(Cell::new(init_ext_mode));
    let ext_applied = Rc::new(Cell::new(false));
    let ext_wait_ticks = Rc::new(Cell::new(0u8));
    ui.set_ext_mode(init_ext_mode);
    let (ext_conn, ext_edid_len) = ext_display_state();
    if ext_conn && ext_edid_len > 0 {
        let (rc, label) = apply_ext_mode(&cfg, init_ext_mode);
        ui.set_ext_connected(true);
        if rc == 0 {
            ext_applied.set(true);
            ui.set_ext_label(label.into());
        }
    } else if ext_conn {
        ui.set_ext_connected(true);
    }
    ui.set_power_confirm_action(0);

    let telemetry = Rc::new(RefCell::new(Telemetry::new(&cfg)));
    let weather = Rc::new(RefCell::new(WeatherFetcher::new(&cfg)));
    let snap = telemetry.borrow_mut().sample(false);
    let init_wx = weather.borrow_mut().poll(snap.wifi_up || snap.usb_up);
    if init_wx.valid {
        ui.set_ss_weather(init_wx.text.into());
        ui.set_ss_weather_main(init_wx.main_text.into());
        ui.set_ss_weather_detail(init_wx.detail_text.into());
        ui.set_ss_weather_icon(init_wx.icon);
    }
    ui.set_d(to_ui_data(&snap, phase.get(), lite_mode));

    let awake = Arc::new(AtomicBool::new(true));
    let ss_active = Rc::new(Cell::new(false));
    let ss_pos_idx = Rc::new(Cell::new(0usize));
    let ss_last_move = Rc::new(Cell::new(0i64));
    let ss_last_min = Rc::new(RefCell::new(String::new()));

    // All Slint UI callbacks strictly no-op while asleep
    let last_touch = Rc::new(RefCell::new(Instant::now() - Duration::from_secs(5)));
    let timeout_touch = timeout_secs.clone();
    let awake_touch = awake.clone();
    let ss_touch = ss_active.clone();
    let saved_bl_touch = saved_bl.clone();
    let dimmed_touch = dimmed.clone();
    let cfg_touch = cfg.clone();
    ui.on_user_touched(move || {
        if !awake_touch.load(Ordering::Relaxed) || ss_touch.get() {
            return;
        }
        restore_bl(&cfg_touch, &saved_bl_touch, &dimmed_touch);
        let secs = *timeout_touch.borrow();
        if secs <= 0 {
            return;
        }
        let now_inst = Instant::now();
        let mut last = last_touch.borrow_mut();
        if now_inst.duration_since(*last) < Duration::from_millis(450) {
            return;
        }
        *last = now_inst;
        write_deadline(&cfg_touch.run_dir, now_epoch() + secs as i64);
    });

    let ui_w_ex = ui.as_weak();
    let awake_ex = awake.clone();
    let ss_ex = ss_active.clone();
    let timeout_ex = timeout_secs.clone();
    let saved_bl_ex = saved_bl.clone();
    let dimmed_ex = dimmed.clone();
    let tel_ex = telemetry.clone();
    let phase_ex = phase.clone();
    let cfg_ex = cfg.clone();
    ui.on_exit_screensaver(move || {
        if !awake_ex.load(Ordering::Relaxed) || !ss_ex.get() {
            return;
        }
        ss_ex.set(false);
        restore_bl(&cfg_ex, &saved_bl_ex, &dimmed_ex);
        apply_deadline(&cfg_ex.run_dir, *timeout_ex.borrow());
        if let Some(u) = ui_w_ex.upgrade() {
            u.set_screensaver_active(false);
            let snap = tel_ex.borrow_mut().sample(false);
            u.set_d(to_ui_data(&snap, phase_ex.get(), lite_mode));
        }
        eprintln!("Exiting screensaver -> Dashboard (tap)");
    });

    let ui_w_open = ui.as_weak();
    let awake_open = awake.clone();
    let pa_open = power_action.clone();
    ui.on_set_settings_open(move |open| {
        if !awake_open.load(Ordering::Relaxed) {
            return;
        }
        if !open {
            pa_open.set(0);
        }
        if let Some(u) = ui_w_open.upgrade() {
            u.set_settings_open(open);
            if !open {
                u.set_power_confirm_action(0);
            }
        }
    });

    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let ncfg = night_cfg.clone();
        let rcfg = cfg.clone();
        ui.on_set_night_mode(move |m| {
            if !aw.load(Ordering::Relaxed) { return; }
            let nm = m.clamp(0, 2);
            let (_, ns, ne, nc) = ncfg.get();
            ncfg.set((nm, ns, ne, nc));
            save_night_red(&rcfg.state_dir, nm, ns, ne, nc);
            if let Some(u) = u_w.upgrade() {
                u.set_night_mode(nm);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let ncfg = night_cfg.clone();
        let rcfg = cfg.clone();
        ui.on_step_night_start(move |delta| {
            if !aw.load(Ordering::Relaxed) { return; }
            let (_, ns, ne, nc) = ncfg.get();
            let new_ns = (ns + delta).rem_euclid(24);
            ncfg.set((1, new_ns, ne, nc));
            save_night_red(&rcfg.state_dir, 1, new_ns, ne, nc);
            if let Some(u) = u_w.upgrade() {
                u.set_night_mode(1);
                u.set_night_start(new_ns);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let ncfg = night_cfg.clone();
        let rcfg = cfg.clone();
        ui.on_step_night_end(move |delta| {
            if !aw.load(Ordering::Relaxed) { return; }
            let (_, ns, ne, nc) = ncfg.get();
            let new_ne = (ne + delta).rem_euclid(24);
            ncfg.set((1, ns, new_ne, nc));
            save_night_red(&rcfg.state_dir, 1, ns, new_ne, nc);
            if let Some(u) = u_w.upgrade() {
                u.set_night_mode(1);
                u.set_night_end(new_ne);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let ncfg = night_cfg.clone();
        let rcfg = cfg.clone();
        ui.on_set_night_color(move |c| {
            if !aw.load(Ordering::Relaxed) { return; }
            let nc = c.clamp(0, 3);
            let (nm, ns, ne, _) = ncfg.get();
            ncfg.set((nm, ns, ne, nc));
            save_night_red(&rcfg.state_dir, nm, ns, ne, nc);
            if let Some(u) = u_w.upgrade() {
                u.set_night_color(nc);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let rcfg = cfg.clone();
        ui.on_set_clock_font(move |f| {
            if !aw.load(Ordering::Relaxed) { return; }
            let cf = f.clamp(0, 2);
            save_clock_font(&rcfg.state_dir, cf);
            if let Some(u) = u_w.upgrade() {
                u.set_clock_font(cf);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let rcfg = cfg.clone();
        let em = ext_mode.clone();
        let ea = ext_applied.clone();
        ui.on_set_ext_mode(move |preset| {
            if !aw.load(Ordering::Relaxed) { return; }
            let p = preset.clamp(0, 4);
            em.set(p);
            save_ext_mode(&rcfg.state_dir, p);
            let (rc, label) = apply_ext_mode(&rcfg, p);
            if rc == 0 {
                ea.set(true);
            } else if rc == 1 {
                ea.set(false);
            }
            if let Some(u) = u_w.upgrade() {
                u.set_ext_mode(p);
                u.set_ext_connected(rc != 1);
                if rc == 0 || rc == 1 {
                    u.set_ext_label(label.into());
                }
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let mg = margins.clone();
        let rcfg = cfg.clone();
        ui.on_step_margin(move |edge, delta| {
            if !aw.load(Ordering::Relaxed) { return; }
            let mut m = mg.get();
            match edge {
                0 => m.top = (m.top + delta).clamp(0, 120),
                1 => m.bottom = (m.bottom + delta).clamp(0, 120),
                2 => m.left = (m.left + delta).clamp(0, 120),
                3 => m.right = (m.right + delta).clamp(0, 120),
                _ => return,
            }
            mg.set(m);
            save_margins(&rcfg.state_dir, m);
            if let Some(u) = u_w.upgrade() {
                u.set_safe_top(m.top);
                u.set_safe_bottom(m.bottom);
                u.set_safe_left(m.left);
                u.set_safe_right(m.right);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let rcfg = cfg.clone();
        ui.on_set_clock_font(move |f| {
            if !aw.load(Ordering::Relaxed) { return; }
            let cf = f.clamp(0, 2);
            save_clock_font(&rcfg.state_dir, cf);
            if let Some(u) = u_w.upgrade() {
                u.set_clock_font(cf);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let mg = margins.clone();
        let rcfg = cfg.clone();
        ui.on_reset_margins(move || {
            if !aw.load(Ordering::Relaxed) { return; }
            let m = rcfg.default_safe_area;
            mg.set(m);
            save_margins(&rcfg.state_dir, m);
            if let Some(u) = u_w.upgrade() {
                u.set_safe_top(m.top);
                u.set_safe_bottom(m.bottom);
                u.set_safe_left(m.left);
                u.set_safe_right(m.right);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let pa = power_action.clone();
        ui.on_request_power_action(move |act| {
            if !aw.load(Ordering::Relaxed) || (act != 1 && act != 2) { return; }
            pa.set(act);
            if let Some(u) = u_w.upgrade() {
                u.set_power_confirm_action(act);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let pa = power_action.clone();
        ui.on_cancel_power_action(move || {
            if !aw.load(Ordering::Relaxed) { return; }
            pa.set(0);
            if let Some(u) = u_w.upgrade() {
                u.set_power_confirm_action(0);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let pa = power_action.clone();
        ui.on_confirm_power_action(move || {
            if !aw.load(Ordering::Relaxed) { return; }
            let act = pa.replace(0);
            if let Some(u) = u_w.upgrade() {
                u.set_power_confirm_action(0);
            }
            let arg = match act {
                1 => "reboot",
                2 => "poweroff",
                _ => return,
            };
            eprintln!("Power action confirmed: systemctl {arg}");
            if let Err(e) = std::process::Command::new("/usr/bin/systemctl").arg(arg).spawn() {
                eprintln!("systemctl {arg} failed: {e}");
            }
        });
    }

    let ui_w_ori = ui.as_weak();
    let awake_ori = awake.clone();
    let cur_land = Rc::new(Cell::new(landscape));
    let rotating = Rc::new(Cell::new(false));
    let cfg_ori = cfg.clone();
    ui.on_set_orientation(move |land| {
        if !awake_ori.load(Ordering::Relaxed) || cur_land.get() == land || rotating.get() {
            return;
        }
        rotating.set(true);
        cur_land.set(land);
        save_orientation(&cfg_ori.state_dir, land);
        if lite_mode {
            std::process::exit(0);
        }
        if let Some(u) = ui_w_ori.upgrade() {
            // Smooth fade-out (180ms), then flip orientation
            u.set_content_opacity(0.0);
            let u_w = ui_w_ori.clone();
            let rot_flag = rotating.clone();
            Timer::single_shot(Duration::from_millis(190), move || {
                if let Some(u2) = u_w.upgrade() {
                    u2.set_is_landscape(land);
                    u2.set_content_opacity(1.0);
                }
                rot_flag.set(false);
            });
        } else {
            rotating.set(false);
        }
    });

    let ui_w_to = ui.as_weak();
    let timeout_cb = timeout_secs.clone();
    let awake_to = awake.clone();
    let saved_bl_to = saved_bl.clone();
    let dimmed_to = dimmed.clone();
    let cfg_to = cfg.clone();
    ui.on_set_timeout(move |secs| {
        if !awake_to.load(Ordering::Relaxed) {
            return;
        }
        restore_bl(&cfg_to, &saved_bl_to, &dimmed_to);
        *timeout_cb.borrow_mut() = secs;
        save_timeout_secs(&cfg_to.state_dir, secs);
        apply_deadline(&cfg_to.run_dir, secs);
        if let Some(u) = ui_w_to.upgrade() {
            u.set_timeout_secs(secs);
        }
    });

    let awake_bl = awake.clone();
    let saved_bl_cb = saved_bl.clone();
    let dimmed_cb = dimmed.clone();
    let last_bl_write = Rc::new(RefCell::new(Instant::now() - Duration::from_secs(1)));
    let cfg_bl = cfg.clone();
    ui.on_set_brightness(move |val| {
        if !awake_bl.load(Ordering::Relaxed) || !cfg_bl.has_backlight {
            return;
        }
        let clamped = val.clamp(5, 100);
        saved_bl_cb.set(clamped);
        dimmed_cb.set(false);
        let now_inst = Instant::now();
        let mut last = last_bl_write.borrow_mut();
        if now_inst.duration_since(*last) >= Duration::from_millis(25) {
            *last = now_inst;
            set_brightness_pct(&cfg_bl, clamped);
            save_brightness(&cfg_bl.state_dir, clamped);
        }
    });

    let ui_w_mode = ui.as_weak();
    let awake_mode = awake.clone();
    let cfg_mode = cfg.clone();
    ui.on_set_lite_mode(move |next_lite| {
        if !awake_mode.load(Ordering::Relaxed) || next_lite == lite_mode {
            return;
        }
        save_lite_mode(&cfg_mode.state_dir, next_lite);
        if lite_mode {
            std::process::exit(0);
        }
        if let Some(u) = ui_w_mode.upgrade() {
            u.set_content_opacity(0.0);
            Timer::single_shot(Duration::from_millis(180), || {
                std::process::exit(0);
            });
        } else {
            std::process::exit(0);
        }
    });

    // Wi-Fi modal + touch keyboard callbacks (lazy, zero RAM when closed)
    let wifi_busy = Arc::new(AtomicBool::new(false));
    let pw_buf = Rc::new(RefCell::new(String::new()));
    let kb_ssid_buf = Rc::new(RefCell::new(String::new()));

    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let busy = wifi_busy.clone();
        let pwb = pw_buf.clone();
        let wif = cfg.wifi_iface.clone();
        ui.on_open_wifi(move || {
            if !aw.load(Ordering::Relaxed) { return; }
            pwb.borrow_mut().clear();
            if let Some(u) = u_w.upgrade() {
                u.set_settings_open(false);
                u.set_kb_open(false);
                u.set_pw_text("".into());
                u.set_pw_masked("".into());
                u.set_pw_visible(false);
                u.set_wifi_open(true);
            }
            spawn_wifi_scan(u_w.clone(), busy.clone(), wif.clone());
        });
    }
    {
        let u_w = ui.as_weak();
        let pwb = pw_buf.clone();
        ui.on_close_wifi(move || {
            pwb.borrow_mut().clear();
            if let Some(u) = u_w.upgrade() {
                u.set_kb_open(false);
                u.set_pw_text("".into());
                u.set_pw_masked("".into());
                u.set_pw_visible(false);
                u.set_wifi_open(false);
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let busy = wifi_busy.clone();
        let wif = cfg.wifi_iface.clone();
        ui.on_wifi_scan(move || {
            if !aw.load(Ordering::Relaxed) { return; }
            spawn_wifi_scan(u_w.clone(), busy.clone(), wif.clone());
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let busy = wifi_busy.clone();
        let pwb = pw_buf.clone();
        let kbs = kb_ssid_buf.clone();
        let wif = cfg.wifi_iface.clone();
        ui.on_wifi_select(move |ssid, secured, saved, connected| {
            if !aw.load(Ordering::Relaxed) { return; }
            let ssid_s = ssid.to_string();
            if connected {
                if let Some(u) = u_w.upgrade() {
                    u.set_wifi_status(format!("Already connected to {ssid_s}").into());
                    u.set_wifi_status_color(Color::from_rgb_u8(0x34, 0xd3, 0x99));
                }
                return;
            }
            if saved || !secured {
                spawn_wifi_connect(u_w.clone(), busy.clone(), wif.clone(), ssid_s, None);
            } else {
                pwb.borrow_mut().clear();
                *kbs.borrow_mut() = ssid_s.clone();
                if let Some(u) = u_w.upgrade() {
                    u.set_kb_ssid(ssid_s.into());
                    u.set_pw_text("".into());
                    u.set_pw_masked("".into());
                    u.set_pw_visible(false);
                    u.set_wifi_status("Enter password to connect".into());
                    u.set_wifi_status_color(Color::from_rgb_u8(0x94, 0xa3, 0xb8));
                    u.set_kb_open(true);
                }
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let pwb = pw_buf.clone();
        ui.on_kb_key(move |ch| {
            if !aw.load(Ordering::Relaxed) { return; }
            let mut pw = pwb.borrow_mut();
            if pw.chars().count() < 63 {
                pw.push_str(ch.as_str());
            }
            if let Some(u) = u_w.upgrade() {
                u.set_pw_text(pw.as_str().into());
                u.set_pw_masked(mask_pw(&pw).into());
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let pwb = pw_buf.clone();
        ui.on_kb_backspace(move || {
            if !aw.load(Ordering::Relaxed) { return; }
            let mut pw = pwb.borrow_mut();
            pw.pop();
            if let Some(u) = u_w.upgrade() {
                u.set_pw_text(pw.as_str().into());
                u.set_pw_masked(mask_pw(&pw).into());
            }
        });
    }
    {
        let u_w = ui.as_weak();
        ui.on_kb_toggle_show(move || {
            if let Some(u) = u_w.upgrade() {
                u.set_pw_visible(!u.get_pw_visible());
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let pwb = pw_buf.clone();
        ui.on_kb_cancel(move || {
            pwb.borrow_mut().clear();
            if let Some(u) = u_w.upgrade() {
                u.set_kb_open(false);
                u.set_pw_text("".into());
                u.set_pw_masked("".into());
                u.set_pw_visible(false);
                u.set_wifi_status("".into());
            }
        });
    }
    {
        let u_w = ui.as_weak();
        let aw = awake.clone();
        let busy = wifi_busy.clone();
        let pwb = pw_buf.clone();
        let kbs = kb_ssid_buf.clone();
        let wif = cfg.wifi_iface.clone();
        ui.on_kb_submit(move || {
            if !aw.load(Ordering::Relaxed) { return; }
            let pw = pwb.borrow().clone();
            let ssid = kbs.borrow().clone();
            if pw.chars().count() < 8 {
                if let Some(u) = u_w.upgrade() {
                    u.set_wifi_status("Password must be 8-63 chars".into());
                    u.set_wifi_status_color(Color::from_rgb_u8(0xf8, 0x71, 0x71));
                }
                return;
            }
            pwb.borrow_mut().clear();
            if let Some(u) = u_w.upgrade() {
                u.set_pw_text("".into());
                u.set_pw_masked("".into());
            }
            spawn_wifi_connect(u_w.clone(), busy.clone(), wif.clone(), ssid, Some(pw));
        });
    }

    let shift_offsets: [(f32, f32); 8] = [
        (0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0),
        (-1.0, 1.0), (-1.0, 0.0), (-1.0, -1.0), (0.0, -1.0),
    ];
    let shift_idx = Rc::new(RefCell::new(0usize));
    let tick_count = Rc::new(RefCell::new(0u64));

    let timer = Rc::new(Timer::default());
    let ui_weak = ui.as_weak();
    let tel_clone = telemetry.clone();
    let weather_tm = weather.clone();
    let awake_tm = awake.clone();
    let shift_idx_tm = shift_idx.clone();
    let timeout_tm = timeout_secs.clone();
    let saved_bl_tm = saved_bl.clone();
    let dimmed_tm = dimmed.clone();
    let phase_tm = phase.clone();
    let ss_active_tm = ss_active.clone();
    let ss_pos_idx_tm = ss_pos_idx.clone();
    let ss_last_move_tm = ss_last_move.clone();
    let ss_last_min_tm = ss_last_min.clone();
    let night_cfg_tm = night_cfg.clone();
    let pa_tm = power_action.clone();
    let cfg_tm = cfg.clone();
    let ext_mode_tm = ext_mode.clone();
    let ext_applied_tm = ext_applied.clone();
    let ext_wait_ticks_tm = ext_wait_ticks.clone();
    let refresh_every: u64 = if lite_mode { 3 } else { 1 };
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let (ext_conn, edid_len) = ext_display_state();
        if ext_conn && !ext_applied_tm.get() {
            if edid_len == 0 && ext_wait_ticks_tm.get() < 3 {
                ext_wait_ticks_tm.set(ext_wait_ticks_tm.get() + 1);
            } else {
                let (rc, label) = apply_ext_mode(&cfg_tm, ext_mode_tm.get());
                if let Some(u) = ui_weak.upgrade() {
                    u.set_ext_connected(true);
                    if rc == 0 {
                        ext_applied_tm.set(true);
                        ext_wait_ticks_tm.set(0);
                        u.set_ext_label(label.into());
                    }
                }
            }
        } else if !ext_conn {
            ext_wait_ticks_tm.set(0);
            if ext_applied_tm.get() {
                cleanup_ext_mode(&cfg_tm);
                ext_applied_tm.set(false);
                if let Some(u) = ui_weak.upgrade() {
                    u.set_ext_connected(false);
                    u.set_ext_label("".into());
                }
            }
        }

        if !awake_tm.load(Ordering::Relaxed) {
            return;
        }

        if ss_active_tm.get() {
            let now = now_epoch();
            let (t_str, d_str) = format_local_time();
            let moved = now - ss_last_move_tm.get() >= cfg_tm.screensaver_move_secs;
            let min_changed = *ss_last_min_tm.borrow() != t_str;
            if moved || min_changed {
                if let Some(u) = ui_weak.upgrade() {
                    if moved {
                        let idx = (ss_pos_idx_tm.get() + 1) % SS_POSITIONS.len();
                        ss_pos_idx_tm.set(idx);
                        ss_last_move_tm.set(now);
                        let (fx, fy) = SS_POSITIONS[idx];
                        u.set_ss_x_frac(fx);
                        u.set_ss_y_frac(fy);
                    }
                    *ss_last_min_tm.borrow_mut() = t_str.clone();
                    let (nm, ns, ne, _) = night_cfg_tm.get();
                    u.set_ss_night_red(is_night_red_now(nm, ns, ne));
                    let (hh, mm) = split_hh_mm(&t_str);
                    u.set_ss_hour(hh.into());
                    u.set_ss_min(mm.into());
                    u.set_ss_time(t_str.into());
                    u.set_ss_date(d_str.into());
                    let snap = tel_clone.borrow_mut().sample(false);
                    u.set_ss_sub(ss_sub_from_snap(&snap).into());
                    let wx = weather_tm.borrow_mut().poll(snap.wifi_up || snap.usb_up);
                    if wx.valid {
                        u.set_ss_weather(wx.text.into());
                        u.set_ss_weather_main(wx.main_text.into());
                        u.set_ss_weather_detail(wx.detail_text.into());
                        u.set_ss_weather_icon(wx.icon);
                    }
                }
            }
            return;
        }

        let tsec = *timeout_tm.borrow();
        if tsec > 0 {
            let dl = read_deadline(&cfg_tm.run_dir);
            let now = now_epoch();
            let rem = dl - now;
            if dl > 0 && rem <= 0 {
                ss_active_tm.set(true);
                ensure_dimmed(&cfg_tm, &saved_bl_tm, &dimmed_tm);
                write_deadline(&cfg_tm.run_dir, 0);
                ss_pos_idx_tm.set(0);
                ss_last_move_tm.set(now);
                let (fx, fy) = SS_POSITIONS[0];
                let snap = tel_clone.borrow_mut().sample(false);
                *ss_last_min_tm.borrow_mut() = snap.time_text.clone();
                pa_tm.set(0);
                let (nm, ns, ne, _) = night_cfg_tm.get();
                if let Some(u) = ui_weak.upgrade() {
                    u.set_settings_open(false);
                    u.set_margins_open(false);
                    u.set_wifi_open(false);
                    u.set_kb_open(false);
                    u.set_power_confirm_action(0);
                    u.set_ss_night_red(is_night_red_now(nm, ns, ne));
                    u.set_ss_x_frac(fx);
                    u.set_ss_y_frac(fy);
                    let (hh, mm) = split_hh_mm(&snap.time_text);
                    u.set_ss_hour(hh.into());
                    u.set_ss_min(mm.into());
                    u.set_ss_time(snap.time_text.clone().into());
                    u.set_ss_date(snap.date_short.clone().into());
                    u.set_ss_sub(ss_sub_from_snap(&snap).into());
                    let wx = weather_tm.borrow_mut().poll(snap.wifi_up || snap.usb_up);
                    if wx.valid {
                        u.set_ss_weather(wx.text.into());
                        u.set_ss_weather_main(wx.main_text.into());
                        u.set_ss_weather_detail(wx.detail_text.into());
                        u.set_ss_weather_icon(wx.icon);
                    }
                    u.set_screensaver_active(true);
                }
                eprintln!("Timeout ({tsec}s) -> AMOLED clock screensaver");
                return;
            } else if dl > 0 && rem > 0 && rem <= DIM_SECS {
                ensure_dimmed(&cfg_tm, &saved_bl_tm, &dimmed_tm);
            } else {
                restore_bl(&cfg_tm, &saved_bl_tm, &dimmed_tm);
            }
        } else {
            restore_bl(&cfg_tm, &saved_bl_tm, &dimmed_tm);
        }

        let mut count = tick_count.borrow_mut();
        *count += 1;
        if *count % refresh_every != 0 {
            return;
        }
        let Some(u) = ui_weak.upgrade() else { return };
        if *count % 120 == 0 {
            let mut idx = shift_idx_tm.borrow_mut();
            *idx = (*idx + 1) % shift_offsets.len();
            let (sx, sy) = shift_offsets[*idx];
            u.set_shift_x(sx);
            u.set_shift_y(sy);
        }
        let cur_phase = if lite_mode {
            0.0
        } else {
            let next_phase = (phase_tm.get() + 0.45) % std::f32::consts::TAU;
            phase_tm.set(next_phase);
            next_phase
        };
        let snap = tel_clone.borrow_mut().sample(true);
        let wx = weather_tm.borrow_mut().poll(snap.wifi_up || snap.usb_up);
        if wx.valid && (*count % 15 == 1) {
            u.set_ss_weather(wx.text.into());
            u.set_ss_weather_main(wx.main_text.into());
            u.set_ss_weather_detail(wx.detail_text.into());
            u.set_ss_weather_icon(wx.icon);
        }
        u.set_d(to_ui_data(&snap, cur_phase, lite_mode));
    });

    thread_local! {
        static CTL: RefCell<Option<Ctl>> = const { RefCell::new(None) };
    }
    CTL.with(|c| {
        *c.borrow_mut() = Some(Ctl {
            cfg: cfg.clone(),
            ui: ui.as_weak(),
            awake: awake.clone(),
            ss_active: ss_active.clone(),
            tel: telemetry.clone(),
            timeout: timeout_secs.clone(),
            timer: timer.clone(),
            saved_bl: saved_bl.clone(),
            dimmed: dimmed.clone(),
            phase: phase.clone(),
            lite_mode,
        });
    });

    // Thread 1: sigwait for instant SIGUSR1 (sleep) / SIGUSR2 (wake)
    thread::spawn(move || {
        loop {
            let mut sig: libc::c_int = 0;
            let rc = unsafe { libc::sigwait(&sigset, &mut sig) };
            if rc != 0 {
                continue;
            }
            let wake = sig == libc::SIGUSR2;
            let _ = slint::invoke_from_event_loop(move || {
                CTL.with(|cell| {
                    let b = cell.borrow();
                    let Some(ctl) = b.as_ref() else { return };
                    if wake {
                        do_wake(ctl, "powerkey");
                    } else {
                        do_sleep(ctl);
                    }
                });
            });
        }
    });

    // Return Mesa shader-compile temporary heap arenas to OS right after startup
    Timer::single_shot(Duration::from_secs(2), || {
        unsafe { malloc_trim(0); }
    });
    ui.run()
}
