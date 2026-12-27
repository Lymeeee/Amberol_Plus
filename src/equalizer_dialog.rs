// SPDX-FileCopyrightText: 2026  Amberol Plus contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};

use adw::prelude::{ActionRowExt, ComboRowExt};
use adw::subclass::prelude::*;
use glib::clone;
use gtk::{glib, prelude::*, CompositeTemplate};

use crate::{
    audio::{
        AudioOutputDevice, EqualizerSettings, EQ_BAND_COUNT, EQ_BAND_LABELS, EQ_MAX_GAIN_DB,
        EQ_MIN_GAIN_DB, EQ_PRESETS,
    },
    i18n::{i18n, i18n_f},
};

fn format_gain(gain: f64) -> String {
    let rounded = (gain * 10.0).round() / 10.0;
    if rounded.abs() < 0.05 {
        "0.0".to_string()
    } else if rounded > 0.0 {
        format!("+{:.1}", rounded)
    } else {
        format!("\u{2212}{:.1}", rounded.abs())
    }
}

fn preset_display_name(id: &str) -> String {
    match id {
        "flat" => i18n("Flat"),
        "bass-boost" => i18n("Bass Boost"),
        "treble-boost" => i18n("Treble Boost"),
        "vocal" => i18n("Vocal"),
        "pop" => i18n("Pop"),
        "rock" => i18n("Rock"),
        "jazz" => i18n("Jazz"),
        "classical" => i18n("Classical"),
        "electronic" => i18n("Electronic"),
        "acoustic" => i18n("Acoustic"),
        _ => id.to_string(),
    }
}

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/bassi/Amberol/equalizer-dialog.ui")]
    pub struct EqualizerDialog {
        #[template_child]
        pub enable_switch: TemplateChild<gtk::Switch>,
        #[template_child]
        pub reset_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub device_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub device_icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub preset_row: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub bands_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub preamp_label: TemplateChild<gtk::Label>,

        pub scales: RefCell<Vec<gtk::Scale>>,
        pub value_labels: RefCell<Vec<gtk::Label>>,
        pub settings: RefCell<EqualizerSettings>,
        pub on_change: RefCell<Option<Box<dyn Fn(EqualizerSettings)>>>,
        pub updating_ui: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EqualizerDialog {
        const NAME: &'static str = "AmberolEqualizerDialog";
        type Type = super::EqualizerDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            Self::bind_template(klass);
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for EqualizerDialog {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup_ui();
        }
    }

    impl WidgetImpl for EqualizerDialog {}
    impl AdwDialogImpl for EqualizerDialog {}
}

glib::wrapper! {
    pub struct EqualizerDialog(ObjectSubclass<imp::EqualizerDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl EqualizerDialog {
    pub fn new<F>(
        device: Option<&AudioOutputDevice>,
        initial: &EqualizerSettings,
        on_change: F,
    ) -> Self
    where
        F: Fn(EqualizerSettings) + 'static,
    {
        let dialog: Self = glib::Object::new();
        dialog.imp().on_change.replace(Some(Box::new(on_change)));
        dialog.update_state(device, initial);
        dialog
    }

    pub fn update_state(&self, device: Option<&AudioOutputDevice>, settings: &EqualizerSettings) {
        self.update_device_row(device);
        self.load_settings(settings);
    }

    fn update_device_row(&self, device: Option<&AudioOutputDevice>) {
        let imp = self.imp();
        if let Some(dev) = device {
            imp.device_row.set_subtitle(&dev.name);
            imp.device_icon.set_icon_name(Some(&dev.icon_name));
        } else {
            imp.device_row.set_subtitle(&i18n("Default Output"));
            imp.device_icon
                .set_icon_name(Some("audio-speakers-symbolic"));
        }
    }

    fn setup_ui(&self) {
        let imp = self.imp();

        let mut names = Vec::with_capacity(EQ_PRESETS.len() + 1);
        names.push(i18n("Custom"));
        for preset in EQ_PRESETS {
            names.push(preset_display_name(preset.id));
        }
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let model = gtk::StringList::new(&name_refs);
        imp.preset_row.set_model(Some(&model));

        let mut scales = Vec::with_capacity(EQ_BAND_COUNT);
        let mut value_labels = Vec::with_capacity(EQ_BAND_COUNT);

        for (idx, &band_label) in EQ_BAND_LABELS.iter().enumerate() {
            let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
            column.set_halign(gtk::Align::Fill);
            column.set_vexpand(true);

            let value_label = gtk::Label::new(Some("0.0"));
            value_label.set_width_chars(5);
            value_label.set_xalign(0.5);
            value_label.add_css_class("caption");
            value_label.add_css_class("numeric");
            value_label.add_css_class("dim-label");

            let adj = gtk::Adjustment::new(0.0, EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB, 0.5, 1.0, 0.0);
            let scale = gtk::Scale::new(gtk::Orientation::Vertical, Some(&adj));
            scale.set_inverted(true);
            scale.set_draw_value(false);
            scale.set_vexpand(true);
            scale.set_round_digits(1);
            scale.set_size_request(-1, 170);
            scale.add_mark(0.0, gtk::PositionType::Right, None);
            scale.add_css_class("eq-scale");
            scale.set_tooltip_text(Some(&format!("{band_label} Hz")));

            let click = gtk::GestureClick::new();
            click.connect_pressed(clone!(
                #[weak]
                scale,
                move |_, n_press, _, _| {
                    if n_press == 2 {
                        scale.set_value(0.0);
                    }
                }
            ));
            scale.add_controller(click);

            scale.connect_value_changed(clone!(
                #[weak(rename_to = this)]
                self,
                move |scale| {
                    this.on_band_changed(idx, scale.value());
                }
            ));

            let freq_label = gtk::Label::new(Some(band_label));
            freq_label.set_xalign(0.5);
            freq_label.add_css_class("caption");
            freq_label.add_css_class("numeric");
            freq_label.add_css_class("eq-freq-label");

            column.append(&value_label);
            column.append(&scale);
            column.append(&freq_label);
            imp.bands_box.append(&column);

            scales.push(scale);
            value_labels.push(value_label);
        }

        imp.scales.replace(scales);
        imp.value_labels.replace(value_labels);

        imp.enable_switch.connect_active_notify(clone!(
            #[weak(rename_to = this)]
            self,
            move |switch| {
                if this.imp().updating_ui.get() {
                    return;
                }
                let active = switch.is_active();
                this.imp().settings.borrow_mut().enabled = active;
                this.update_sensitivity(active);
                this.update_preamp_label();
                this.emit_change();
            }
        ));

        imp.preset_row.connect_selected_notify(clone!(
            #[weak(rename_to = this)]
            self,
            move |row| {
                if this.imp().updating_ui.get() {
                    return;
                }
                let selected = row.selected() as usize;
                if let Some(preset) = selected.checked_sub(1).and_then(|i| EQ_PRESETS.get(i)) {
                    this.apply_gains(preset.gains);
                }
            }
        ));

        imp.reset_button.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                this.apply_gains([0.0; EQ_BAND_COUNT]);
            }
        ));
    }

    fn load_settings(&self, settings: &EqualizerSettings) {
        let imp = self.imp();
        imp.updating_ui.set(true);

        imp.settings.replace(settings.clone());
        imp.enable_switch.set_active(settings.enabled);
        self.update_sensitivity(settings.enabled);

        let scales = imp.scales.borrow();
        let labels = imp.value_labels.borrow();
        for idx in 0..EQ_BAND_COUNT {
            let gain = EqualizerSettings::clamp_gain(settings.gains[idx]);
            if let Some(scale) = scales.get(idx) {
                scale.set_value(gain);
            }
            if let Some(label) = labels.get(idx) {
                label.set_label(&format_gain(gain));
            }
        }

        let preset_selected = settings
            .matching_preset_index()
            .map(|idx| (idx + 1) as u32)
            .unwrap_or(0);
        imp.preset_row.set_selected(preset_selected);
        self.update_preamp_label();

        imp.updating_ui.set(false);
    }

    fn apply_gains(&self, gains: [f64; EQ_BAND_COUNT]) {
        let imp = self.imp();
        imp.updating_ui.set(true);

        {
            let mut settings = imp.settings.borrow_mut();
            settings.gains = gains;
        }

        let scales = imp.scales.borrow();
        let labels = imp.value_labels.borrow();
        for idx in 0..EQ_BAND_COUNT {
            let gain = EqualizerSettings::clamp_gain(gains[idx]);
            if let Some(scale) = scales.get(idx) {
                scale.set_value(gain);
            }
            if let Some(label) = labels.get(idx) {
                label.set_label(&format_gain(gain));
            }
        }

        let preset_selected = imp
            .settings
            .borrow()
            .matching_preset_index()
            .map(|idx| (idx + 1) as u32)
            .unwrap_or(0);
        imp.preset_row.set_selected(preset_selected);
        self.update_preamp_label();

        imp.updating_ui.set(false);
        self.emit_change();
    }

    fn on_band_changed(&self, idx: usize, value: f64) {
        let imp = self.imp();
        if imp.updating_ui.get() {
            return;
        }

        let gain = EqualizerSettings::clamp_gain((value * 10.0).round() / 10.0);
        if let Some(label) = imp.value_labels.borrow().get(idx) {
            label.set_label(&format_gain(gain));
        }

        let preset_selected = {
            let mut settings = imp.settings.borrow_mut();
            settings.gains[idx] = gain;
            settings
                .matching_preset_index()
                .map(|i| (i + 1) as u32)
                .unwrap_or(0)
        };

        imp.updating_ui.set(true);
        imp.preset_row.set_selected(preset_selected);
        imp.updating_ui.set(false);

        self.update_preamp_label();
        self.emit_change();
    }

    fn update_preamp_label(&self) {
        let imp = self.imp();
        let preamp_db = imp.settings.borrow().auto_preamp_db();
        let formatted = format_gain(preamp_db);
        imp.preamp_label
            .set_label(&i18n_f("Auto Preamp: {} dB", &[&formatted]));
    }

    fn update_sensitivity(&self, enabled: bool) {
        let imp = self.imp();
        imp.preset_row.set_sensitive(enabled);
        imp.bands_box.set_sensitive(enabled);
        imp.preamp_label.set_sensitive(enabled);
        imp.reset_button.set_sensitive(enabled);
    }

    fn emit_change(&self) {
        let settings = self.imp().settings.borrow().clone();
        if let Some(ref callback) = *self.imp().on_change.borrow() {
            callback(settings);
        }
    }
}
