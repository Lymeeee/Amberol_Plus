// SPDX-FileCopyrightText: 2026  Amberol Plus contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::rc::Rc;

use gst::prelude::*;
use gtk::glib;
use log::{debug, warn};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioOutputDevice {
    pub id: String,
    pub name: String,
    pub icon_name: String,
}

impl AudioOutputDevice {
    pub fn icon_for_device(raw_icon: Option<&str>) -> String {
        if let Some(icon) = raw_icon {
            let lower = icon.to_ascii_lowercase();
            if lower.contains("headset") {
                return "audio-headset-symbolic".to_string();
            }
            if lower.contains("headphone") {
                return "audio-headphones-symbolic".to_string();
            }
        }
        "audio-speakers-symbolic".to_string()
    }
}

pub struct AudioDeviceMonitor {
    monitor: gst::DeviceMonitor,
    _bus_watch: Option<gst::bus::BusWatchGuard>,
    current: Rc<RefCell<Option<AudioOutputDevice>>>,
}

impl Drop for AudioDeviceMonitor {
    fn drop(&mut self) {
        self.monitor.stop();
    }
}

fn query_default_sink(monitor: &gst::DeviceMonitor) -> Option<AudioOutputDevice> {
    let mut fallback: Option<AudioOutputDevice> = None;

    for device in monitor.devices() {
        if !device.device_class().starts_with("Audio/Sink") {
            continue;
        }

        let props = device.properties();
        let is_default = props
            .as_ref()
            .and_then(|s| s.get::<bool>("is-default").ok())
            .unwrap_or(false);

        let display_name = device.display_name().to_string();
        let id = props
            .as_ref()
            .and_then(|s| {
                s.get::<&str>("node.name")
                    .ok()
                    .or_else(|| s.get::<&str>("device.name").ok())
                    .map(str::to_string)
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| display_name.clone());

        let raw_icon = props.as_ref().and_then(|s| {
            s.get::<&str>("device.icon-name")
                .ok()
                .or_else(|| s.get::<&str>("device.icon_name").ok())
                .map(str::to_string)
        });

        let info = AudioOutputDevice {
            id,
            name: display_name,
            icon_name: AudioOutputDevice::icon_for_device(raw_icon.as_deref()),
        };

        if is_default {
            return Some(info);
        }

        if fallback.is_none() {
            fallback = Some(info);
        }
    }

    fallback
}

impl AudioDeviceMonitor {
    pub fn new<F>(on_change: F) -> Self
    where
        F: Fn(Option<AudioOutputDevice>) + 'static,
    {
        let monitor = gst::DeviceMonitor::new();
        monitor.add_filter(Some("Audio/Sink"), None);

        let current: Rc<RefCell<Option<AudioOutputDevice>>> = Rc::new(RefCell::new(None));
        let on_change: Rc<dyn Fn(Option<AudioOutputDevice>)> = Rc::new(on_change);

        let bus_watch = if let Err(err) = monitor.start() {
            warn!("Unable to start GStreamer audio device monitor: {err}");
            None
        } else {
            let initial = query_default_sink(&monitor);
            debug!("Initial audio output device: {:?}", &initial);
            current.replace(initial);

            let bus = monitor.bus();
            let monitor_weak = monitor.downgrade();
            let current_ref = Rc::clone(&current);
            let callback_ref = Rc::clone(&on_change);

            bus.add_watch_local(move |_, msg| {
                use gst::MessageView;

                match msg.view() {
                    MessageView::DeviceAdded(..)
                    | MessageView::DeviceRemoved(..)
                    | MessageView::DeviceChanged(..) => {
                        if let Some(mon) = monitor_weak.upgrade() {
                            let next = query_default_sink(&mon);
                            let changed = *current_ref.borrow() != next;
                            if changed {
                                debug!("Audio output device changed: {:?}", &next);
                                current_ref.replace(next.clone());
                                callback_ref(next);
                            }
                        }
                    }
                    _ => {}
                }

                glib::ControlFlow::Continue
            })
            .ok()
        };

        Self {
            monitor,
            _bus_watch: bus_watch,
            current,
        }
    }

    pub fn current_device(&self) -> Option<AudioOutputDevice> {
        self.current.borrow().clone()
    }

    pub fn refresh(&self) -> Option<AudioOutputDevice> {
        let next = query_default_sink(&self.monitor);
        self.current.replace(next.clone());
        next
    }
}
