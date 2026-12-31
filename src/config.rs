use serde::de::{self, Deserializer};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG_PATH: &str = "/etc/nodepane/config.toml";

/// Three-state hardware/feature toggle:
/// - `Auto` (default): auto-detect from sysfs/filesystem
/// - `On` (`true` / `"on"`): force enabled
/// - `Off` (`false` / `"off"`): force disabled
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FeatureToggle {
    #[default]
    Auto,
    On,
    Off,
}

impl FeatureToggle {
    pub fn resolve(self, detected: bool) -> bool {
        match self {
            Self::Auto => detected,
            Self::On => true,
            Self::Off => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

impl<'de> Deserialize<'de> for FeatureToggle {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ToggleVisitor;

        impl<'de> de::Visitor<'de> for ToggleVisitor {
            type Value = FeatureToggle;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a boolean or one of \"auto\", \"on\", \"off\"")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(if v { FeatureToggle::On } else { FeatureToggle::Off })
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                match v.trim().to_ascii_lowercase().as_str() {
                    "auto" | "" => Ok(FeatureToggle::Auto),
                    "on" | "true" | "yes" | "1" => Ok(FeatureToggle::On),
                    "off" | "false" | "no" | "0" => Ok(FeatureToggle::Off),
                    other => Err(E::custom(format!("invalid feature toggle: {other}"))),
                }
            }
        }

        deserializer.deserialize_any(ToggleVisitor)
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default)]
pub struct SafeArea {
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
}

impl SafeArea {
    pub fn clamped(self) -> Self {
        Self {
            top: self.top.clamp(0, 120),
            bottom: self.bottom.clamp(0, 120),
            left: self.left.clamp(0, 120),
            right: self.right.clamp(0, 120),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DeviceConfig {
    pub name: String,
    pub state_dir: String,
    pub run_dir: String,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            name: "NodePane".into(),
            state_dir: "/var/lib/nodepane".into(),
            run_dir: "/run/nodepane".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FeaturesConfig {
    pub battery: FeatureToggle,
    pub backlight: FeatureToggle,
    pub wifi: FeatureToggle,
    pub docker: FeatureToggle,
    pub thermal: FeatureToggle,
    pub power_actions: FeatureToggle,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DisplayConfig {
    pub scale_factor: f32,
    pub landscape_rotation: i32,
    pub drm_card: String,
    pub backlight: String,
    pub preview_width: usize,
    pub preview_height: usize,
    pub safe_area: SafeArea,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            scale_factor: 0.0,
            landscape_rotation: 90,
            drm_card: "auto".into(),
            backlight: "auto".into(),
            preview_width: 1920,
            preview_height: 1080,
            safe_area: SafeArea::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct CpuConfig {
    pub policies: Vec<String>,
    pub lite_pin_policy: String,
}

impl Default for CpuConfig {
    fn default() -> Self {
        Self {
            policies: vec!["auto".into()],
            lite_pin_policy: "auto".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PowerConfig {
    pub battery_supply: String,
    pub charger_supply: String,
    pub throttle_current_ua: i64,
}

impl Default for PowerConfig {
    fn default() -> Self {
        Self {
            battery_supply: "auto".into(),
            charger_supply: "auto".into(),
            throttle_current_ua: 1_000_000,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ThermalConfig {
    pub cpu_prefixes: Vec<String>,
    pub gpu_prefixes: Vec<String>,
    pub wlan_prefixes: Vec<String>,
    pub pmic_prefixes: Vec<String>,
}

impl Default for ThermalConfig {
    fn default() -> Self {
        Self {
            cpu_prefixes: vec!["cpu".into(), "soc".into(), "x86_pkg".into(), "coretemp".into()],
            gpu_prefixes: vec!["gpu".into(), "v3d".into()],
            wlan_prefixes: vec!["wlan".into(), "wifi".into(), "iwlwifi".into()],
            pmic_prefixes: vec!["pm8150".into(), "pmic".into(), "acpitz".into()],
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    pub primary_iface: String,
    pub wifi_iface: String,
    pub secondary_iface: String,
    pub docker_sock: String,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            primary_iface: "auto".into(),
            wifi_iface: "auto".into(),
            secondary_iface: String::new(),
            docker_sock: "/var/run/docker.sock".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ScreensaverConfig {
    pub move_interval_secs: i64,
}

impl Default for ScreensaverConfig {
    fn default() -> Self {
        Self {
            move_interval_secs: 300,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WeatherConfig {
    pub enabled: FeatureToggle,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub unit: String,
    pub refresh_secs: u64,
}

impl Default for WeatherConfig {
    fn default() -> Self {
        Self {
            enabled: FeatureToggle::Auto,
            latitude: None,
            longitude: None,
            unit: "C".into(),
            refresh_secs: 900,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub device: DeviceConfig,
    pub features: FeaturesConfig,
    pub display: DisplayConfig,
    pub cpu: CpuConfig,
    pub power: PowerConfig,
    pub thermal: ThermalConfig,
    pub network: NetworkConfig,
    pub screensaver: ScreensaverConfig,
    pub weather: WeatherConfig,
}

#[derive(Debug, Clone)]
pub struct ResolvedConfig {
    pub source_path: Option<String>,
    pub device_name: String,
    pub state_dir: String,
    pub run_dir: String,

    pub scale_factor: f32,
    pub landscape_rotation: i32,
    pub drm_card: String,
    pub preview_width: usize,
    pub preview_height: usize,
    pub default_safe_area: SafeArea,

    pub backlight_brightness_path: Option<String>,
    pub backlight_max: i32,

    pub battery_dir: Option<String>,
    pub charger_dir: Option<String>,
    pub throttle_current_ua: i64,

    pub cpu_policies: Vec<String>,
    pub lite_pin_cpus: Vec<usize>,
    pub lite_footer_text: String,

    pub thermal_cpu_prefixes: Vec<String>,
    pub thermal_gpu_prefixes: Vec<String>,
    pub thermal_wlan_prefixes: Vec<String>,
    pub thermal_pmic_prefixes: Vec<String>,

    pub primary_iface: String,
    pub wifi_iface: String,
    pub secondary_iface: String,
    pub docker_sock: String,

    pub screensaver_move_secs: i64,

    pub weather_enabled: bool,
    pub weather_lat: Option<f64>,
    pub weather_lon: Option<f64>,
    pub weather_fahrenheit: bool,
    pub weather_refresh_secs: u64,

    pub has_battery: bool,
    pub has_backlight: bool,
    pub has_wifi: bool,
    pub has_docker: bool,
    pub has_thermal: bool,
    pub has_power_actions: bool,

    raw_features: FeaturesConfig,
}

fn read_trim(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn is_auto(s: &str) -> bool {
    let t = s.trim();
    t.is_empty() || t.eq_ignore_ascii_case("auto")
}

fn is_none(s: &str) -> bool {
    s.trim().eq_ignore_ascii_case("none")
}

fn discover_backlight(spec: &str) -> (Option<String>, i32) {
    if is_none(spec) {
        return (None, 100);
    }
    let dir = if is_auto(spec) {
        let Ok(entries) = fs::read_dir("/sys/class/backlight") else {
            return (None, 100);
        };
        let mut names: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        names.sort();
        match names.into_iter().next() {
            Some(p) => p,
            None => return (None, 100),
        }
    } else if spec.starts_with('/') {
        let p = PathBuf::from(spec);
        if p.file_name().and_then(|n| n.to_str()) == Some("brightness") {
            p.parent().map(|pp| pp.to_path_buf()).unwrap_or(p)
        } else {
            p
        }
    } else {
        PathBuf::from(format!("/sys/class/backlight/{spec}"))
    };
    let br = dir.join("brightness");
    if !br.exists() {
        return (None, 100);
    }
    let max_b = read_trim(dir.join("max_brightness"))
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(100);
    (Some(br.to_string_lossy().to_string()), max_b)
}

fn discover_power_supply(spec: &str, match_types: &[&str]) -> Option<String> {
    if is_none(spec) {
        return None;
    }
    if !is_auto(spec) {
        let p = if spec.starts_with('/') {
            PathBuf::from(spec)
        } else {
            PathBuf::from(format!("/sys/class/power_supply/{spec}"))
        };
        return if p.exists() {
            Some(p.to_string_lossy().to_string())
        } else {
            None
        };
    }
    let entries = fs::read_dir("/sys/class/power_supply").ok()?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        let Some(ty) = read_trim(p.join("type")) else { continue };
        if match_types.iter().any(|t| ty.eq_ignore_ascii_case(t)) {
            return Some(p.to_string_lossy().to_string());
        }
    }
    None
}

fn policy_index(name: &str) -> usize {
    name.strip_prefix("policy")
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(usize::MAX)
}

fn discover_cpu_policies(spec: &[String]) -> Vec<String> {
    let want_auto = spec.is_empty() || (spec.len() == 1 && is_auto(&spec[0]));
    if !want_auto {
        return spec
            .iter()
            .filter(|s| !s.trim().is_empty() && !is_none(s))
            .take(3)
            .cloned()
            .collect();
    }
    let Ok(entries) = fs::read_dir("/sys/devices/system/cpu/cpufreq") else {
        return Vec::new();
    };
    let mut list: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("policy") { Some(name) } else { None }
        })
        .collect();
    list.sort_by_key(|n| policy_index(n));
    list.truncate(3);
    list
}

fn read_related_cpus(policy: &str) -> Vec<usize> {
    let p = format!("/sys/devices/system/cpu/cpufreq/{policy}/related_cpus");
    read_trim(p)
        .map(|txt| {
            txt.split_whitespace()
                .filter_map(|t| t.parse::<usize>().ok())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

fn discover_lite_pin_cpus(spec: &str, policies: &[String]) -> Vec<usize> {
    if is_none(spec) {
        return Vec::new();
    }
    if is_auto(spec) {
        if policies.len() > 1 {
            return read_related_cpus(&policies[0]);
        }
        return Vec::new();
    }
    read_related_cpus(spec)
}

fn discover_wifi_iface(spec: &str) -> String {
    if is_none(spec) {
        return String::new();
    }
    if !is_auto(spec) {
        let p = PathBuf::from(format!("/sys/class/net/{spec}"));
        return if p.exists() { spec.trim().to_string() } else { String::new() };
    }
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return String::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name == "lo" {
                return None;
            }
            let p = e.path();
            if p.join("wireless").is_dir() || p.join("phy80211").exists() {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    names.sort();
    names.into_iter().next().unwrap_or_default()
}

fn discover_primary_iface(spec: &str, wifi_iface: &str) -> String {
    if is_none(spec) {
        return String::new();
    }
    if !is_auto(spec) {
        return spec.trim().to_string();
    }
    if !wifi_iface.is_empty() {
        return wifi_iface.to_string();
    }
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return String::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            if n == "lo" || n.starts_with("docker") || n.starts_with("br-") || n.starts_with("veth") {
                None
            } else {
                Some(n)
            }
        })
        .collect();
    names.sort_by_key(|n| {
        if n.starts_with("eth") || n.starts_with("end") || n.starts_with("enp") {
            0
        } else if n.starts_with("wlan") || n.starts_with("wlp") {
            1
        } else {
            2
        }
    });
    names.into_iter().next().unwrap_or_default()
}

fn has_thermal_zones() -> bool {
    let Ok(entries) = fs::read_dir("/sys/class/thermal") else {
        return false;
    };
    entries.flatten().any(|e| {
        e.file_name().to_string_lossy().starts_with("thermal_zone")
    })
}

fn format_cpu_range(cpus: &[usize]) -> String {
    if cpus.is_empty() {
        return String::new();
    }
    let mut sorted = cpus.to_vec();
    sorted.sort();
    sorted.dedup();
    if let (Some(&first), Some(&last)) = (sorted.first(), sorted.last()) {
        if sorted.len() == last - first + 1 && first != last {
            return format!("{first}-{last}");
        }
    }
    sorted.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",")
}

impl ResolvedConfig {
    pub fn load(cli_path: Option<&str>) -> Self {
        let env_path = std::env::var("NODEPANE_CONFIG").ok();
        let candidate = cli_path
            .map(|s| s.to_string())
            .or(env_path)
            .or_else(|| {
                if Path::new(DEFAULT_CONFIG_PATH).exists() {
                    Some(DEFAULT_CONFIG_PATH.to_string())
                } else {
                    None
                }
            });

        let (raw, source_path) = match candidate {
            Some(path) => match fs::read_to_string(&path) {
                Ok(text) => match toml::from_str::<Config>(&text) {
                    Ok(cfg) => (cfg, Some(path)),
                    Err(e) => {
                        eprintln!("config: failed to parse {path}: {e}; using defaults");
                        (Config::default(), None)
                    }
                },
                Err(e) => {
                    eprintln!("config: failed to read {path}: {e}; using defaults");
                    (Config::default(), None)
                }
            },
            None => (Config::default(), None),
        };

        let (bl_path, bl_max) = discover_backlight(&raw.display.backlight);
        let bat_dir = discover_power_supply(&raw.power.battery_supply, &["Battery"]);
        let chg_dir = discover_power_supply(&raw.power.charger_supply, &["USB", "Mains", "USB_PD", "USB_C"]);
        let cpu_policies = discover_cpu_policies(&raw.cpu.policies);
        let lite_pin_cpus = discover_lite_pin_cpus(&raw.cpu.lite_pin_policy, &cpu_policies);
        let wifi_iface = discover_wifi_iface(&raw.network.wifi_iface);
        let primary_iface = discover_primary_iface(&raw.network.primary_iface, &wifi_iface);

        let has_backlight = raw.features.backlight.resolve(bl_path.is_some());
        let has_battery = raw.features.battery.resolve(bat_dir.is_some());
        let has_wifi = raw.features.wifi.resolve(!wifi_iface.is_empty());
        let has_docker = raw.features.docker.resolve(Path::new(&raw.network.docker_sock).exists());
        let has_thermal = raw.features.thermal.resolve(has_thermal_zones());
        let has_power_actions = raw.features.power_actions.resolve(Path::new("/usr/bin/systemctl").exists());

        let lite_footer_text = if lite_pin_cpus.is_empty() {
            "LITE MODE · HTOP TUI · 3s".to_string()
        } else {
            format!("LITE MODE · HTOP TUI · 3s · CORES {}", format_cpu_range(&lite_pin_cpus))
        };

        let rot = match raw.display.landscape_rotation {
            270 => 270,
            _ => 90,
        };

        Self {
            source_path,
            device_name: if raw.device.name.trim().is_empty() { "NodePane".into() } else { raw.device.name.trim().to_string() },
            state_dir: if raw.device.state_dir.trim().is_empty() { "/var/lib/nodepane".into() } else { raw.device.state_dir.trim().to_string() },
            run_dir: if raw.device.run_dir.trim().is_empty() { "/run/nodepane".into() } else { raw.device.run_dir.trim().to_string() },
            scale_factor: raw.display.scale_factor,
            landscape_rotation: rot,
            drm_card: if raw.display.drm_card.trim().is_empty() { "auto".into() } else { raw.display.drm_card.trim().to_string() },
            preview_width: raw.display.preview_width.max(320),
            preview_height: raw.display.preview_height.max(240),
            default_safe_area: raw.display.safe_area.clamped(),
            backlight_brightness_path: if has_backlight { bl_path } else { None },
            backlight_max: bl_max,
            battery_dir: if has_battery { bat_dir } else { None },
            charger_dir: if has_battery { chg_dir } else { None },
            throttle_current_ua: raw.power.throttle_current_ua.max(0),
            cpu_policies,
            lite_pin_cpus,
            lite_footer_text,
            thermal_cpu_prefixes: raw.thermal.cpu_prefixes,
            thermal_gpu_prefixes: raw.thermal.gpu_prefixes,
            thermal_wlan_prefixes: raw.thermal.wlan_prefixes,
            thermal_pmic_prefixes: raw.thermal.pmic_prefixes,
            primary_iface,
            wifi_iface: if has_wifi { wifi_iface } else { String::new() },
            secondary_iface: raw.network.secondary_iface.trim().to_string(),
            docker_sock: raw.network.docker_sock.trim().to_string(),
            screensaver_move_secs: raw.screensaver.move_interval_secs.max(10),
            weather_enabled: raw.weather.enabled.resolve(true),
            weather_lat: raw.weather.latitude,
            weather_lon: raw.weather.longitude,
            weather_fahrenheit: raw.weather.unit.trim().eq_ignore_ascii_case("f"),
            weather_refresh_secs: raw.weather.refresh_secs.max(180),
            has_battery,
            has_backlight,
            has_wifi,
            has_docker,
            has_thermal,
            has_power_actions,
            raw_features: raw.features,
        }
    }

    pub fn deadline_path(&self) -> String {
        format!("{}/deadline", self.run_dir)
    }

    pub fn state_path(&self) -> String {
        format!("{}/state", self.run_dir)
    }

    pub fn pid_path(&self) -> String {
        format!("{}/dashboard.pid", self.run_dir)
    }

    pub fn log_summary(&self) {
        let src = self.source_path.as_deref().unwrap_or("defaults");
        eprintln!(
            "config: source={src} device={} scale={} rot={} drm={}",
            self.device_name, self.scale_factor, self.landscape_rotation, self.drm_card
        );
        eprintln!(
            "features: battery={}({}) backlight={}({}) wifi={}({}) docker={}({}) thermal={}({}) power={}({})",
            self.has_battery, self.raw_features.battery.label(),
            self.has_backlight, self.raw_features.backlight.label(),
            self.has_wifi, self.raw_features.wifi.label(),
            self.has_docker, self.raw_features.docker.label(),
            self.has_thermal, self.raw_features.thermal.label(),
            self.has_power_actions, self.raw_features.power_actions.label(),
        );
        eprintln!(
            "hw: bl={:?}(max={}) bat={:?} chg={:?} cpu={:?} pin={:?} net={} wifi={} sec={}",
            self.backlight_brightness_path, self.backlight_max,
            self.battery_dir, self.charger_dir,
            self.cpu_policies, self.lite_pin_cpus,
            self.primary_iface, self.wifi_iface, self.secondary_iface
        );
    }
}

pub fn load_margins(state_dir: &str, defaults: SafeArea) -> SafeArea {
    let p = format!("{state_dir}/margins");
    let raw = match fs::read_to_string(p) {
        Ok(r) => r,
        Err(_) => return defaults.clamped(),
    };
    let mut parts = raw.split_whitespace();
    let top = parts.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(defaults.top);
    let bottom = parts.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(defaults.bottom);
    let left = parts.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(defaults.left);
    let right = parts.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(defaults.right);
    SafeArea { top, bottom, left, right }.clamped()
}

pub fn save_margins(state_dir: &str, m: SafeArea) {
    let c = m.clamped();
    let _ = fs::create_dir_all(state_dir);
    let _ = fs::write(
        format!("{state_dir}/margins"),
        format!("{} {} {} {}\n", c.top, c.bottom, c.left, c.right),
    );
}
