//! How loud the voice service is: a button on the rail, and a card with a
//! slider. Part of the one window, like the timers: Frame would make a
//! dialog fullscreen.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;
use kitchen_config::voice_ipc::VOLUMES;

/// The card goes away when it's left alone for this long.
const LINGER: Duration = Duration::from_secs(5);

/// Dragging passes through many volumes; only the one it rests on counts,
/// since the service sounds a chime for each.
const SETTLE: Duration = Duration::from_millis(200);

const STEP: f64 = 10.0;

pub struct VolumePanel {
    pub button: gtk::Button,
    pub card: gtk::Box,
    slider: gtk::Scale,
    percent: gtk::Label,
    /// The slider is following the service, not a finger.
    following: Cell<bool>,
    settle: RefCell<Option<glib::SourceId>>,
    hide: RefCell<Option<glib::SourceId>>,
}

impl VolumePanel {
    pub fn new() -> Rc<Self> {
        let button = crate::ui::rail_button("audio-volume-high-symbolic", "Volume");
        button.set_visible(false);

        let (low, high) = (f64::from(*VOLUMES.start()), f64::from(*VOLUMES.end()));
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, low, high, 1.0);
        slider.set_hexpand(true);
        slider.set_draw_value(false);
        let quieter = step_button("audio-volume-low-symbolic", "Quieter");
        let louder = step_button("audio-volume-high-symbolic", "Louder");
        let percent = gtk::Label::builder()
            .css_classes(["volume-percent"])
            .width_chars(5)
            .build();
        let card = gtk::Box::builder()
            .spacing(18)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .visible(false)
            .css_classes(["volume-card"])
            .build();
        card.append(&quieter);
        card.append(&slider);
        card.append(&louder);
        card.append(&percent);

        let panel = Rc::new(VolumePanel {
            button,
            card,
            slider,
            percent,
            following: Cell::new(false),
            settle: RefCell::new(None),
            hide: RefCell::new(None),
        });
        panel.button.connect_clicked(glib::clone!(
            #[weak]
            panel,
            move |_| match panel.card.is_visible() {
                true => panel.close(),
                false => {
                    panel.card.set_visible(true);
                    panel.stay_open();
                }
            }
        ));
        for (button, step) in [(quieter, -STEP), (louder, STEP)] {
            button.connect_clicked(glib::clone!(
                #[weak]
                panel,
                move |_| {
                    panel.slider.set_value(panel.slider.value() + step);
                    panel.stay_open();
                }
            ));
        }
        panel
    }

    /// `change` is called with each new volume that's chosen.
    pub fn connect_change(self: &Rc<Self>, change: impl Fn(u8) + 'static) {
        let change = Rc::new(change);
        self.slider.connect_value_changed(glib::clone!(
            #[weak(rename_to = panel)]
            self,
            move |slider| {
                let volume = slider.value().round() as u8;
                panel.percent.set_text(&format!("{volume}%"));
                if panel.following.get() {
                    return;
                }
                panel.stay_open();
                let change = change.clone();
                let settle = glib::timeout_add_local_once(
                    SETTLE,
                    glib::clone!(
                        #[weak]
                        panel,
                        move || {
                            panel.settle.take();
                            change(volume);
                        }
                    ),
                );
                if let Some(earlier) = panel.settle.replace(Some(settle)) {
                    earlier.remove();
                }
            }
        ));
    }

    /// The volume according to the service.
    pub fn show(&self, volume: u8) {
        // It's about to hear of a newer one.
        if self.settle.borrow().is_some() {
            return;
        }
        self.following.set(true);
        self.slider.set_value(f64::from(volume));
        self.following.set(false);
    }

    pub fn close(&self) {
        self.card.set_visible(false);
        if let Some(hide) = self.hide.take() {
            hide.remove();
        }
    }

    fn stay_open(self: &Rc<Self>) {
        let hide = glib::timeout_add_local_once(
            LINGER,
            glib::clone!(
                #[weak(rename_to = panel)]
                self,
                move || {
                    panel.hide.take();
                    panel.card.set_visible(false);
                }
            ),
        );
        if let Some(earlier) = self.hide.replace(Some(hide)) {
            earlier.remove();
        }
    }
}

fn step_button(icon: &str, label: &str) -> gtk::Button {
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(36);
    let button = gtk::Button::builder()
        .child(&image)
        .css_classes(["circular", "flat"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}
