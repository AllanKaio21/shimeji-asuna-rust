//! Open-Meteo weather polling service (no API key required).
//!
//! Mirrors `WeatherService.java`.

use std::time::Duration;

use asuna_core::{AiConfig, WeatherCondition};
use chrono::{Local, NaiveDate};
use serde_json::Value;
use tracing::debug;

/// Parsed weather reading for a given date.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherSnapshot {
    pub condition: WeatherCondition,
    pub temperature_c: f64,
    pub wmo_code: i32,
    pub date: NaiveDate,
}

impl WeatherSnapshot {
    /// Returns temperature rounded to the nearest integer degree Celsius.
    pub fn rounded_temp_c(&self) -> i32 {
        self.temperature_c.round() as i32
    }
}

/// City search result returned by Open-Meteo's free geocoding API.
#[derive(Debug, Clone, PartialEq)]
pub struct GeoLocation {
    pub name: String,
    pub admin1: String,
    pub country: String,
    pub latitude: f64,
    pub longitude: f64,
}

impl GeoLocation {
    /// Human-readable label suitable for combo boxes / search results.
    pub fn display_label(&self) -> String {
        let mut parts = vec![self.name.clone()];
        if !self.admin1.trim().is_empty() {
            parts.push(self.admin1.clone());
        }
        if !self.country.trim().is_empty() {
            parts.push(self.country.clone());
        }
        parts.join(", ")
    }
}

/// Builds the Open-Meteo geocoding search URL (no API key required).
pub fn build_geocoding_url(query: &str) -> String {
    let mut encoded = String::new();
    for b in query.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(b as char);
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={encoded}&count=5&language=pt&format=json"
    )
}

/// Parses an Open-Meteo geocoding JSON response into [`GeoLocation`] results.
pub fn parse_geocoding_json(json_str: &str) -> Vec<GeoLocation> {
    let Ok(root) = serde_json::from_str::<Value>(json_str) else {
        return Vec::new();
    };
    let Some(results) = root.get("results").and_then(Value::as_array) else {
        return Vec::new();
    };
    results
        .iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.trim().to_string();
            let latitude = item.get("latitude")?.as_f64()?;
            let longitude = item.get("longitude")?.as_f64()?;
            if name.is_empty() || !latitude.is_finite() || !longitude.is_finite() {
                return None;
            }
            let admin1 = item
                .get("admin1")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let country = item
                .get("country")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            Some(GeoLocation {
                name,
                admin1,
                country,
                latitude,
                longitude,
            })
        })
        .collect()
}

/// Builds the Open-Meteo `/v1/forecast` URL for the given coordinates.
pub fn build_forecast_url(lat: f64, lon: f64) -> String {
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}&current=temperature_2m,weather_code"
    )
}

/// Parses an Open-Meteo `/v1/forecast` JSON response into a [`WeatherSnapshot`].
pub fn parse_open_meteo_json(json_str: &str, date: NaiveDate) -> Option<WeatherSnapshot> {
    if json_str.trim().is_empty() {
        return None;
    }
    let root: Value = serde_json::from_str(json_str).ok()?;
    let current = root.get("current")?.as_object()?;
    let temp = current.get("temperature_2m")?.as_f64()?;
    let code = current.get("weather_code")?.as_i64()?;
    if !temp.is_finite() || code < 0 || code > i32::MAX as i64 {
        return None;
    }
    let wmo_code = code as i32;
    Some(WeatherSnapshot {
        condition: WeatherCondition::classify(wmo_code, temp),
        temperature_c: temp,
        wmo_code,
        date,
    })
}

/// Stateful weather poller that deduplicates notifications per day and condition.
pub struct WeatherService {
    latitude: f64,
    longitude: f64,
    poll_interval_minutes: u32,
    enabled: bool,
    client: reqwest::Client,
    last_notified_condition: Option<WeatherCondition>,
    last_notified_date: Option<NaiveDate>,
    latest_snapshot: Option<WeatherSnapshot>,
}

impl WeatherService {
    /// Creates a new service from [`AiConfig`].
    pub fn from_config(config: &AiConfig) -> Self {
        Self::new(
            config.weather_latitude,
            config.weather_longitude,
            config.weather_poll_interval_minutes.max(5) as u32,
            config.weather_enabled,
        )
    }

    /// Creates a new service with explicit coordinates and polling interval.
    pub fn new(latitude: f64, longitude: f64, poll_interval_minutes: u32, enabled: bool) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            latitude,
            longitude,
            poll_interval_minutes: poll_interval_minutes.max(5),
            enabled,
            client,
            last_notified_condition: None,
            last_notified_date: None,
            latest_snapshot: None,
        }
    }

    /// Returns the most recently fetched snapshot, if any.
    pub fn latest_snapshot(&self) -> Option<&WeatherSnapshot> {
        self.latest_snapshot.as_ref()
    }

    /// Returns the configured polling interval in minutes.
    pub fn poll_interval_minutes(&self) -> u32 {
        self.poll_interval_minutes
    }

    /// Evaluates a fetched JSON payload against deduplication state.
    /// Returns `Some(snapshot)` only on the first check of the day or when the condition changes.
    pub fn poll_with_json(
        &mut self,
        json: Option<&str>,
        today: NaiveDate,
    ) -> Option<WeatherSnapshot> {
        if !self.enabled {
            return None;
        }
        let snap = parse_open_meteo_json(json?, today)?;
        self.latest_snapshot = Some(snap.clone());

        let first_of_day = self.last_notified_date != Some(today);
        let condition_changed = self.last_notified_condition != Some(snap.condition);
        if !first_of_day && !condition_changed {
            return None;
        }

        self.last_notified_date = Some(today);
        self.last_notified_condition = Some(snap.condition);
        Some(snap)
    }

    /// Fetches the current weather from Open-Meteo, failing silently on offline/timeout errors.
    pub async fn poll_once(&mut self) -> Option<WeatherSnapshot> {
        if !self.enabled {
            return None;
        }
        let url = build_forecast_url(self.latitude, self.longitude);
        let resp = match self
            .client
            .get(&url)
            .header("Accept", "application/json")
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                debug!(status = %r.status(), "Weather poll returned non-success status");
                return None;
            }
            Err(err) => {
                debug!(%err, "Weather poll skipped (offline/timeout)");
                return None;
            }
        };
        let body = resp.text().await.ok()?;
        let today = Local::now().date_naive();
        self.poll_with_json(Some(&body), today)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_expected_open_meteo_url() {
        let url = build_forecast_url(-16.3281, -48.9534);
        assert_eq!(
            url,
            "https://api.open-meteo.com/v1/forecast?latitude=-16.3281&longitude=-48.9534&current=temperature_2m,weather_code"
        );
    }

    #[test]
    fn parses_json_and_deduplicates_per_day_and_condition() {
        let day1 = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let day2 = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let mild = r#"{"current":{"temperature_2m":24.4,"weather_code":1}}"#;
        let rain = r#"{"current":{"temperature_2m":21.2,"weather_code":63}}"#;

        let mut svc = WeatherService::new(-16.3281, -48.9534, 60, true);
        let first = svc.poll_with_json(Some(mild), day1).unwrap();
        assert_eq!(first.condition, WeatherCondition::MildSun);
        assert_eq!(first.rounded_temp_c(), 24);

        // Same day + same condition must not re-fire
        assert!(svc.poll_with_json(Some(mild), day1).is_none());

        // Same day + new condition fires
        let second = svc.poll_with_json(Some(rain), day1).unwrap();
        assert_eq!(second.condition, WeatherCondition::Rain);

        // Next day fires even for same condition
        let third = svc.poll_with_json(Some(rain), day2).unwrap();
        assert_eq!(third.date, day2);

        // Malformed JSON is ignored silently
        assert!(svc.poll_with_json(Some("{bad"), day2).is_none());
    }

    #[test]
    fn geocoding_url_and_parser_work() {
        let url = build_geocoding_url("São Paulo");
        assert!(url.contains("geocoding-api.open-meteo.com/v1/search?name="));
        assert!(url.contains("Paulo"));

        let sample = r#"{"results":[{"name":"São Paulo","admin1":"São Paulo","country":"Brasil","latitude":-23.5475,"longitude":-46.63611}]}"#;
        let locs = parse_geocoding_json(sample);
        assert_eq!(locs.len(), 1);
        assert_eq!(locs[0].display_label(), "São Paulo, São Paulo, Brasil");
        assert!((locs[0].latitude - (-23.5475)).abs() < 1e-4);
    }
}
