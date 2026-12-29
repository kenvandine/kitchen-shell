//! Timers: a countdown on the rail for each, and a card in the middle of the
//! screen when one goes off. The `voice` service keeps the time and makes
//! the noise.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;
use kitchen_config::voice_ipc::{monotonic_ms, Timer};

pub struct TimerPanel {
    pub rail: gtk::Box,
    pub card: gtk::Box,
    name: gtk::Label,
    time: gtk::Label,
    stop: gtk::Button,
    keep: gtk::Button,
    /// Each timer with its countdown on the rail.
    timers: RefCell<Vec<(Timer, gtk::Label)>>,
    /// The timer on the card because it was tapped.
    opened: Cell<Option<u32>>,
}

impl TimerPanel {
    pub fn new() -> Rc<Self> {
        let rail = gtk::Box::new(gtk::Orientation::Vertical, 8);

        let name = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .max_width_chars(24)
            .css_classes(["title-1"])
            .build();
        let time = gtk::Label::builder().css_classes(["timer-time"]).build();
        let stop = gtk::Button::builder().css_classes(["pill"]).build();
        let keep = gtk::Button::builder()
            .label("Keep it")
            .css_classes(["pill"])
            .build();
        let buttons = gtk::Box::builder()
            .spacing(18)
            .halign(gtk::Align::Center)
            .build();
        buttons.append(&keep);
        buttons.append(&stop);
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .visible(false)
            .css_classes(["timer-card"])
            .build();
        card.append(&name);
        card.append(&time);
        card.append(&buttons);

        let panel = Rc::new(TimerPanel {
            rail,
            card,
            name,
            time,
            stop,
            keep,
            timers: RefCell::new(Vec::new()),
            opened: Cell::new(None),
        });
        panel.keep.connect_clicked(glib::clone!(
            #[weak]
            panel,
            move |_| {
                panel.opened.set(None);
                panel.update();
            }
        ));
        // Four times a second, so that no second visibly takes two.
        glib::timeout_add_local(
            std::time::Duration::from_millis(250),
            glib::clone!(
                #[weak]
                panel,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    panel.update();
                    glib::ControlFlow::Continue
                }
            ),
        );
        panel
    }

    /// `stop` is called with the id of a timer to cancel or silence.
    pub fn connect_stop(self: &Rc<Self>, stop: impl Fn(u32) + 'static) {
        self.stop.connect_clicked(glib::clone!(
            #[weak(rename_to = panel)]
            self,
            move |_| {
                let shown = panel.on_card().map(|t| t.id);
                panel.opened.set(None);
                if let Some(id) = shown {
                    stop(id);
                }
            }
        ));
    }

    pub fn show(self: &Rc<Self>, timers: Vec<Timer>) {
        while let Some(child) = self.rail.first_child() {
            self.rail.remove(&child);
        }
        let timers = timers.into_iter().map(|timer| {
            let countdown = gtk::Label::builder().css_classes(["countdown"]).build();
            // "Pasta" is enough of "Pasta timer" next to a countdown.
            let short = timer.name.strip_suffix(" timer").unwrap_or(&timer.name);
            let label = gtk::Label::builder()
                .label(short)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(12)
                .css_classes(["button-label"])
                .build();
            let content = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .valign(gtk::Align::Center)
                .build();
            content.append(&countdown);
            content.append(&label);
            let button = gtk::Button::builder()
                .child(&content)
                .css_classes(["flat", "timer-button"])
                .build();
            let id = timer.id;
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = panel)]
                self,
                move |_| {
                    panel.opened.set(Some(id));
                    panel.update();
                }
            ));
            self.rail.append(&button);
            (timer, countdown)
        });
        let timers = timers.collect();
        *self.timers.borrow_mut() = timers;
        self.update();
    }

    /// The card is for a ringing timer first, then for one that was tapped.
    fn on_card(&self) -> Option<Timer> {
        let timers = self.timers.borrow();
        let mut timers = timers.iter().map(|(timer, _)| timer);
        timers
            .clone()
            .find(|t| t.ringing)
            .or_else(|| timers.find(|t| Some(t.id) == self.opened.get()))
            .cloned()
    }

    fn update(&self) {
        for (timer, countdown) in self.timers.borrow().iter() {
            countdown.set_text(&time_left(timer));
        }
        let timer = self.on_card();
        self.card.set_visible(timer.is_some());
        if let Some(timer) = timer {
            self.name.set_text(&timer.name);
            self.time.set_text(&match timer.ringing {
                true => "Done".to_string(),
                false => time_left(&timer),
            });
            self.keep.set_visible(!timer.ringing);
            self.stop.set_label(match timer.ringing {
                true => "Stop",
                false => "Cancel timer",
            });
            if timer.ringing {
                self.stop.add_css_class("suggested-action");
            } else {
                self.stop.remove_css_class("suggested-action");
            }
        }
    }
}

/// "4:32", or "1:04:32" from an hour up.
fn time_left(timer: &Timer) -> String {
    let s = timer.ends_at.saturating_sub(monotonic_ms()).div_ceil(1000);
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}
