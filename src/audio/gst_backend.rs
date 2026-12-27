// SPDX-FileCopyrightText: 2022  Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    cell::{Cell, RefCell},
    str::FromStr,
};

use async_channel::Sender;
use glib::clone;
use gst::prelude::*;
use gtk::glib;
use log::{debug, error, warn};

use crate::audio::{
    EqualizerSettings, PlaybackAction, SeekDirection, EQ_BAND_COUNT, EQ_FREQUENCIES,
};

#[derive(Debug)]
pub struct GstBackend {
    sender: Sender<PlaybackAction>,
    gst_player: gst_play::Play,
    equalizer: Option<GstEqualizer>,
}

#[derive(Debug)]
struct GstEqualizer {
    filter_bin: gst::Element,
    preamp: gst::Element,
    equalizer: gst::Element,
    limiter: Option<gst::Element>,
    applied_preamp_db: Cell<f64>,
    applied_gains: RefCell<[f64; EQ_BAND_COUNT]>,
}

fn send_update_position(sender: &Sender<PlaybackAction>, clock: gst::ClockTime, notify: bool) {
    let pos = clock.seconds();
    if let Err(e) = sender.send_blocking(PlaybackAction::UpdatePosition(pos, notify)) {
        error!("Failed to send UpdatePosition({pos}): {e}");
    }
}

impl GstEqualizer {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let conv_in = gst::ElementFactory::make_with_name("audioconvert", Some("eq-conv-in"))?;
        let capsfilter = gst::ElementFactory::make_with_name("capsfilter", Some("eq-caps"))?;
        let float_caps = gst::Caps::from_str("audio/x-raw,format=F32LE")?;
        capsfilter.set_property("caps", &float_caps);

        let preamp = gst::ElementFactory::make_with_name("volume", Some("eq-preamp"))?;
        preamp.set_property("volume", 1.0_f64);

        let equalizer =
            gst::ElementFactory::make_with_name("equalizer-nbands", Some("amberol-equalizer"))?;
        equalizer.set_property("num-bands", EQ_BAND_COUNT as u32);

        if let Some(proxy) = equalizer.dynamic_cast_ref::<gst::ChildProxy>() {
            for (idx, &freq) in EQ_FREQUENCIES.iter().enumerate() {
                if let Some(band) = proxy.child_by_index(idx as u32) {
                    let bandwidth = freq * std::f64::consts::FRAC_1_SQRT_2;
                    band.set_property("freq", freq);
                    band.set_property("bandwidth", bandwidth);
                    band.set_property("gain", 0.0_f64);
                }
            }
        } else {
            return Err("equalizer-nbands does not implement GstChildProxy".into());
        }

        let limiter = gst::ElementFactory::make_with_name("rglimiter", Some("eq-limiter")).ok();
        if let Some(ref lim) = limiter {
            lim.set_property("enabled", false);
        }

        let conv_out = gst::ElementFactory::make_with_name("audioconvert", Some("eq-conv-out"))?;

        let filter_bin = gst::Bin::builder().name("eq-filter-bin").build();
        filter_bin.add(&conv_in)?;
        filter_bin.add(&capsfilter)?;
        filter_bin.add(&preamp)?;
        filter_bin.add(&equalizer)?;
        if let Some(ref lim) = limiter {
            filter_bin.add(lim)?;
        }
        filter_bin.add(&conv_out)?;

        conv_in.link(&capsfilter)?;
        capsfilter.link(&preamp)?;
        preamp.link(&equalizer)?;
        if let Some(ref lim) = limiter {
            equalizer.link(lim)?;
            lim.link(&conv_out)?;
        } else {
            equalizer.link(&conv_out)?;
        }

        let pad_sink = conv_in.static_pad("sink").unwrap();
        pad_sink.set_active(true).unwrap();
        let ghost_sink = gst::GhostPad::with_target(&pad_sink)?;
        filter_bin.add_pad(&ghost_sink)?;

        let pad_src = conv_out.static_pad("src").unwrap();
        pad_src.set_active(true).unwrap();
        let ghost_src = gst::GhostPad::with_target(&pad_src)?;
        filter_bin.add_pad(&ghost_src)?;

        Ok(Self {
            filter_bin: filter_bin.upcast(),
            preamp,
            equalizer,
            limiter,
            applied_preamp_db: Cell::new(0.0),
            applied_gains: RefCell::new([0.0; EQ_BAND_COUNT]),
        })
    }

    fn apply(&self, settings: &EqualizerSettings) {
        let target_preamp_db = settings.auto_preamp_db();
        if (self.applied_preamp_db.get() - target_preamp_db).abs() > 1e-6 {
            let linear = settings.auto_preamp_linear();
            self.preamp.set_property("volume", linear);
            self.applied_preamp_db.set(target_preamp_db);
        }

        let mut applied = self.applied_gains.borrow_mut();

        if let Some(proxy) = self.equalizer.dynamic_cast_ref::<gst::ChildProxy>() {
            for idx in 0..EQ_BAND_COUNT {
                let target = if settings.enabled {
                    EqualizerSettings::clamp_gain(settings.gains[idx])
                } else {
                    0.0
                };

                if (applied[idx] - target).abs() > 1e-6 {
                    if let Some(band) = proxy.child_by_index(idx as u32) {
                        band.set_property("gain", target);
                        applied[idx] = target;
                    }
                }
            }
        }

        if let Some(ref lim) = self.limiter {
            lim.set_property("enabled", settings.enabled);
        }
    }
}

impl GstBackend {
    pub fn new(sender: Sender<PlaybackAction>) -> Self {
        let gst_player = gst_play::Play::default();

        gst_player.set_video_track_enabled(false);

        let mut config = gst_player.config();
        config.set_position_update_interval(250);
        gst_player.set_config(config).unwrap();

        let equalizer = match GstEqualizer::new() {
            Ok(eq) => {
                gst_player
                    .pipeline()
                    .set_property("audio-filter", &eq.filter_bin);
                Some(eq)
            }
            Err(err) => {
                warn!("Unable to initialize 9-band equalizer: {err}");
                None
            }
        };

        let res = Self {
            sender,
            gst_player,
            equalizer,
        };

        res.setup_signals();

        res
    }

    fn setup_signals(&self) {
        let bus = self.gst_player.message_bus();
        bus.set_sync_handler(clone!(
            #[strong(rename_to = sender)]
            self.sender,
            move |_bus, msg| {
                let Ok(play_msg) = gst_play::PlayMessage::parse(&msg) else {
                    return gst::BusSyncReply::Drop;
                };

                match play_msg {
                    gst_play::PlayMessage::Error(message) => {
                        error!("GStreamer error: {}", message.error());
                    }
                    gst_play::PlayMessage::Warning(message) => {
                        warn!("GStreamer warning: {}", message.error());
                    }
                    gst_play::PlayMessage::EndOfStream(_) => {
                        if let Err(e) = sender.send_blocking(PlaybackAction::PlayNext) {
                            error!("Failed to send PlayNext: {e}");
                        }
                    }
                    gst_play::PlayMessage::PositionUpdated(message) => {
                        if let Some(position) = message.position() {
                            send_update_position(&sender, position, false);
                        }
                    }
                    gst_play::PlayMessage::SeekDone(message) => {
                        if let Some(position) = message.position() {
                            send_update_position(&sender, position, true);
                        }
                    }
                    gst_play::PlayMessage::VolumeChanged(message) => {
                        let volume = gst_audio::StreamVolume::convert_volume(
                            gst_audio::StreamVolumeFormat::Linear,
                            gst_audio::StreamVolumeFormat::Cubic,
                            message.volume(),
                        );
                        if let Err(e) = sender.send_blocking(PlaybackAction::VolumeChanged(volume))
                        {
                            error!("Failed to send VolumeChanged({volume}): {e}");
                        }
                    }
                    _ => {}
                }

                gst::BusSyncReply::Drop
            }
        ));
    }

    pub fn set_song_uri(&self, uri: Option<&str>) {
        self.gst_player.set_uri(uri);
    }

    pub fn seek(&self, position: u64, duration: u64, offset: u64, direction: SeekDirection) {
        let offset = gst::ClockTime::from_seconds(offset);
        let position = gst::ClockTime::from_seconds(position);
        let duration = gst::ClockTime::from_seconds(duration);

        let destination = match direction {
            SeekDirection::Backwards if position >= offset => position.checked_sub(offset),
            SeekDirection::Backwards if position < offset => Some(gst::ClockTime::from_seconds(0)),
            SeekDirection::Forward if !duration.is_zero() && position + offset <= duration => {
                position.checked_add(offset)
            }
            SeekDirection::Forward if !duration.is_zero() && position + offset > duration => {
                Some(duration)
            }
            _ => None,
        };

        if let Some(destination) = destination {
            self.gst_player.seek(destination);
        }
    }

    pub fn seek_position(&self, position: u64) {
        self.gst_player.seek(gst::ClockTime::from_seconds(position));
    }

    pub fn seek_start(&self) {
        self.gst_player.seek(gst::ClockTime::from_seconds(0));
    }

    pub fn play(&self) {
        self.gst_player.play();
    }

    pub fn pause(&self) {
        self.gst_player.pause();
    }

    pub fn stop(&self) {
        self.gst_player.stop();
    }

    pub fn set_volume(&self, volume: f64) {
        let linear_volume = gst_audio::StreamVolume::convert_volume(
            gst_audio::StreamVolumeFormat::Cubic,
            gst_audio::StreamVolumeFormat::Linear,
            volume,
        );
        debug!("Setting volume to: {}", &linear_volume);
        self.gst_player.set_volume(linear_volume);
    }

    pub fn set_equalizer(&self, settings: &EqualizerSettings) {
        if let Some(ref eq) = self.equalizer {
            eq.apply(settings);
        }
    }

    pub fn equalizer_available(&self) -> bool {
        self.equalizer.is_some()
    }
}
