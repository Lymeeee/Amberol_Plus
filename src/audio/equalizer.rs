// SPDX-FileCopyrightText: 2026  Amberol Plus contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;

pub const EQ_BAND_COUNT: usize = 9;
pub const EQ_MIN_GAIN_DB: f64 = -10.0;
pub const EQ_MAX_GAIN_DB: f64 = 10.0;

pub const EQ_FREQUENCIES: [f64; EQ_BAND_COUNT] = [
    63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

pub const EQ_BAND_LABELS: [&str; EQ_BAND_COUNT] =
    ["63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];

#[derive(Clone, Copy, Debug)]
pub struct EqualizerPreset {
    pub id: &'static str,
    pub gains: [f64; EQ_BAND_COUNT],
}

pub const EQ_PRESETS: &[EqualizerPreset] = &[
    EqualizerPreset {
        id: "flat",
        gains: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    EqualizerPreset {
        id: "bass-boost",
        gains: [6.0, 4.5, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    EqualizerPreset {
        id: "treble-boost",
        gains: [0.0, 0.0, 0.0, 0.0, 0.0, 1.5, 3.5, 5.0, 6.0],
    },
    EqualizerPreset {
        id: "vocal",
        gains: [-2.0, -1.0, 0.5, 2.5, 4.0, 3.5, 1.5, 0.0, -1.0],
    },
    EqualizerPreset {
        id: "pop",
        gains: [-1.5, 1.5, 3.5, 4.0, 2.0, 0.0, -1.0, -1.0, -1.5],
    },
    EqualizerPreset {
        id: "rock",
        gains: [4.0, 3.0, 1.0, -1.5, -1.0, 1.5, 3.5, 4.5, 4.5],
    },
    EqualizerPreset {
        id: "jazz",
        gains: [2.5, 1.5, 0.5, 1.5, -1.0, -1.0, 0.0, 1.5, 2.5],
    },
    EqualizerPreset {
        id: "classical",
        gains: [3.0, 2.0, 0.5, 0.0, 0.0, 0.0, -1.0, 1.5, 3.0],
    },
    EqualizerPreset {
        id: "electronic",
        gains: [5.0, 3.5, 1.0, -1.0, 0.0, 2.0, 3.0, 4.0, 4.5],
    },
    EqualizerPreset {
        id: "acoustic",
        gains: [2.5, 2.0, 1.0, 0.5, 1.5, 1.5, 2.0, 2.5, 1.5],
    },
];

#[derive(Clone, Debug, PartialEq)]
pub struct EqualizerSettings {
    pub enabled: bool,
    pub gains: [f64; EQ_BAND_COUNT],
}

impl Default for EqualizerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            gains: [0.0; EQ_BAND_COUNT],
        }
    }
}

impl EqualizerSettings {
    pub fn clamp_gain(gain: f64) -> f64 {
        if gain.is_finite() {
            gain.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB)
        } else {
            0.0
        }
    }

    pub fn from_slice(enabled: bool, values: &[f64]) -> Self {
        let mut gains = [0.0; EQ_BAND_COUNT];
        for (dst, &src) in gains.iter_mut().zip(values.iter()) {
            *dst = Self::clamp_gain(src);
        }
        Self { enabled, gains }
    }

    pub fn matching_preset_index(&self) -> Option<usize> {
        EQ_PRESETS.iter().position(|preset| {
            preset
                .gains
                .iter()
                .zip(self.gains.iter())
                .all(|(a, b)| (a - b).abs() < 0.05)
        })
    }

    pub fn auto_preamp_db(&self) -> f64 {
        if !self.enabled {
            return 0.0;
        }
        let max_boost = self
            .gains
            .iter()
            .copied()
            .map(Self::clamp_gain)
            .fold(0.0_f64, f64::max);
        -max_boost
    }

    pub fn auto_preamp_linear(&self) -> f64 {
        let db = self.auto_preamp_db();
        if db.abs() < 1e-6 {
            1.0
        } else {
            10.0_f64.powf(db / 20.0)
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EqualizerProfileStore {
    profiles: HashMap<String, (String, EqualizerSettings)>,
}

impl EqualizerProfileStore {
    pub fn from_json(raw: &str) -> Self {
        let mut profiles = HashMap::new();
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(raw)
        else {
            return Self { profiles };
        };

        for (device_id, entry) in map {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let name = obj
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(&device_id)
                .to_string();
            let enabled = obj
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let gains: Vec<f64> = obj
                .get("gains")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_f64()).collect())
                .unwrap_or_default();
            profiles.insert(
                device_id,
                (name, EqualizerSettings::from_slice(enabled, &gains)),
            );
        }

        Self { profiles }
    }

    pub fn to_json(&self) -> String {
        let mut map = serde_json::Map::with_capacity(self.profiles.len());
        for (device_id, (name, settings)) in &self.profiles {
            map.insert(
                device_id.clone(),
                serde_json::json!({
                    "name": name,
                    "enabled": settings.enabled,
                    "gains": settings.gains.as_slice(),
                }),
            );
        }
        serde_json::to_string(&serde_json::Value::Object(map)).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty()
    }

    pub fn get(&self, device_id: &str) -> Option<&EqualizerSettings> {
        self.profiles.get(device_id).map(|(_, settings)| settings)
    }

    pub fn set(&mut self, device_id: &str, device_name: &str, settings: EqualizerSettings) {
        self.profiles.insert(
            device_id.to_string(),
            (device_name.to_string(), settings),
        );
    }
}
