//! Weather condition classification mapped from Open-Meteo WMO codes and temperature.
//!
//! Mirrors `WeatherCondition.java`.

/// Simplified weather categories pointing into `weather_sheet.png` (2x2 grid).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WeatherCondition {
    Rain,
    Heat,
    Cold,
    MildSun,
}

impl WeatherCondition {
    /// Cell index in `img/Asuna/weather_sheet.png`.
    pub fn sheet_index(self) -> usize {
        match self {
            Self::Rain => 0,
            Self::Heat => 1,
            Self::Cold => 2,
            Self::MildSun => 3,
        }
    }

    /// Existing fallback behavior name when the weather sprite sheet is unavailable.
    pub fn fallback_behavior(self) -> &'static str {
        match self {
            Self::Rain | Self::Cold => "SitDown",
            Self::Heat => "Sleep",
            Self::MildSun => "SitWhileDanglingLegs",
        }
    }

    /// Classifies a WMO weather code and temperature (°C) into a reaction category.
    /// Precipitation and thunderstorms take precedence over temperature extremes.
    pub fn classify(wmo_code: i32, temperature_celsius: f64) -> Self {
        if is_precipitation_or_storm(wmo_code) {
            return Self::Rain;
        }
        if temperature_celsius >= 32.0 {
            return Self::Heat;
        }
        if temperature_celsius <= 16.0 {
            return Self::Cold;
        }
        Self::MildSun
    }
}

fn is_precipitation_or_storm(code: i32) -> bool {
    matches!(code, 51..=57 | 61..=67 | 80..=82 | 95..=99)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_wmo_codes_with_rain_precedence() {
        assert_eq!(WeatherCondition::classify(63, 38.0), WeatherCondition::Rain);
        assert_eq!(WeatherCondition::classify(95, 10.0), WeatherCondition::Rain);
        assert_eq!(WeatherCondition::classify(51, 22.0), WeatherCondition::Rain);
        assert_eq!(WeatherCondition::classify(82, 22.0), WeatherCondition::Rain);
        assert_eq!(WeatherCondition::classify(0, 32.0), WeatherCondition::Heat);
        assert_eq!(WeatherCondition::classify(1, 16.0), WeatherCondition::Cold);
        assert_eq!(
            WeatherCondition::classify(2, 24.5),
            WeatherCondition::MildSun
        );

        assert_eq!(WeatherCondition::Rain.sheet_index(), 0);
        assert_eq!(WeatherCondition::Heat.fallback_behavior(), "Sleep");
        assert_eq!(
            WeatherCondition::MildSun.fallback_behavior(),
            "SitWhileDanglingLegs"
        );
    }
}
