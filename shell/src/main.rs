//! kitchen-shell - a touch-first launcher for homelab web UIs.
//!
//! Runs as a Wayland client of Ubuntu Frame (Mir) on the kitchen counter
//! appliance. The layout is deliberately simple, in the spirit of
//! gamepad-shell's launcher: a home screen with a big clock and one large
//! tile per site, and a slim rail down the left edge that is always on
//! screen so any site, or home, is one tap away.
//!
//! Every site gets its own long-lived WebKit view, created up front and
//! kept alive in a stack, so switching between Home Assistant and the
//! recipe book is instant and neither loses its place or its login. All
//! views share one persistent network session (cookies, local storage),
//! so logins survive reboots.
//!
//! Sites and options come only from snap config (see the kitchen-config
//! crate); the configure hook writes `$SNAP_DATA/config.json`, which is
//! watched here and applied live, no restart needed.

mod timers;
mod ui;
mod voice;
mod volume;

use gtk::prelude::*;
use gtk4 as gtk;
use libadwaita as adw;

const APP_ID: &str = "io.github.kenvandine.KitchenShell";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        // NON_UNIQUE: no D-Bus name to own. As a Core daemon there is no
        // session bus to speak of, and under strict confinement owning a
        // well-known name needs its own dbus slot (gamepad-shell learned
        // that the hard way). systemd already guarantees one instance.
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    app.connect_startup(|_| ui::load_css());
    app.connect_activate(|app| ui::Shell::build_window(app).present());

    app.run_with_args::<&str>(&[])
}
