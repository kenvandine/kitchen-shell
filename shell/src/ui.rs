//! Window, rail, home screen and per-site web views.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4 as gtk;
use kitchen_config::{ClockFormat, Config, Site, Theme};
use libadwaita as adw;
use webkit6::prelude::*;

use crate::voice::VoicePanel;

thread_local! {
    static SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

const STYLE: &str = include_str!("../style.css");

/// Rail icon size and home-tile icon size, in logical pixels. Sized for a
/// 10" 1080p panel viewed from arm's length: rail targets end up ~96px,
/// comfortably above the ~9mm minimum for a reliable fingertip tap.
const RAIL_ICON: i32 = 44;
const TILE_ICON: i32 = 96;

/// How long a site has to stay unreachable before we try it again by
/// ourselves - homelab services restart, and nobody wants to walk over and
/// tap Retry after the Home Assistant container comes back.
const AUTO_RETRY: Duration = Duration::from_secs(30);

pub fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(STYLE);
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().expect("a display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// Where the configure hook writes the normalized config. `KITCHEN_SHELL_CONFIG`
/// overrides it for running outside the snap.
fn config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("KITCHEN_SHELL_CONFIG") {
        return p.into();
    }
    match std::env::var_os("SNAP_DATA") {
        Some(d) => PathBuf::from(d).join("config.json"),
        None => PathBuf::from("config.json"),
    }
}

fn read_config() -> Config {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_else(|e| {
            // The hook validates before writing, so this only happens if
            // someone edits the file by hand.
            eprintln!("kitchen-shell: ignoring invalid {}: {e}", path.display());
            Config::default()
        }),
        Err(_) => Config::default(),
    }
}

/// One configured site: its web view (kept alive across switches) plus
/// the rail button and home tile that open it.
struct SitePage {
    site: Site,
    root: gtk::Overlay,
    web: webkit6::WebView,
    error_title: gtk::Label,
    rail_button: gtk::Button,
    rail_icon: gtk::Box,
    tile_icon: gtk::Box,
    tile: gtk::Button,
    failed: Rc<Cell<bool>>,
}

pub struct Shell {
    window: adw::ApplicationWindow,
    stack: gtk::Stack,
    rail_sites: gtk::Box,
    home_button: gtk::Button,
    back_button: gtk::Button,
    reload_button: gtk::Button,
    voice: Rc<VoicePanel>,
    tiles: gtk::FlowBox,
    empty: adw::StatusPage,
    home_content: gtk::Box,
    clock: gtk::Label,
    date: gtk::Label,
    session: webkit6::NetworkSession,
    settings: webkit6::Settings,
    pages: RefCell<Vec<SitePage>>,
    config: RefCell<Config>,
    current: RefCell<Option<String>>,
    last_input: Cell<Instant>,
    idle_handled: Cell<bool>,
    _monitor: RefCell<Option<gio::FileMonitor>>,
}

impl Shell {
    pub fn build_window(app: &adw::Application) -> adw::ApplicationWindow {
        let session = network_session();
        let settings = webkit6::Settings::new();
        settings.set_enable_developer_extras(false);
        settings.set_enable_smooth_scrolling(true);
        // Swipe right from a page's left edge to go back, like a phone.
        settings.set_enable_back_forward_navigation_gestures(true);
        settings.set_user_agent_with_application_details(
            Some("KitchenShell"),
            Some(env!("CARGO_PKG_VERSION")),
        );

        // --- rail ---------------------------------------------------------
        let rail = gtk::Box::new(gtk::Orientation::Vertical, 8);
        rail.add_css_class("rail");

        let home_button = rail_button("go-home-symbolic", "Home");
        rail.append(&home_button);
        rail.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let rail_sites = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let rail_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&rail_sites)
            .build();
        rail.append(&rail_scroll);

        let back_button = rail_button("go-previous-symbolic", "Back");
        let reload_button = rail_button("view-refresh-symbolic", "Reload");
        let voice = VoicePanel::new();
        rail.append(&voice.timers.rail);
        rail.append(&voice.button);
        rail.append(&voice.volume.button);
        rail.append(&back_button);
        rail.append(&reload_button);

        // --- home ---------------------------------------------------------
        let clock = gtk::Label::new(None);
        clock.add_css_class("clock");
        let date = gtk::Label::new(None);
        date.add_css_class("date");

        let tiles = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .column_spacing(24)
            .row_spacing(24)
            .min_children_per_line(2)
            .max_children_per_line(5)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Start)
            .build();

        let empty = adw::StatusPage::builder()
            .icon_name("applications-internet-symbolic")
            .title("No sites yet")
            .description(
                "Add one over SSH, for example:\n\n\
                 <tt>snap set kitchen-shell sites.ha.name=\"Home Assistant\" \\\n  \
                 sites.ha.url=http://homeassistant.local:8123</tt>",
            )
            .vexpand(true)
            .build();
        if let Some(label) = find_description_label(&empty) {
            label.set_use_markup(true);
        }

        let home_content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        home_content.append(&tiles);

        let home = gtk::Box::new(gtk::Orientation::Vertical, 0);
        home.add_css_class("home");
        home.append(&clock);
        home.append(&date);
        let home_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&home_content)
            .build();
        home.append(&home_scroll);
        home.append(&empty);

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(150)
            .hexpand(true)
            .vexpand(true)
            .build();
        stack.add_named(&home, Some("home"));

        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.append(&rail);
        body.append(&stack);

        // What voice control is up to floats over whatever is showing.
        let content = gtk::Overlay::new();
        content.set_child(Some(&body));
        content.add_overlay(&voice.banner);
        content.add_overlay(&voice.volume.card);
        content.add_overlay(&voice.timers.card);

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Kitchen")
            .default_width(1920)
            .default_height(1080)
            .content(&content)
            .build();
        // Frame makes every surface fullscreen anyway; asking explicitly also
        // gives the right result when run nested on a desktop for testing.
        if std::env::var_os("KITCHEN_SHELL_WINDOWED").is_none() {
            window.fullscreen();
        }

        let shell = Rc::new(Shell {
            window: window.clone(),
            stack,
            rail_sites,
            home_button,
            back_button,
            reload_button,
            voice,
            tiles,
            empty,
            home_content,
            clock,
            date,
            session,
            settings,
            pages: RefCell::new(Vec::new()),
            config: RefCell::new(Config::default()),
            current: RefCell::new(None),
            last_input: Cell::new(Instant::now()),
            idle_handled: Cell::new(false),
            _monitor: RefCell::new(None),
        });

        shell.wire_up();
        shell.apply_config(read_config());
        if let Some(id) = shell.config.borrow().default_site.clone() {
            shell.show_site(&id);
        } else {
            shell.show_home();
        }

        // Closures only hold weak refs; this keeps the shell alive for the
        // life of the process (there is exactly one).
        SHELL.with(|cell| *cell.borrow_mut() = Some(shell));
        window
    }

    fn wire_up(self: &Rc<Self>) {
        let s = Rc::downgrade(self);
        self.home_button.connect_clicked(move |_| {
            if let Some(s) = s.upgrade() {
                s.show_home();
            }
        });
        let s = Rc::downgrade(self);
        self.back_button.connect_clicked(move |_| {
            if let Some(page) = s.upgrade().and_then(|s| s.current_web()) {
                if page.can_go_back() {
                    page.go_back();
                }
            }
        });
        let s = Rc::downgrade(self);
        self.reload_button.connect_clicked(move |_| {
            if let Some(page) = s.upgrade().and_then(|s| s.current_web()) {
                page.reload();
            }
        });

        // Any touch, click or key resets the idle timer. Capture phase so
        // we see input headed into the web views too, without eating it.
        let input = gtk::EventControllerLegacy::new();
        input.set_propagation_phase(gtk::PropagationPhase::Capture);
        let s = Rc::downgrade(self);
        input.connect_event(move |_, event| {
            use gtk::gdk::EventType::*;
            if matches!(
                event.event_type(),
                ButtonPress | TouchBegin | KeyPress | Scroll | TouchpadSwipe | TouchpadPinch
            ) {
                if let Some(s) = s.upgrade() {
                    s.last_input.set(Instant::now());
                    s.idle_handled.set(false);
                }
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(input);

        // Clock, once a second (cheap; a label update).
        let s = Rc::downgrade(self);
        glib::timeout_add_seconds_local(1, move || match s.upgrade() {
            Some(s) => {
                s.tick();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });

        // Live config reload. The hook writes config.json.tmp then renames
        // it over config.json, so watch the directory for the rename.
        let path = config_path();
        let dir = gio::File::for_path(path.parent().unwrap_or(std::path::Path::new(".")));
        match dir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
            Ok(monitor) => {
                let s = Rc::downgrade(self);
                let name = path.file_name().map(|n| n.to_owned());
                let pending = Rc::new(Cell::new(false));
                monitor.connect_changed(move |_, file, other, _| {
                    let hit = |f: Option<&gio::File>| {
                        f.and_then(|f| f.basename()).map(|b| b.into_os_string()) == name
                    };
                    if !(hit(Some(file)) || hit(other)) || pending.replace(true) {
                        return;
                    }
                    // Coalesce the burst of events a write produces.
                    let s = s.clone();
                    let pending = pending.clone();
                    glib::timeout_add_local_once(Duration::from_millis(250), move || {
                        pending.set(false);
                        if let Some(s) = s.upgrade() {
                            s.apply_config(read_config());
                        }
                    });
                });
                *self._monitor.borrow_mut() = Some(monitor);
            }
            Err(e) => eprintln!("kitchen-shell: config changes need a restart: {e}"),
        }
    }

    fn tick(&self) {
        let now = glib::DateTime::now_local().expect("local time");
        let fmt = match self.config.borrow().clock_format {
            ClockFormat::H24 => "%H:%M",
            ClockFormat::H12 => "%l:%M %p",
        };
        if let Ok(t) = now.format(fmt) {
            self.clock.set_text(t.trim());
        }
        if let Ok(d) = now.format("%A, %B %-d") {
            self.date.set_text(&d.replace("  ", " "));
        }
        self.check_idle();
    }

    /// After `idle-timeout` minutes without a touch, go back to the default
    /// site (reset to its configured URL, e.g. the main HA dashboard) or to
    /// the home screen. Done once per idle period.
    fn check_idle(&self) {
        let minutes = self.config.borrow().idle_timeout;
        if minutes == 0 || self.idle_handled.get() {
            return;
        }
        if self.last_input.get().elapsed() < Duration::from_secs(u64::from(minutes) * 60) {
            return;
        }
        self.idle_handled.set(true);
        let target = self.config.borrow().default_site.clone();
        match target {
            Some(id) => {
                self.show_site(&id);
                if let Some(page) = self.pages.borrow().iter().find(|p| p.site.id == id) {
                    if page.web.uri().as_deref() != Some(page.site.url.as_str()) {
                        page.web.load_uri(&page.site.url);
                    }
                }
            }
            None => self.show_home(),
        }
    }

    fn current_web(&self) -> Option<webkit6::WebView> {
        let cur = self.current.borrow();
        let id = cur.as_deref()?;
        self.pages
            .borrow()
            .iter()
            .find(|p| p.site.id == id)
            .map(|p| p.web.clone())
    }

    fn show_home(&self) {
        *self.current.borrow_mut() = None;
        self.stack.set_visible_child_name("home");
        self.sync_rail();
    }

    fn show_site(&self, id: &str) {
        let pages = self.pages.borrow();
        let Some(page) = pages.iter().find(|p| p.site.id == id) else {
            drop(pages);
            return self.show_home();
        };
        let already = self.current.borrow().as_deref() == Some(id);
        if already {
            // Tapping the site you're already on takes it back to its start
            // page - the quickest way out of a deep link.
            page.web.load_uri(&page.site.url);
        }
        *self.current.borrow_mut() = Some(id.to_string());
        self.stack.set_visible_child(&page.root);
        drop(pages);
        self.sync_rail();
    }

    fn sync_rail(&self) {
        let cur = self.current.borrow().clone();
        set_active(&self.home_button, cur.is_none());
        for p in self.pages.borrow().iter() {
            set_active(&p.rail_button, cur.as_deref() == Some(p.site.id.as_str()));
        }
        self.back_button.set_sensitive(cur.is_some());
        self.reload_button.set_sensitive(cur.is_some());
    }

    /// Apply a (new) config. Pages whose site is unchanged keep their web
    /// view untouched, so an unrelated `snap set` never logs anyone out or
    /// reloads the dashboard someone is looking at.
    fn apply_config(self: &Rc<Self>, cfg: Config) {
        adw::StyleManager::default().set_color_scheme(match cfg.theme {
            Theme::Dark => adw::ColorScheme::ForceDark,
            Theme::Light => adw::ColorScheme::ForceLight,
            Theme::System => adw::ColorScheme::Default,
        });
        self.session
            .set_tls_errors_policy(if cfg.ignore_tls_errors {
                webkit6::TLSErrorsPolicy::Ignore
            } else {
                webkit6::TLSErrorsPolicy::Fail
            });

        let mut old: HashMap<String, SitePage> = self
            .pages
            .borrow_mut()
            .drain(..)
            .map(|p| (p.site.id.clone(), p))
            .collect();

        // Rebuild rail/tile order from scratch (cheap); reuse web views.
        while let Some(c) = self.rail_sites.first_child() {
            self.rail_sites.remove(&c);
        }
        self.tiles.remove_all();

        let mut pages = Vec::with_capacity(cfg.sites.len());
        for site in &cfg.sites {
            let page = match old.remove(&site.id) {
                Some(mut page) => {
                    let url_changed = page.site.url != site.url;
                    let icon_changed = page.site.icon != site.icon || page.site.name != site.name;
                    page.site = site.clone();
                    if url_changed {
                        page.web.load_uri(&site.url);
                    }
                    if icon_changed {
                        set_icon(&page.rail_icon, site, None, RAIL_ICON);
                        set_icon(
                            &page.tile_icon,
                            site,
                            page.web.favicon().as_ref(),
                            TILE_ICON,
                        );
                        set_button_label(&page.rail_button, &site.name);
                        set_button_label(&page.tile, &site.name);
                        page.error_title
                            .set_text(&format!("Can't reach {}", site.name));
                    }
                    page
                }
                None => self.new_page(site),
            };
            page.web.set_zoom_level(cfg.zoom_for(site));
            self.rail_sites.append(&page.rail_button);
            self.tiles.append(&page.tile);
            pages.push(page);
        }

        // Sites that were removed from config go away entirely.
        for (_, page) in old {
            self.stack.remove(&page.root);
        }

        self.voice.set_enabled(cfg.voice.enabled);

        let has_sites = !pages.is_empty();
        *self.pages.borrow_mut() = pages;
        *self.config.borrow_mut() = cfg;
        self.empty.set_visible(!has_sites);
        self.home_content.set_visible(has_sites);

        let cur = self.current.borrow().clone();
        match cur {
            Some(id) if self.pages.borrow().iter().any(|p| p.site.id == id) => self.sync_rail(),
            Some(_) => self.show_home(),
            None => self.sync_rail(),
        }
        self.tick();
    }

    fn new_page(self: &Rc<Self>, site: &Site) -> SitePage {
        let web = webkit6::WebView::builder()
            .network_session(&self.session)
            .settings(&self.settings)
            .hexpand(true)
            .vexpand(true)
            .build();

        let progress = gtk::ProgressBar::builder()
            .valign(gtk::Align::Start)
            .visible(false)
            .build();
        progress.add_css_class("osd");
        progress.add_css_class("load-progress");

        let retry = gtk::Button::builder()
            .label("Try again")
            .halign(gtk::Align::Center)
            .build();
        retry.add_css_class("retry");
        retry.add_css_class("pill");
        retry.add_css_class("suggested-action");
        // Hand-rolled rather than AdwStatusPage: its labels wrap to a
        // sliver when it's an overlay child.
        let error_icon = gtk::Image::from_icon_name("network-offline-symbolic");
        error_icon.set_pixel_size(128);
        error_icon.add_css_class("dim-label");
        let error_title = gtk::Label::builder()
            .label(format!("Can't reach {}", site.name))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["title-1"])
            .build();
        let error_detail = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .max_width_chars(60)
            .css_classes(["dim-label", "error-detail"])
            .build();
        let error_hint = gtk::Label::builder()
            .label("It will be retried automatically.")
            .css_classes(["dim-label"])
            .build();
        let error = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .valign(gtk::Align::Fill)
            .halign(gtk::Align::Fill)
            .visible(false)
            .build();
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .vexpand(true)
            .build();
        inner.append(&error_icon);
        inner.append(&error_title);
        inner.append(&error_detail);
        inner.append(&retry);
        inner.append(&error_hint);
        error.append(&inner);
        error.add_css_class("site-error");

        let root = gtk::Overlay::new();
        root.set_child(Some(&web));
        root.add_overlay(&progress);
        root.add_overlay(&error);
        self.stack.add_child(&root);

        let failed = Rc::new(Cell::new(false));
        // The URL whose load failed. A view whose load never committed has
        // no history entry, so WebView::reload() is a no-op there: retries
        // must load this URL again instead.
        let failed_uri = Rc::new(RefCell::new(site.url.clone()));

        // Loading progress bar.
        web.connect_estimated_load_progress_notify(glib::clone!(
            #[weak]
            progress,
            move |web| {
                let p = web.estimated_load_progress();
                progress.set_fraction(p);
                progress.set_visible(web.is_loading() && p < 1.0);
            }
        ));

        // Error page with a retry button and a quiet auto-retry.
        web.connect_load_failed(glib::clone!(
            #[weak]
            error,
            #[weak]
            error_detail,
            #[strong]
            failed,
            #[strong]
            failed_uri,
            #[upgrade_or]
            false,
            move |web, _event, uri, err| {
                if err.matches(webkit6::NetworkError::Cancelled)
                    || err.matches(webkit6::PolicyError::FrameLoadInterruptedByPolicyChange)
                {
                    return false;
                }
                error_detail.set_text(err.message());
                error.set_visible(true);
                failed.set(true);
                *failed_uri.borrow_mut() = uri.to_string();
                let web = web.downgrade();
                let failed = failed.clone();
                let failed_uri = failed_uri.clone();
                glib::timeout_add_local_once(AUTO_RETRY, move || {
                    if let Some(web) = web.upgrade() {
                        if failed.get() {
                            web.load_uri(&failed_uri.borrow());
                        }
                    }
                });
                true
            }
        ));
        web.connect_load_changed(glib::clone!(
            #[weak]
            error,
            #[strong]
            failed,
            move |_, event| {
                if event == webkit6::LoadEvent::Committed {
                    failed.set(false);
                    error.set_visible(false);
                }
            }
        ));
        retry.connect_clicked(glib::clone!(
            #[weak]
            web,
            #[strong]
            failed_uri,
            move |_| web.load_uri(&failed_uri.borrow())
        ));

        // target=_blank and window.open(): keep it in the same view. A
        // kiosk has no tabs or windows to open into.
        web.connect_create(|web, action| {
            if let Some(uri) = action.clone().request().and_then(|r| r.uri()) {
                web.load_uri(&uri);
            }
            None
        });

        // No notifications, camera, location, etc. on a shared counter screen.
        web.connect_permission_request(|_, req| {
            req.deny();
            true
        });

        let rail_icon = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let rail_button = labelled_button(&rail_icon, &site.name, "rail-button");
        let tile_icon = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let tile = labelled_button(&tile_icon, &site.name, "tile");
        set_icon(&rail_icon, site, None, RAIL_ICON);
        set_icon(&tile_icon, site, None, TILE_ICON);

        // Use the site's own favicon when no icon is configured.
        web.connect_favicon_notify(glib::clone!(
            #[weak(rename_to = shell)]
            self,
            #[weak]
            rail_icon,
            #[weak]
            tile_icon,
            move |web| {
                let id = shell
                    .pages
                    .borrow()
                    .iter()
                    .find(|p| &p.web == web)
                    .map(|p| p.site.clone());
                if let Some(site) = id {
                    let fav = web.favicon();
                    set_icon(&rail_icon, &site, fav.as_ref(), RAIL_ICON);
                    set_icon(&tile_icon, &site, fav.as_ref(), TILE_ICON);
                }
            }
        ));

        for button in [&rail_button, &tile] {
            let id = site.id.clone();
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = shell)]
                self,
                move |_| shell.show_site(&id)
            ));
        }

        // Load everything up front: logins, dashboards and favicons are
        // ready before the first tap, and 8GB is plenty for a handful.
        web.load_uri(&site.url);

        SitePage {
            site: site.clone(),
            root,
            web,
            error_title,
            rail_button,
            rail_icon,
            tile_icon,
            tile,
            failed,
        }
    }
}

impl Drop for SitePage {
    fn drop(&mut self) {
        // Stop the auto-retry timer from reloading a view we've discarded.
        self.failed.set(false);
    }
}

fn network_session() -> webkit6::NetworkSession {
    // $SNAP_USER_DATA/$SNAP_USER_COMMON via XDG_* inside the snap, so
    // cookies and site storage persist across reboots and snap refreshes
    // (data, not cache, is what carries over a refresh).
    let data = glib::user_data_dir().join("kitchen-shell");
    let cache = glib::user_cache_dir().join("kitchen-shell");
    let _ = std::fs::create_dir_all(&data);
    let _ = std::fs::create_dir_all(&cache);
    let session = webkit6::NetworkSession::new(data.to_str(), cache.to_str());
    if let Some(cookies) = session.cookie_manager() {
        cookies.set_persistent_storage(
            data.join("cookies.sqlite")
                .to_str()
                .unwrap_or("cookies.sqlite"),
            webkit6::CookiePersistentStorage::Sqlite,
        );
        cookies.set_accept_policy(webkit6::CookieAcceptPolicy::NoThirdParty);
    }
    if let Some(data_manager) = session.website_data_manager() {
        data_manager.set_favicons_enabled(true);
    }
    session
}

pub(crate) fn rail_button(icon: &str, label: &str) -> gtk::Button {
    let img = gtk::Image::from_icon_name(icon);
    img.set_pixel_size(RAIL_ICON);
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    holder.append(&img);
    labelled_button(&holder, label, "rail-button")
}

fn labelled_button(icon_holder: &gtk::Box, label: &str, class: &str) -> gtk::Button {
    icon_holder.set_halign(gtk::Align::Center);
    let label = gtk::Label::builder()
        .label(label)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(14)
        .css_classes(["button-label"])
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_valign(gtk::Align::Center);
    content.append(icon_holder);
    content.append(&label);
    let button = gtk::Button::builder().child(&content).build();
    button.add_css_class("flat");
    button.add_css_class(class);
    button
}

fn set_button_label(button: &gtk::Button, text: &str) {
    if let Some(label) = button
        .child()
        .and_then(|c| c.last_child())
        .and_then(|l| l.downcast::<gtk::Label>().ok())
    {
        label.set_text(text);
    }
}

fn set_active(button: &gtk::Button, active: bool) {
    if active {
        button.add_css_class("active");
    } else {
        button.remove_css_class("active");
    }
}

/// Icon precedence: configured icon, then favicon, then first letter.
fn set_icon(holder: &gtk::Box, site: &Site, favicon: Option<&gtk::gdk::Texture>, size: i32) {
    while let Some(c) = holder.first_child() {
        holder.remove(&c);
    }
    let widget: gtk::Widget = match (site.icon.as_deref(), favicon) {
        (Some(path), _) if path.starts_with('/') => {
            let img = gtk::Image::from_file(path);
            img.set_pixel_size(size);
            img.upcast()
        }
        (Some(name), _) if name.ends_with("-symbolic") => {
            let img = gtk::Image::from_icon_name(name);
            img.set_pixel_size(size);
            img.upcast()
        }
        (Some(text), _) => text_icon(text, size, "emoji-icon"),
        (None, Some(tex)) => {
            let img = gtk::Image::from_paintable(Some(tex));
            img.set_pixel_size(size);
            img.add_css_class("favicon");
            img.upcast()
        }
        (None, None) => {
            let letter: String = site
                .name
                .chars()
                .next()
                .map(|c| c.to_uppercase().collect())
                .unwrap_or_default();
            text_icon(&letter, size, "letter-icon")
        }
    };
    holder.append(&widget);
}

fn text_icon(text: &str, size: i32, class: &str) -> gtk::Widget {
    let label = gtk::Label::new(None);
    // Font size tracks the icon box so emoji/letters line up with images.
    label.set_markup(&format!(
        "<span size=\"{}\">{}</span>",
        size * 1024 * 3 / 4,
        glib::markup_escape_text(text)
    ));
    label.set_size_request(size, size);
    label.add_css_class(class);
    label.upcast()
}

/// AdwStatusPage has no use-markup property; reach its description label
/// so the empty-state hint can show the command in monospace.
fn find_description_label(page: &adw::StatusPage) -> Option<gtk::Label> {
    fn walk(w: &gtk::Widget) -> Option<gtk::Label> {
        if let Ok(l) = w.clone().downcast::<gtk::Label>() {
            if l.has_css_class("body") || l.has_css_class("description") {
                return Some(l);
            }
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            if let Some(l) = walk(&c) {
                return Some(l);
            }
            child = c.next_sibling();
        }
        None
    }
    walk(page.upcast_ref())
}
