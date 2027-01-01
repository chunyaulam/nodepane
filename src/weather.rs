use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use crate::config::ResolvedConfig;

#[derive(Debug, Default, Clone)]
pub struct WeatherData {
    pub valid: bool,
    pub icon: i32,
    pub text: String,
    pub main_text: String,
    pub detail_text: String,
    pub temp_short: String,
    pub feels_short: String,
    pub meta_short: String,
    pub location: String,
}

pub struct WeatherFetcher {
    enabled: bool,
    cfg_lat: Option<f64>,
    cfg_lon: Option<f64>,
    cfg_location: Option<String>,
    fahrenheit: bool,
    refresh_secs: u64,
    cached: Arc<Mutex<WeatherData>>,
    coords: Arc<Mutex<Option<(f64, f64, String)>>>,
    fetching: Arc<AtomicBool>,
    last_fetch: Option<Instant>,
}

impl WeatherFetcher {
    pub fn new(cfg: &ResolvedConfig) -> Self {
        let initial_coords = match (cfg.weather_lat, cfg.weather_lon) {
            (Some(lat), Some(lon)) => Some((
                lat,
                lon,
                cfg.weather_location
                    .clone()
                    .unwrap_or_else(|| format!("{lat:.2}, {lon:.2}")),
            )),
            _ => None,
        };
        Self {
            enabled: cfg.weather_enabled,
            cfg_lat: cfg.weather_lat,
            cfg_lon: cfg.weather_lon,
            cfg_location: cfg.weather_location.clone(),
            fahrenheit: cfg.weather_fahrenheit,
            refresh_secs: cfg.weather_refresh_secs,
            cached: Arc::new(Mutex::new(WeatherData::default())),
            coords: Arc::new(Mutex::new(initial_coords)),
            fetching: Arc::new(AtomicBool::new(false)),
            last_fetch: None,
        }
    }

    pub fn poll(&mut self, net_online: bool) -> WeatherData {
        if !self.enabled {
            return WeatherData::default();
        }
        let snapshot = self.cached.lock().map(|g| g.clone()).unwrap_or_default();
        if !net_online {
            return snapshot;
        }
        let interval = if snapshot.valid { self.refresh_secs } else { 60 };
        let due = self
            .last_fetch
            .map(|t| t.elapsed().as_secs() >= interval)
            .unwrap_or(true);
        if due && !self.fetching.swap(true, Ordering::AcqRel) {
            self.last_fetch = Some(Instant::now());
            let cached = self.cached.clone();
            let coords = self.coords.clone();
            let flag = self.fetching.clone();
            let cfg_lat = self.cfg_lat;
            let cfg_lon = self.cfg_lon;
            let cfg_location = self.cfg_location.clone();
            let fahrenheit = self.fahrenheit;
            let first_fetch = !snapshot.valid;
            thread::spawn(move || {
                let resolved = match (cfg_lat, cfg_lon) {
                    (Some(lat), Some(lon)) => {
                        let loc = cfg_location.unwrap_or_else(|| format!("{lat:.2}, {lon:.2}"));
                        if first_fetch {
                            eprintln!("weather: cfg=({lat:.4},{lon:.4}) location='{loc}'");
                        }
                        Some((lat, lon, loc))
                    }
                    _ => coords
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .or_else(fetch_ip_geo),
                };
                if let Some((lat, lon, loc)) = resolved {
                    if let Ok(mut g) = coords.lock() {
                        *g = Some((lat, lon, loc.clone()));
                    }
                    if let Some(w) = fetch_open_meteo(lat, lon, loc, fahrenheit) {
                        if let Ok(mut g) = cached.lock() {
                            *g = w;
                        }
                    }
                }
                flag.store(false, Ordering::Release);
            });
        }
        snapshot
    }

    pub fn fetch_blocking(cfg: &ResolvedConfig) -> WeatherData {
        if !cfg.weather_enabled {
            return WeatherData::default();
        }
        let coords = match (cfg.weather_lat, cfg.weather_lon) {
            (Some(lat), Some(lon)) => {
                let loc = cfg
                    .weather_location
                    .clone()
                    .unwrap_or_else(|| format!("{lat:.2}, {lon:.2}"));
                eprintln!("weather: cfg=({lat:.4},{lon:.4}) location='{loc}'");
                Some((lat, lon, loc))
            }
            _ => fetch_ip_geo(),
        };
        coords
            .and_then(|(lat, lon, loc)| fetch_open_meteo(lat, lon, loc, cfg.weather_fahrenheit))
            .unwrap_or_default()
    }
}

fn curl_get(url: &str) -> Option<String> {
    let out = Command::new("curl")
        .args(["-fsS", "--connect-timeout", "4", "--max-time", "6", url])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if body.is_empty() { None } else { Some(body) }
}

fn fetch_ip_geo() -> Option<(f64, f64, String)> {
    let providers = [
        ("https://ipwho.is/", "latitude", "longitude", "city"),
        ("http://ip-api.com/json/?fields=status,lat,lon,city", "lat", "lon", "city"),
        ("https://get.geojs.io/v1/ip/geo.json", "latitude", "longitude", "city"),
    ];
    for (url, lat_k, lon_k, city_k) in providers {
        let Some(body) = curl_get(url) else { continue };
        if let (Some(lat), Some(lon)) = (parse_json_f64(&body, lat_k), parse_json_f64(&body, lon_k)) {
            if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
                let city = parse_json_str(&body, city_k).unwrap_or_default();
                eprintln!("weather: geo=({lat:.4},{lon:.4}) location='{city}' src={url}");
                return Some((lat, lon, city));
            }
        }
    }
    None
}

fn fetch_open_meteo(lat: f64, lon: f64, location: String, fahrenheit: bool) -> Option<WeatherData> {
    let unit_param = if fahrenheit { "&temperature_unit=fahrenheit" } else { "" };
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}&current=temperature_2m,relative_humidity_2m,apparent_temperature,weather_code&daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1{unit_param}"
    );
    let body = curl_get(&url)?;
    let cur = extract_json_object(&body, "current")?;
    let daily = extract_json_object(&body, "daily")?;

    let temp = parse_json_f64(cur, "temperature_2m")?.round() as i32;
    let feels = parse_json_f64(cur, "apparent_temperature")?.round() as i32;
    let hum = parse_json_f64(cur, "relative_humidity_2m")?.round() as i32;
    let code = parse_json_f64(cur, "weather_code").unwrap_or(3.0).round() as i32;
    let hi = parse_json_array_first_f64(daily, "temperature_2m_max")?.round() as i32;
    let lo = parse_json_array_first_f64(daily, "temperature_2m_min")?.round() as i32;

    let unit = if fahrenheit { "°F" } else { "°C" };
    Some(WeatherData {
        valid: true,
        icon: wmo_to_icon(code),
        text: format!("{temp}{unit} · Feels {feels}° · {hum}% · H {hi}° L {lo}°"),
        main_text: format!("{temp}{unit} · H {hi}° L {lo}°"),
        detail_text: format!("Feels {feels}° · {hum}%"),
        temp_short: format!("{temp}°"),
        feels_short: format!("Feels {feels}°"),
        meta_short: format!("{hum}% · {hi}°/{lo}°"),
        location,
    })
}

fn wmo_to_icon(code: i32) -> i32 {
    match code {
        0 => 0,                  // clear / sun
        1 | 2 => 1,              // partly cloudy
        3 => 2,                  // overcast / cloud
        45 | 48 => 3,            // fog
        51..=67 | 80..=82 => 4,  // drizzle / rain
        71..=77 | 85 | 86 => 5,  // snow
        95 | 96 | 99 => 6,       // thunderstorm
        _ => 2,
    }
}

fn extract_json_object<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\":");
    let mut search_from = 0;
    while let Some(rel) = json[search_from..].find(&needle) {
        let start = search_from + rel + needle.len();
        let rest = json[start..].trim_start();
        if rest.starts_with('{') {
            let mut depth = 0i32;
            let mut in_str = false;
            let mut esc = false;
            for (i, ch) in rest.char_indices() {
                if in_str {
                    if esc {
                        esc = false;
                    } else if ch == '\\' {
                        esc = true;
                    } else if ch == '"' {
                        in_str = false;
                    }
                    continue;
                }
                match ch {
                    '"' => in_str = true,
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(&rest[..=i]);
                        }
                    }
                    _ => {}
                }
            }
            return None;
        }
        search_from = start;
    }
    None
}

fn parse_json_str(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":");
    let idx = json.find(&needle)?;
    let rest = json[idx + needle.len()..].trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut esc = false;
    for ch in rest.chars() {
        if esc {
            match ch {
                '"' | '\\' | '/' => out.push(ch),
                'n' => out.push(' '),
                't' => out.push(' '),
                _ => out.push(ch),
            }
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else if ch == '"' {
            return Some(out.trim().to_string());
        } else {
            out.push(ch);
        }
    }
    None
}

fn parse_json_f64(json: &str, key: &str) -> Option<f64> {
    let needle = format!("\"{key}\":");
    let idx = json.find(&needle)?;
    let mut rest = json[idx + needle.len()..].trim_start();
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        return stripped[..end].trim().parse::<f64>().ok();
    }
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '-' || c == '+' || c == '.' || c == 'e' || c == 'E'))
        .unwrap_or(rest.len());
    rest = &rest[..end];
    rest.parse::<f64>().ok()
}

fn parse_json_array_first_f64(json: &str, key: &str) -> Option<f64> {
    let needle = format!("\"{key}\":");
    let idx = json.find(&needle)?;
    let rest = json[idx + needle.len()..].trim_start();
    let arr = rest.strip_prefix('[')?.trim_start();
    let end = arr
        .find(|c: char| !(c.is_ascii_digit() || c == '-' || c == '+' || c == '.' || c == 'e' || c == 'E'))
        .unwrap_or(arr.len());
    arr[..end].parse::<f64>().ok()
}
