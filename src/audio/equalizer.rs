// SPDX-FileCopyrightText: 2026  Amberol Plus contributors
// SPDX-License-Identifier: GPL-3.0-or-later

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
