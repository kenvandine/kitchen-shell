//! What voice control looks like: a microphone button on the rail, and a
//! banner showing what was heard and the reply. The `voice` service does the
//! work; see [`kitchen_config::voice_ipc`] for how it's connected.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;
use gtk::prelude::*;
use gtk4 as gtk;
use kitchen_config::voice_ipc::{self, Message, State, Status};

use crate::timers::TimerPanel;
use crate::volume::VolumePanel;

/// The service might still be starting, or restarting with new settings.
const RECONNECT: Duration = Duration::from_secs(3);

/// How long a reply stays up once it's been spoken.
const LINGER: Duration = Duration::from_secs(4);

pub struct VoicePanel {
    pub button: gtk::Button,
    pub banner: gtk::Revealer,
    pub timers: Rc<TimerPanel>,
    pub volume: Rc<VolumePanel>,
    icon: gtk::Image,
    label: gtk::Label,
    /// The task following the service, while voice control is enabled.
    follower: RefCell<Option<glib::JoinHandle<()>>>,
    state: Cell<State>,
    connection: RefCell<Option<gio::SocketConnection>>,
    /// Counts status changes, so a delayed hide can tell it's out of date.
    changes: Rc<Cell<u32>>,
}

impl VoicePanel {
    pub fn new() -> Rc<Self> {
        let button = crate::ui::rail_button("audio-input-microphone-symbolic", "Speak");
        button.add_css_class("voice-button");
        button.set_visible(false);

        let icon = gtk::Image::from_icon_name("audio-input-microphone-symbolic");
        icon.set_pixel_size(40);
        let label = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .max_width_chars(48)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 20);
        content.add_css_class("voice-banner");
        content.append(&icon);
        content.append(&label);
        let banner = gtk::Revealer::builder()
            .child(&content)
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            // Never in the way of a tap on the page underneath.
            .can_target(false)
            .build();

        let panel = Rc::new(VoicePanel {
            button,
            banner,
            timers: TimerPanel::new(),
            volume: VolumePanel::new(),
            icon,
            label,
            follower: RefCell::new(None),
            state: Cell::new(State::Unavailable),
            connection: RefCell::new(None),
            changes: Rc::new(Cell::new(0)),
        });
        panel.timers.connect_stop(glib::clone!(
            #[weak]
            panel,
            move |id| panel.send(&format!("{} {id}", voice_ipc::STOP_TIMER))
        ));
        panel.volume.connect_change(glib::clone!(
            #[weak]
            panel,
            move |volume| panel.send(&format!("{} {volume}", voice_ipc::VOLUME))
        ));
        panel.button.connect_clicked(glib::clone!(
            #[weak]
            panel,
            move |_| panel.tapped()
        ));
        panel
    }

    /// Follows the `voice.enabled` option.
    pub fn set_enabled(self: &Rc<Self>, enabled: bool) {
        if self.follower.borrow().is_some() == enabled {
            return;
        }
        self.button.set_visible(enabled);
        self.volume.button.set_visible(enabled);
        if enabled {
            let follower = glib::spawn_future_local(glib::clone!(
                #[strong(rename_to = panel)]
                self,
                async move { panel.follow().await }
            ));
            *self.follower.borrow_mut() = Some(follower);
        } else {
            if let Some(follower) = self.follower.take() {
                follower.abort();
            }
            self.connection.take();
            self.banner.set_reveal_child(false);
            self.timers.show(vec![]);
            self.volume.close();
        }
    }

    /// Show the service's status, reconnecting whenever it goes away.
    async fn follow(&self) {
        loop {
            // Failing is normal while the service is starting.
            let _ = self.read_statuses().await;
            self.connection.take();
            self.show(&Status::new(State::Unavailable, ""));
            glib::timeout_future(RECONNECT).await;
        }
    }

    async fn read_statuses(&self) -> Result<(), glib::Error> {
        let address = gio::UnixSocketAddress::new(&voice_ipc::socket_path());
        let connection = gio::SocketClient::new().connect_future(&address).await?;
        let lines = gio::DataInputStream::new(&connection.input_stream());
        *self.connection.borrow_mut() = Some(connection);
        while let Some(line) = lines.read_line_utf8_future(glib::Priority::DEFAULT).await? {
            match serde_json::from_str(&line) {
                Ok(Message::Status(status)) => self.show(&status),
                Ok(Message::Timers(timers)) => self.timers.show(timers),
                Ok(Message::Volume(volume)) => self.volume.show(volume),
                Err(e) => eprintln!("kitchen-shell: voice: {e}"),
            }
        }
        Ok(())
    }

    fn tapped(&self) {
        self.send(match self.state.get() {
            State::Listening => voice_ipc::CANCEL,
            _ => voice_ipc::LISTEN,
        });
    }

    fn send(&self, line: &str) {
        if let Some(connection) = &*self.connection.borrow() {
            // A line this short always fits in the socket's buffer.
            if let Err(e) = connection
                .output_stream()
                .write_all(format!("{line}\n").as_bytes(), gio::Cancellable::NONE)
            {
                eprintln!("kitchen-shell: voice: {e}");
            }
        }
    }

    fn show(&self, status: &Status) {
        let change = self.changes.get().wrapping_add(1);
        self.changes.set(change);
        let before = self.state.replace(status.state);

        self.button
            .set_sensitive(status.state != State::Unavailable);
        self.button.set_tooltip_text(match status.state {
            State::Unavailable if !status.text.is_empty() => Some(&status.text),
            _ => None,
        });
        // Without a service there's nobody to tell. Without a microphone
        // there still is.
        let connected = self.connection.borrow().is_some();
        self.volume.button.set_sensitive(connected);
        let listening = status.state == State::Listening;
        for widget in [
            self.button.upcast_ref::<gtk::Widget>(),
            self.icon.upcast_ref(),
        ] {
            if listening {
                widget.add_css_class("listening");
            } else {
                widget.remove_css_class("listening");
            }
        }

        let text = match status.state {
            State::Listening if status.text.is_empty() => "Listening…".to_string(),
            State::Listening | State::Replying => status.text.clone(),
            State::Thinking => format!("“{}”", status.text),
            State::Idle | State::Unavailable => {
                if before == State::Replying {
                    // Leave the reply up long enough to read.
                    let banner = self.banner.clone();
                    let changes = self.changes.clone();
                    glib::timeout_add_local_once(LINGER, move || {
                        if changes.get() == change {
                            banner.set_reveal_child(false);
                        }
                    });
                } else {
                    self.banner.set_reveal_child(false);
                }
                return;
            }
        };
        self.label.set_text(&text);
        self.banner.set_reveal_child(true);
    }
}
