use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use gtk::glib::translate::IntoGlib;
use gtk::prelude::*;
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{Allow, ConnectionExt, GrabMode, Keycode, ModMask},
        Event,
    },
    rust_connection::RustConnection,
};

use crate::{
    config::{config_file_path, display_path, log_dir, AppConfig, PreviewConfig, SavedPosition},
    eve_window::EveWindow,
    logging,
    preview::capture::{
        CaptureCapabilities, PreviewCaptureRequest, PreviewFrame, X11PreviewCapture,
    },
    preview::scheduler::{PreviewScheduler, PreviewSchedulerConfig},
    ui::client_card::ClientCard,
    window_manager::X11WindowManager,
};

pub struct FleetPeekMainWindow {
    window: gtk::ApplicationWindow,
}

struct State {
    app: gtk::Application,
    config: RefCell<AppConfig>,
    global_hotkeys: Arc<Mutex<GlobalHotkeyBindings>>,
    global_hotkey_status: Arc<Mutex<HotkeyRuntimeStatus>>,
    css_provider: gtk::CssProvider,
    scan_source: RefCell<Option<gtk::glib::SourceId>>,
    poll_source: RefCell<Option<gtk::glib::SourceId>>,
    hotkey_source: RefCell<Option<gtk::glib::SourceId>>,
    shutting_down: Cell<bool>,
    scan_request_sender: RefCell<Option<mpsc::Sender<()>>>,
    scan_result_receiver: RefCell<Option<mpsc::Receiver<WindowScanResult>>>,
    scan_in_flight: Cell<bool>,
    scan_health: RefCell<ScanHealth>,
    preview_request_sender: RefCell<Option<mpsc::SyncSender<PreviewCaptureRequest>>>,
    preview_result_receiver: RefCell<Option<mpsc::Receiver<PreviewCaptureResult>>>,
    preview_in_flight: Cell<bool>,
    preview_next_due: RefCell<BTreeMap<String, Instant>>,
    preview_failures: RefCell<BTreeMap<String, u8>>,
    preview_global_due: Cell<Option<Instant>>,
    preview_health: RefCell<PreviewHealth>,
    settings_window: RefCell<Option<gtk::ApplicationWindow>>,
    diagnostics_window: RefCell<Option<gtk::ApplicationWindow>>,
    help_window: RefCell<Option<gtk::ApplicationWindow>>,
    last_scan_status: RefCell<String>,
    last_focused_client: RefCell<Option<String>>,
    wm: Option<X11WindowManager>,
    status: gtk::Label,
    count: gtk::Label,
    empty: gtk::Label,
    list: gtk::ListBox,
    list_rows: RefCell<BTreeMap<String, ClientListRow>>,
    list_order: RefCell<Vec<String>>,
    cards: RefCell<BTreeMap<String, ClientCard>>,
    last_windows: RefCell<Vec<EveWindow>>,
}

#[derive(Clone, Copy, Debug)]
enum OrderMove {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug)]
enum CycleDirection {
    Next,
    Previous,
}

#[derive(Clone, Copy, Debug)]
enum HotkeyBinding {
    CycleNext,
    CyclePrevious,
    ToggleCards,
}

#[derive(Clone, Copy, Debug)]
enum HotkeyAction {
    Cycle(CycleDirection),
    ToggleCards,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct GlobalHotkeyBindings {
    cycle_next: String,
    cycle_previous: String,
    toggle_cards: String,
}

#[derive(Clone, Debug)]
struct HotkeyRuntimeStatus {
    message: String,
    grabbed: usize,
    failed: usize,
    grabbed_bindings: Vec<String>,
    failed_bindings: Vec<String>,
}

struct ClientListRow {
    row: gtk::ListBoxRow,
    name: gtk::Label,
    secondary: gtk::Label,
    active: gtk::Label,
    move_up: gtk::Button,
    move_down: gtk::Button,
    focus: gtk::Button,
    xid: Rc<Cell<u32>>,
}

type WindowScanResult = Result<Vec<EveWindow>, String>;
type PreviewCaptureResult = (String, Result<Option<PreviewFrame>, String>);

#[derive(Clone, Debug, Default)]
struct ScanHealth {
    requested: u64,
    skipped: u64,
    completed: u64,
    failed: u64,
    last_started: Option<Instant>,
    last_success: Option<Instant>,
    last_duration: Option<Duration>,
    slowest_duration: Option<Duration>,
    last_error: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct PreviewHealth {
    requested: u64,
    completed: u64,
    unchanged: u64,
    dropped: u64,
    failed: u64,
    total_capture_duration: Duration,
    slowest_capture: Option<Duration>,
    last_source_pixels: u64,
    last_frame_bytes: usize,
    last_capture_path: Option<&'static str>,
    last_error: Option<String>,
}

const PREVIEW_CAPTURE_LATENCY_BUDGET: Duration = Duration::from_millis(150);

fn preview_global_fps_budget(client_count: usize) -> u64 {
    match client_count {
        0..=5 => 5,
        6..=10 => 4,
        _ => 3,
    }
}

fn preview_error_backoff(failures: u8) -> Duration {
    Duration::from_secs(1_u64 << failures.saturating_sub(1).min(5))
}

impl Default for HotkeyRuntimeStatus {
    fn default() -> Self {
        Self {
            message: "Starting".to_string(),
            grabbed: 0,
            failed: 0,
            grabbed_bindings: Vec::new(),
            failed_bindings: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct HotkeySpec {
    keysym: u32,
    modifiers: ModMask,
}

impl FleetPeekMainWindow {
    pub fn new(app: &gtk::Application) -> Self {
        let config = AppConfig::load();
        let global_hotkeys = Arc::new(Mutex::new(GlobalHotkeyBindings::from_config(&config)));
        let global_hotkey_status = Arc::new(Mutex::new(HotkeyRuntimeStatus::default()));
        let css_provider = install_css(&config.active_border_color);
        let wm = match X11WindowManager::connect() {
            Ok(wm) => Some(wm),
            Err(error) => {
                tracing::error!(?error, "X11 connection failed");
                None
            }
        };
        let (scan_request_sender, scan_result_receiver) = if wm.is_some() {
            let (sender, receiver) = start_window_scan_worker();
            (Some(sender), Some(receiver))
        } else {
            (None, None)
        };
        let (preview_request_sender, preview_result_receiver) = if wm.is_some() {
            let (sender, receiver) = start_preview_capture_worker();
            (Some(sender), Some(receiver))
        } else {
            (None, None)
        };

        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("FleetPeek")
            .default_width(560)
            .default_height(420)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.set_margin_top(16);
        root.set_margin_bottom(16);
        root.set_margin_start(16);
        root.set_margin_end(16);

        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let status = gtk::Label::new(Some("Scanning for EVE clients..."));
        status.set_xalign(0.0);
        status.set_hexpand(true);

        let cycle_previous = gtk::Button::with_label("Previous");
        let cycle_next = gtk::Button::with_label("Next");
        let refresh = gtk::Button::with_label("Refresh");
        let diagnostics = gtk::Button::with_label("Diagnostics");
        let help = gtk::Button::with_label("Help");
        let settings = gtk::Button::with_label("Settings");

        toolbar.append(&status);
        toolbar.append(&cycle_previous);
        toolbar.append(&cycle_next);
        toolbar.append(&refresh);
        toolbar.append(&diagnostics);
        toolbar.append(&help);
        toolbar.append(&settings);

        let count = gtk::Label::new(Some("0 detected"));
        count.set_xalign(0.0);
        count.add_css_class("title-4");

        let empty = gtk::Label::new(Some(
            "No EVE clients detected. Launcher and generic EVE windows are ignored.",
        ));
        empty.set_xalign(0.0);
        empty.set_wrap(true);
        empty.add_css_class("dim-label");
        empty.set_visible(false);

        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();

        root.append(&toolbar);
        root.append(&count);
        root.append(&empty);
        root.append(&scroller);
        window.set_child(Some(&root));

        let state = Rc::new(State {
            app: app.clone(),
            config: RefCell::new(config),
            global_hotkeys,
            global_hotkey_status,
            css_provider,
            scan_source: RefCell::new(None),
            poll_source: RefCell::new(None),
            hotkey_source: RefCell::new(None),
            shutting_down: Cell::new(false),
            scan_request_sender: RefCell::new(scan_request_sender),
            scan_result_receiver: RefCell::new(scan_result_receiver),
            scan_in_flight: Cell::new(false),
            scan_health: RefCell::new(ScanHealth::default()),
            preview_request_sender: RefCell::new(preview_request_sender),
            preview_result_receiver: RefCell::new(preview_result_receiver),
            preview_in_flight: Cell::new(false),
            preview_next_due: RefCell::new(BTreeMap::new()),
            preview_failures: RefCell::new(BTreeMap::new()),
            preview_global_due: Cell::new(None),
            preview_health: RefCell::new(PreviewHealth::default()),
            settings_window: RefCell::new(None),
            diagnostics_window: RefCell::new(None),
            help_window: RefCell::new(None),
            last_scan_status: RefCell::new("Not scanned yet".to_string()),
            last_focused_client: RefCell::new(None),
            wm,
            status,
            count,
            empty,
            list,
            list_rows: RefCell::new(BTreeMap::new()),
            list_order: RefCell::new(Vec::new()),
            cards: RefCell::new(BTreeMap::new()),
            last_windows: RefCell::new(Vec::new()),
        });

        let refresh_state = Rc::clone(&state);
        refresh.connect_clicked(move |_| refresh_state.refresh());

        let cycle_previous_state = Rc::clone(&state);
        cycle_previous.connect_clicked(move |_| {
            cycle_previous_state.run_hotkey_action(HotkeyAction::Cycle(CycleDirection::Previous));
        });

        let cycle_next_state = Rc::clone(&state);
        cycle_next.connect_clicked(move |_| {
            cycle_next_state.run_hotkey_action(HotkeyAction::Cycle(CycleDirection::Next));
        });

        let settings_state = Rc::clone(&state);
        settings.connect_clicked(move |_| settings_state.show_settings_window());

        let diagnostics_state = Rc::clone(&state);
        diagnostics.connect_clicked(move |_| diagnostics_state.show_diagnostics_window());

        let help_state = Rc::clone(&state);
        help.connect_clicked(move |_| help_state.show_help_window());

        install_hotkey_controller(&window, Rc::clone(&state));
        state.start_global_hotkeys();
        state.start_scan_result_poll();

        let shutdown_state = Rc::clone(&state);
        window.connect_close_request(move |_| {
            shutdown_state.shutdown();
            gtk::glib::Propagation::Proceed
        });

        state.refresh();
        state.restart_scan_timer();

        Self { window }
    }

    pub fn show(&self) {
        self.window.present();
    }
}

impl State {
    fn start_global_hotkeys(self: &Rc<Self>) {
        let bindings = Arc::clone(&self.global_hotkeys);
        let status = Arc::clone(&self.global_hotkey_status);
        let (sender, receiver) = mpsc::channel();

        thread::spawn(move || {
            let status_for_error = Arc::clone(&status);
            if let Err(error) = run_global_hotkey_listener(bindings, status, sender) {
                update_hotkey_status(
                    &status_for_error,
                    HotkeyRuntimeStatus {
                        message: format!("Stopped - {error:#}"),
                        grabbed: 0,
                        failed: 0,
                        grabbed_bindings: Vec::new(),
                        failed_bindings: Vec::new(),
                    },
                );
                tracing::warn!(?error, "global hotkey listener stopped");
            }
        });

        let state = Rc::clone(self);
        let source = gtk::glib::timeout_add_local(Duration::from_millis(30), move || {
            if state.shutting_down.get() {
                return gtk::glib::ControlFlow::Break;
            }

            while let Ok(action) = receiver.try_recv() {
                state.run_hotkey_action_from_shortcut(action);
            }

            gtk::glib::ControlFlow::Continue
        });
        *self.hotkey_source.borrow_mut() = Some(source);
    }

    fn start_scan_result_poll(self: &Rc<Self>) {
        let state = Rc::clone(self);
        let source = gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
            if state.shutting_down.get() {
                return gtk::glib::ControlFlow::Break;
            }

            state.apply_pending_scan_results();
            state.apply_pending_preview_frame();
            state.schedule_preview_capture();
            gtk::glib::ControlFlow::Continue
        });
        *self.poll_source.borrow_mut() = Some(source);
    }

    fn show_settings_window(self: &Rc<Self>) {
        if let Some(window) = self.settings_window.borrow().as_ref() {
            window.present();
            return;
        }

        let config = self.config.borrow().clone();
        let window = gtk::ApplicationWindow::builder()
            .application(&self.app)
            .title("FleetPeek Settings")
            .default_width(500)
            .default_height(560)
            .resizable(true)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 14);
        root.set_margin_top(16);
        root.set_margin_bottom(16);
        root.set_margin_start(16);
        root.set_margin_end(16);

        let cards_options = settings_grid();
        let preview_options = settings_grid();
        let hotkey_options = settings_grid();
        let logging_options = settings_grid();
        let advanced_options = settings_grid();

        let notebook = gtk::Notebook::new();
        notebook.set_vexpand(true);
        notebook.add_css_class("settings-tabs");
        notebook.append_page(&cards_options, Some(&settings_tab_label("Cards")));
        notebook.append_page(&preview_options, Some(&settings_tab_label("Preview")));
        notebook.append_page(&hotkey_options, Some(&settings_tab_label("Hotkeys")));
        notebook.append_page(&logging_options, Some(&settings_tab_label("Logging")));
        notebook.append_page(&advanced_options, Some(&settings_tab_label("Advanced")));

        let show_cards = gtk::CheckButton::with_label("Show floating cards");
        show_cards.set_active(config.show_cards);
        cards_options.attach(&show_cards, 0, 0, 2, 1);

        let always_on_top = gtk::CheckButton::with_label("Keep cards on top");
        always_on_top.set_active(config.always_on_top);
        cards_options.attach(&always_on_top, 0, 1, 2, 1);

        let minimize_inactive = gtk::CheckButton::with_label("Minimize inactive clients");
        minimize_inactive.set_active(config.minimize_inactive_clients);
        advanced_options.attach(&minimize_inactive, 0, 0, 2, 1);

        let preview_enabled = gtk::CheckButton::with_label("Enable live previews");
        preview_enabled.set_active(config.preview.enabled);
        preview_options.attach(&preview_enabled, 0, 0, 2, 1);

        let preview_status = gtk::Label::new(Some(
            "Experimental X11 previews. Leave disabled for the lowest overhead.",
        ));
        preview_status.set_xalign(0.0);
        preview_status.set_wrap(true);
        preview_status.add_css_class("dim-label");
        preview_options.attach(&preview_status, 0, 1, 2, 1);

        let inactive_fps_label = gtk::Label::new(Some("Inactive client FPS"));
        inactive_fps_label.set_xalign(0.0);
        let inactive_fps = gtk::SpinButton::with_range(1.0, 10.0, 1.0);
        inactive_fps.set_value(f64::from(config.preview.inactive_fps));
        preview_options.attach(&inactive_fps_label, 0, 2, 1, 1);
        preview_options.attach(&inactive_fps, 1, 2, 1, 1);

        let hover_fps_label = gtk::Label::new(Some("Hovered client FPS"));
        hover_fps_label.set_xalign(0.0);
        let hover_fps = gtk::SpinButton::with_range(1.0, 15.0, 1.0);
        hover_fps.set_value(f64::from(config.preview.hover_fps));
        preview_options.attach(&hover_fps_label, 0, 3, 1, 1);
        preview_options.attach(&hover_fps, 1, 3, 1, 1);

        let active_fps_label = gtk::Label::new(Some("Active client FPS when shown"));
        active_fps_label.set_xalign(0.0);
        let active_fps = gtk::SpinButton::with_range(0.0, 10.0, 1.0);
        active_fps.set_value(f64::from(config.preview.active_fps_when_hide_active));
        preview_options.attach(&active_fps_label, 0, 4, 1, 1);
        preview_options.attach(&active_fps, 1, 4, 1, 1);

        let pause_minimized = gtk::CheckButton::with_label("Pause minimized clients");
        pause_minimized.set_active(config.preview.pause_minimized_clients);
        preview_options.attach(&pause_minimized, 0, 5, 2, 1);

        let pause_active = gtk::CheckButton::with_label("Pause active client");
        pause_active.set_active(config.preview.pause_active_client);
        preview_options.attach(&pause_active, 0, 6, 2, 1);

        let stagger_updates = gtk::CheckButton::with_label("Stagger preview updates");
        stagger_updates.set_active(config.preview.stagger_updates);
        preview_options.attach(&stagger_updates, 0, 7, 2, 1);

        let active_border_label = gtk::Label::new(Some("Active border"));
        active_border_label.set_xalign(0.0);
        let active_border =
            gtk::ColorButton::with_rgba(&parse_config_color(&config.active_border_color));
        active_border.set_use_alpha(false);
        cards_options.attach(&active_border_label, 0, 2, 1, 1);
        cards_options.attach(&active_border, 1, 2, 1, 1);

        let card_width_label = gtk::Label::new(Some("Card width"));
        card_width_label.set_xalign(0.0);
        let card_width = gtk::SpinButton::with_range(160.0, 640.0, 10.0);
        card_width.set_value(f64::from(config.card_width));
        cards_options.attach(&card_width_label, 0, 3, 1, 1);
        cards_options.attach(&card_width, 1, 3, 1, 1);

        let card_height_label = gtk::Label::new(Some("Card height"));
        card_height_label.set_xalign(0.0);
        let card_height = gtk::SpinButton::with_range(56.0, 240.0, 4.0);
        card_height.set_value(f64::from(config.card_height));
        cards_options.attach(&card_height_label, 0, 4, 1, 1);
        cards_options.attach(&card_height, 1, 4, 1, 1);

        let card_opacity_label = gtk::Label::new(Some("Card opacity"));
        card_opacity_label.set_xalign(0.0);
        let card_opacity = gtk::Scale::with_range(gtk::Orientation::Horizontal, 35.0, 100.0, 5.0);
        card_opacity.set_value(config.card_opacity * 100.0);
        card_opacity.set_draw_value(true);
        card_opacity.set_hexpand(true);
        cards_options.attach(&card_opacity_label, 0, 5, 1, 1);
        cards_options.attach(&card_opacity, 1, 5, 1, 1);

        let card_mode_label = gtk::Label::new(Some("Card display"));
        card_mode_label.set_xalign(0.0);
        let card_mode = gtk::ComboBoxText::new();
        card_mode.append(Some("detailed"), "Detailed");
        card_mode.append(Some("compact"), "Compact");
        card_mode.set_active_id(Some(&config.card_display_mode));
        cards_options.attach(&card_mode_label, 0, 6, 1, 1);
        cards_options.attach(&card_mode, 1, 6, 1, 1);

        let scan_interval_label = gtk::Label::new(Some("Scan interval ms"));
        scan_interval_label.set_xalign(0.0);
        let scan_interval = gtk::SpinButton::with_range(500.0, 10000.0, 250.0);
        scan_interval.set_value(config.scan_interval_ms as f64);
        advanced_options.attach(&scan_interval_label, 0, 1, 1, 1);
        advanced_options.attach(&scan_interval, 1, 1, 1, 1);

        let logging_enabled = gtk::CheckButton::with_label("Write log files");
        logging_enabled.set_active(config.logging_enabled);
        logging_options.attach(&logging_enabled, 0, 0, 2, 1);

        let log_retention_label = gtk::Label::new(Some("Log retention"));
        log_retention_label.set_xalign(0.0);
        let log_retention = gtk::ComboBoxText::new();
        for days in [1_u64, 7, 15, 30] {
            log_retention.append(Some(&days.to_string()), &format!("{days} days"));
        }
        log_retention.set_active_id(Some(&config.log_retention_days.to_string()));
        logging_options.attach(&log_retention_label, 0, 1, 1, 1);
        logging_options.attach(&log_retention, 1, 1, 1, 1);

        let hotkey_next_label = gtk::Label::new(Some("Cycle next hotkey"));
        hotkey_next_label.set_xalign(0.0);
        let hotkey_next = hotkey_entry(&config.hotkeys.cycle_next);
        let clear_hotkey_next = gtk::Button::with_label("Clear");
        hotkey_options.attach(&hotkey_next_label, 0, 0, 1, 1);
        hotkey_options.attach(&hotkey_next, 1, 0, 1, 1);
        hotkey_options.attach(&clear_hotkey_next, 2, 0, 1, 1);

        let hotkey_previous_label = gtk::Label::new(Some("Cycle previous hotkey"));
        hotkey_previous_label.set_xalign(0.0);
        let hotkey_previous = hotkey_entry(&config.hotkeys.cycle_previous);
        let clear_hotkey_previous = gtk::Button::with_label("Clear");
        hotkey_options.attach(&hotkey_previous_label, 0, 1, 1, 1);
        hotkey_options.attach(&hotkey_previous, 1, 1, 1, 1);
        hotkey_options.attach(&clear_hotkey_previous, 2, 1, 1, 1);

        let hotkey_toggle_cards_label = gtk::Label::new(Some("Toggle cards hotkey"));
        hotkey_toggle_cards_label.set_xalign(0.0);
        let hotkey_toggle_cards = hotkey_entry(&config.hotkeys.toggle_cards);
        let clear_hotkey_toggle_cards = gtk::Button::with_label("Clear");
        hotkey_options.attach(&hotkey_toggle_cards_label, 0, 2, 1, 1);
        hotkey_options.attach(&hotkey_toggle_cards, 1, 2, 1, 1);
        hotkey_options.attach(&clear_hotkey_toggle_cards, 2, 2, 1, 1);

        let hotkey_status = gtk::Label::new(None);
        hotkey_status.set_xalign(0.0);
        hotkey_status.set_wrap(true);
        hotkey_status.add_css_class("dim-label");
        hotkey_status.set_text(&hotkey_settings_status(&config));
        hotkey_options.attach(&hotkey_status, 0, 3, 3, 1);

        let hotkey_actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let test_previous = gtk::Button::with_label("Test previous");
        let test_next = gtk::Button::with_label("Test next");
        let test_toggle_cards = gtk::Button::with_label("Test cards");
        hotkey_actions.append(&test_previous);
        hotkey_actions.append(&test_next);
        hotkey_actions.append(&test_toggle_cards);
        hotkey_options.attach(&hotkey_actions, 0, 4, 3, 1);

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_halign(gtk::Align::End);
        let reset_order = gtk::Button::with_label("Reset client order");
        let reset_positions = gtk::Button::with_label("Reset card positions");
        let close = gtk::Button::with_label("Close");
        actions.append(&reset_order);
        actions.append(&reset_positions);
        actions.append(&close);

        root.append(&notebook);
        root.append(&actions);
        window.set_child(Some(&root));

        let show_cards_state = Rc::clone(self);
        show_cards.connect_toggled(move |button| {
            show_cards_state.set_cards_visible(button.is_active());
        });

        let top_state = Rc::clone(self);
        always_on_top.connect_toggled(move |button| {
            top_state.set_cards_always_on_top(button.is_active());
        });

        let minimize_state = Rc::clone(self);
        minimize_inactive.connect_toggled(move |button| {
            minimize_state.set_minimize_inactive_clients(button.is_active());
        });

        let preview_enabled_state = Rc::clone(self);
        preview_enabled.connect_toggled(move |button| {
            preview_enabled_state.update_preview_config(|config| {
                config.enabled = button.is_active();
            });
        });

        let inactive_fps_state = Rc::clone(self);
        inactive_fps.connect_value_changed(move |spin| {
            inactive_fps_state.update_preview_config(|config| {
                config.inactive_fps = spin.value_as_int().clamp(1, 10) as u8;
            });
        });

        let hover_fps_state = Rc::clone(self);
        hover_fps.connect_value_changed(move |spin| {
            hover_fps_state.update_preview_config(|config| {
                config.hover_fps = spin.value_as_int().clamp(1, 15) as u8;
            });
        });

        let active_fps_state = Rc::clone(self);
        active_fps.connect_value_changed(move |spin| {
            active_fps_state.update_preview_config(|config| {
                config.active_fps_when_hide_active = spin.value_as_int().clamp(0, 10) as u8;
            });
        });

        let pause_minimized_state = Rc::clone(self);
        pause_minimized.connect_toggled(move |button| {
            pause_minimized_state.update_preview_config(|config| {
                config.pause_minimized_clients = button.is_active();
            });
        });

        let pause_active_state = Rc::clone(self);
        pause_active.connect_toggled(move |button| {
            pause_active_state.update_preview_config(|config| {
                config.pause_active_client = button.is_active();
            });
        });

        let stagger_updates_state = Rc::clone(self);
        stagger_updates.connect_toggled(move |button| {
            stagger_updates_state.update_preview_config(|config| {
                config.stagger_updates = button.is_active();
            });
        });

        let color_state = Rc::clone(self);
        active_border.connect_color_set(move |button| {
            color_state.set_active_border_color(rgba_to_css(&button.rgba()));
        });

        let width_state = Rc::clone(self);
        card_width.connect_value_changed(move |spin| {
            width_state.set_card_width(spin.value_as_int());
        });

        let height_state = Rc::clone(self);
        card_height.connect_value_changed(move |spin| {
            height_state.set_card_height(spin.value_as_int());
        });

        let opacity_state = Rc::clone(self);
        card_opacity.connect_value_changed(move |scale| {
            opacity_state.set_card_opacity(scale.value() / 100.0);
        });

        let mode_state = Rc::clone(self);
        card_mode.connect_changed(move |combo| {
            let Some(mode) = combo.active_id() else {
                return;
            };
            mode_state.set_card_display_mode(mode.as_str());
        });

        let scan_state = Rc::clone(self);
        scan_interval.connect_value_changed(move |spin| {
            scan_state.set_scan_interval(spin.value_as_int() as u64);
        });

        let logging_state = Rc::clone(self);
        logging_enabled.connect_toggled(move |button| {
            logging_state.set_logging_enabled(button.is_active());
        });

        let retention_state = Rc::clone(self);
        log_retention.connect_changed(move |combo| {
            let Some(days) = combo.active_id().and_then(|id| id.parse::<u64>().ok()) else {
                return;
            };
            retention_state.set_log_retention_days(days);
        });

        let hotkey_next_state = Rc::clone(self);
        let hotkey_next_status = hotkey_status.clone();
        hotkey_next.connect_changed(move |entry| {
            hotkey_next_state.set_hotkey(HotkeyBinding::CycleNext, entry.text().as_str());
            hotkey_next_status
                .set_text(&hotkey_settings_status(&hotkey_next_state.config.borrow()));
        });
        install_hotkey_capture(&hotkey_next, Rc::clone(self), HotkeyBinding::CycleNext);

        let clear_next_entry = hotkey_next.clone();
        clear_hotkey_next.connect_clicked(move |_| {
            clear_next_entry.set_text("");
        });

        let hotkey_previous_state = Rc::clone(self);
        let hotkey_previous_status = hotkey_status.clone();
        hotkey_previous.connect_changed(move |entry| {
            hotkey_previous_state.set_hotkey(HotkeyBinding::CyclePrevious, entry.text().as_str());
            hotkey_previous_status.set_text(&hotkey_settings_status(
                &hotkey_previous_state.config.borrow(),
            ));
        });
        install_hotkey_capture(
            &hotkey_previous,
            Rc::clone(self),
            HotkeyBinding::CyclePrevious,
        );

        let clear_previous_entry = hotkey_previous.clone();
        clear_hotkey_previous.connect_clicked(move |_| {
            clear_previous_entry.set_text("");
        });

        let hotkey_toggle_state = Rc::clone(self);
        let hotkey_toggle_status = hotkey_status.clone();
        hotkey_toggle_cards.connect_changed(move |entry| {
            hotkey_toggle_state.set_hotkey(HotkeyBinding::ToggleCards, entry.text().as_str());
            hotkey_toggle_status.set_text(&hotkey_settings_status(
                &hotkey_toggle_state.config.borrow(),
            ));
        });
        install_hotkey_capture(
            &hotkey_toggle_cards,
            Rc::clone(self),
            HotkeyBinding::ToggleCards,
        );

        let clear_toggle_entry = hotkey_toggle_cards.clone();
        clear_hotkey_toggle_cards.connect_clicked(move |_| {
            clear_toggle_entry.set_text("");
        });

        let test_previous_state = Rc::clone(self);
        test_previous.connect_clicked(move |_| {
            test_previous_state.run_hotkey_action(HotkeyAction::Cycle(CycleDirection::Previous));
        });

        let test_next_state = Rc::clone(self);
        test_next.connect_clicked(move |_| {
            test_next_state.run_hotkey_action(HotkeyAction::Cycle(CycleDirection::Next));
        });

        let test_toggle_state = Rc::clone(self);
        test_toggle_cards.connect_clicked(move |_| {
            test_toggle_state.run_hotkey_action(HotkeyAction::ToggleCards);
        });

        let reset_state = Rc::clone(self);
        reset_positions.connect_clicked(move |_| {
            reset_state.reset_card_positions();
        });

        let reset_order_state = Rc::clone(self);
        reset_order.connect_clicked(move |_| {
            reset_order_state.reset_client_order();
        });

        let close_window = window.clone();
        close.connect_clicked(move |_| close_window.close());

        let cleanup_state = Rc::clone(self);
        window.connect_close_request(move |_| {
            cleanup_state.settings_window.borrow_mut().take();
            gtk::glib::Propagation::Proceed
        });

        let cleanup_state = Rc::clone(self);
        window.connect_destroy(move |_| {
            cleanup_state.settings_window.borrow_mut().take();
        });

        *self.settings_window.borrow_mut() = Some(window.clone());
        window.present();
    }

    fn show_diagnostics_window(self: &Rc<Self>) {
        if let Some(window) = self.diagnostics_window.borrow().as_ref() {
            window.present();
            return;
        }

        let window = gtk::ApplicationWindow::builder()
            .application(&self.app)
            .title("FleetPeek Diagnostics")
            .default_width(620)
            .default_height(520)
            .resizable(true)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.set_margin_top(16);
        root.set_margin_bottom(16);
        root.set_margin_start(16);
        root.set_margin_end(16);

        let text = gtk::TextView::new();
        text.set_editable(false);
        text.set_cursor_visible(false);
        text.set_monospace(true);
        text.buffer().set_text(&self.diagnostics_text());

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&text)
            .build();

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_halign(gtk::Align::End);
        let copy = gtk::Button::with_label("Copy diagnostics");
        let refresh = gtk::Button::with_label("Refresh");
        let close = gtk::Button::with_label("Close");
        actions.append(&copy);
        actions.append(&refresh);
        actions.append(&close);

        root.append(&scroller);
        root.append(&actions);
        window.set_child(Some(&root));

        let refresh_state = Rc::clone(self);
        let refresh_text = text.clone();
        refresh.connect_clicked(move |_| {
            refresh_text
                .buffer()
                .set_text(&refresh_state.diagnostics_text());
        });

        let copy_state = Rc::clone(self);
        copy.connect_clicked(move |_| {
            let Some(display) = gtk::gdk::Display::default() else {
                return;
            };
            display.clipboard().set_text(&copy_state.diagnostics_text());
        });

        let close_window = window.clone();
        close.connect_clicked(move |_| close_window.close());

        let cleanup_state = Rc::clone(self);
        window.connect_close_request(move |_| {
            cleanup_state.diagnostics_window.borrow_mut().take();
            gtk::glib::Propagation::Proceed
        });

        let cleanup_state = Rc::clone(self);
        window.connect_destroy(move |_| {
            cleanup_state.diagnostics_window.borrow_mut().take();
        });

        *self.diagnostics_window.borrow_mut() = Some(window.clone());
        window.present();
    }

    fn show_help_window(self: &Rc<Self>) {
        if let Some(window) = self.help_window.borrow().as_ref() {
            window.present();
            return;
        }

        let window = gtk::ApplicationWindow::builder()
            .application(&self.app)
            .title("FleetPeek Help")
            .default_width(560)
            .default_height(440)
            .resizable(true)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.set_margin_top(16);
        root.set_margin_bottom(16);
        root.set_margin_start(16);
        root.set_margin_end(16);

        let text = gtk::TextView::new();
        text.set_editable(false);
        text.set_cursor_visible(false);
        text.set_wrap_mode(gtk::WrapMode::Word);
        text.buffer().set_text(help_text());

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&text)
            .build();

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_halign(gtk::Align::End);
        let close = gtk::Button::with_label("Close");
        actions.append(&close);

        root.append(&scroller);
        root.append(&actions);
        window.set_child(Some(&root));

        let close_window = window.clone();
        close.connect_clicked(move |_| close_window.close());

        let cleanup_state = Rc::clone(self);
        window.connect_close_request(move |_| {
            cleanup_state.help_window.borrow_mut().take();
            gtk::glib::Propagation::Proceed
        });

        let cleanup_state = Rc::clone(self);
        window.connect_destroy(move |_| {
            cleanup_state.help_window.borrow_mut().take();
        });

        *self.help_window.borrow_mut() = Some(window.clone());
        window.present();
    }

    fn diagnostics_text(&self) -> String {
        let config = self.config.borrow().clone();
        let hotkey_status = self
            .global_hotkey_status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_else(|_| HotkeyRuntimeStatus {
                message: "Status unavailable".to_string(),
                grabbed: 0,
                failed: 0,
                grabbed_bindings: Vec::new(),
                failed_bindings: Vec::new(),
            });

        let mut output = String::new();
        output.push_str("FleetPeek Diagnostics\n");
        output.push_str("=====================\n\n");
        output.push_str(&format!("Last scan: {}\n", self.last_scan_status.borrow()));
        output.push_str(&format!("X11 available: {}\n", self.wm.is_some()));
        output.push_str(&format!(
            "Config path: {}\n",
            display_path(&config_file_path())
        ));
        output.push_str(&format!("Log path: {}\n\n", display_path(&log_dir())));

        output.push_str("Scan Health\n");
        output.push_str("-----------\n");
        output.push_str(&self.scan_health.borrow().diagnostics_text());
        output.push('\n');

        output.push_str("Hotkeys\n");
        output.push_str("-------\n");
        output.push_str(&format!("Status: {}\n", hotkey_status.message));
        output.push_str(&format!(
            "Grabbed key variants: {}\n",
            hotkey_status.grabbed
        ));
        output.push_str(&format!("Failed grabs: {}\n", hotkey_status.failed));
        output.push_str(&format!(
            "Conflicts: {}\n",
            hotkey_conflict_summary(&config).unwrap_or_else(|| "None".to_string())
        ));
        output.push_str(&format!(
            "Cycle next: {}\n",
            display_config_value(&config.hotkeys.cycle_next)
        ));
        output.push_str(&format!(
            "Cycle previous: {}\n",
            display_config_value(&config.hotkeys.cycle_previous)
        ));
        output.push_str(&format!(
            "Toggle cards: {}\n\n",
            display_config_value(&config.hotkeys.toggle_cards)
        ));
        if !hotkey_status.grabbed_bindings.is_empty() {
            output.push_str("Grabbed bindings:\n");
            for binding in &hotkey_status.grabbed_bindings {
                output.push_str(&format!("  - {binding}\n"));
            }
        }
        if !hotkey_status.failed_bindings.is_empty() {
            output.push_str("Failed bindings:\n");
            for binding in &hotkey_status.failed_bindings {
                output.push_str(&format!("  - {binding}\n"));
            }
        }
        output.push('\n');

        output.push_str("Settings\n");
        output.push_str("--------\n");
        output.push_str(&format!("Show cards: {}\n", config.show_cards));
        output.push_str(&format!("Cards always on top: {}\n", config.always_on_top));
        output.push_str(&format!(
            "Card opacity: {:.0}%\n",
            config.card_opacity * 100.0
        ));
        output.push_str(&format!(
            "Card display mode: {}\n",
            config.card_display_mode
        ));
        output.push_str(&format!(
            "Minimize inactive clients: {}\n",
            config.minimize_inactive_clients
        ));
        output.push_str(&format!("Scan interval ms: {}\n", config.scan_interval_ms));
        output.push_str(&format!("Logging enabled: {}\n", config.logging_enabled));
        output.push_str(&format!(
            "Log retention days: {}\n\n",
            config.log_retention_days
        ));

        let preview_scheduler =
            PreviewScheduler::new(PreviewSchedulerConfig::from(&config.preview));
        output.push_str("Preview Policy\n");
        output.push_str("--------------\n");
        output.push_str(&format!("Enabled: {}\n", preview_scheduler.is_enabled()));
        output.push_str(&format!(
            "Inactive FPS: {} ({} ms)\n",
            preview_scheduler.config.inactive_fps,
            preview_scheduler.inactive_interval_ms()
        ));
        output.push_str(&format!(
            "Hover FPS: {} ({} ms)\n",
            preview_scheduler.config.hover_fps,
            preview_scheduler.hover_interval_ms()
        ));
        output.push_str(&format!(
            "Active FPS when hidden: {}\n",
            preview_scheduler.config.active_fps_when_hide_active
        ));
        output.push_str(&format!(
            "Pause minimized: {}\n",
            preview_scheduler.config.pause_minimized_clients
        ));
        output.push_str(&format!(
            "Pause active client: {}\n",
            preview_scheduler.config.pause_active_client
        ));
        output.push_str(&format!(
            "Stagger updates: {}\n\n",
            preview_scheduler.config.stagger_updates
        ));

        output.push_str("Capture Capabilities\n");
        output.push_str("--------------------\n");
        match CaptureCapabilities::probe() {
            Ok(capabilities) => {
                output.push_str(&format!("MIT-SHM: {}\n", capabilities.mit_shm));
                output.push_str(&format!("Composite: {}\n", capabilities.composite));
                output.push_str(&format!("DAMAGE: {}\n", capabilities.damage));
                output.push_str(&format!(
                    "Preferred path available: {}\n\n",
                    capabilities.preferred_path_available()
                ));
            }
            Err(error) => {
                output.push_str(&format!("Probe failed: {error:#}\n\n"));
            }
        }

        output.push_str("Preview Runtime\n");
        output.push_str("---------------\n");
        output.push_str(
            &self
                .preview_health
                .borrow()
                .diagnostics_text(self.last_windows.borrow().len()),
        );
        output.push('\n');

        output.push_str("Saved Client Order\n");
        output.push_str("------------------\n");
        if config.client_order.is_empty() {
            output.push_str("No saved order yet.\n");
        } else {
            for (index, key) in config.client_order.iter().enumerate() {
                output.push_str(&format!("{}. {}\n", index + 1, key));
            }
        }
        output.push('\n');

        output.push_str("Detected Clients\n");
        output.push_str("----------------\n");
        match &self.wm {
            Some(wm) => match wm.scan_eve_windows() {
                Ok(mut windows) => {
                    self.sort_windows_by_client_order(&mut windows);
                    if windows.is_empty() {
                        output.push_str("No EVE clients detected.\n");
                    } else {
                        for window in windows {
                            output.push_str(&format!(
                                "{}{} | XID {} | PID {} | {}\n",
                                if window.is_active { "* " } else { "  " },
                                window.character_name,
                                window.xid,
                                window
                                    .pid
                                    .map(|pid| pid.to_string())
                                    .unwrap_or_else(|| "unknown".to_string()),
                                if window.is_minimized {
                                    "Minimized"
                                } else {
                                    "Visible"
                                }
                            ));
                        }
                    }
                }
                Err(error) => {
                    output.push_str(&format!("Scan failed: {error:#}\n"));
                }
            },
            None => output.push_str("X11 display is unavailable.\n"),
        }

        output.push('\n');
        output.push_str("Ignored EVE-ish Windows\n");
        output.push_str("-----------------------\n");
        match &self.wm {
            Some(wm) => match wm.scan_ignored_eve_windows() {
                Ok(windows) => {
                    if windows.is_empty() {
                        output.push_str("No ignored EVE-ish windows found.\n");
                    } else {
                        for window in windows {
                            output.push_str(&format!(
                                "XID {} | PID {} | {} | {} | class={} | process={}\n",
                                window.xid,
                                window
                                    .pid
                                    .map(|pid| pid.to_string())
                                    .unwrap_or_else(|| "unknown".to_string()),
                                window.reason,
                                window.title,
                                window.wm_class.as_deref().unwrap_or("unknown"),
                                window.process_command.as_deref().unwrap_or("unknown")
                            ));
                        }
                    }
                }
                Err(error) => output.push_str(&format!("Ignored-window scan failed: {error:#}\n")),
            },
            None => output.push_str("X11 display is unavailable.\n"),
        }

        output
    }

    fn refresh(self: &Rc<Self>) {
        if self.shutting_down.get() {
            return;
        }

        if self.wm.is_none() {
            self.status.set_text("X11 display is unavailable");
            self.count.set_text("0 detected");
            self.last_scan_status
                .replace("X11 display is unavailable".to_string());
            return;
        };

        if self.request_window_scan() {
            self.status.set_text("Scanning for EVE clients...");
            return;
        }

        self.refresh_sync();
    }

    fn refresh_sync(self: &Rc<Self>) {
        let Some(wm) = &self.wm else {
            return;
        };

        match wm.scan_eve_windows() {
            Ok(windows) => self.apply_scan_windows(windows),
            Err(error) => self.apply_scan_error(format!("{error:#}")),
        }
    }

    fn request_window_scan(&self) -> bool {
        if self.shutting_down.get() {
            return false;
        }

        if self.scan_in_flight.get() {
            self.scan_health.borrow_mut().skipped += 1;
            return true;
        }

        let sender = self.scan_request_sender.borrow();
        let Some(sender) = sender.as_ref() else {
            return false;
        };

        if sender.send(()).is_err() {
            return false;
        }

        self.scan_in_flight.set(true);
        let mut health = self.scan_health.borrow_mut();
        health.requested += 1;
        health.last_started = Some(Instant::now());
        true
    }

    fn apply_pending_scan_results(self: &Rc<Self>) {
        let latest = {
            let receiver = self.scan_result_receiver.borrow();
            let Some(receiver) = receiver.as_ref() else {
                return;
            };

            let mut latest = None;
            while let Ok(result) = receiver.try_recv() {
                latest = Some(result);
            }
            latest
        };

        let Some(result) = latest else {
            return;
        };

        self.scan_in_flight.set(false);
        self.finish_scan_health(&result);
        match result {
            Ok(windows) => self.apply_scan_windows(windows),
            Err(error) => self.apply_scan_error(error),
        }
    }

    fn finish_scan_health(&self, result: &WindowScanResult) {
        let now = Instant::now();
        let mut health = self.scan_health.borrow_mut();
        let duration = health
            .last_started
            .map(|started| now.saturating_duration_since(started));
        health.last_started = None;
        health.last_duration = duration;
        if let Some(duration) = duration {
            health.slowest_duration = Some(
                health
                    .slowest_duration
                    .map(|slowest| slowest.max(duration))
                    .unwrap_or(duration),
            );
        }

        match result {
            Ok(_) => {
                health.completed += 1;
                health.last_success = Some(now);
                health.last_error = None;
            }
            Err(error) => {
                health.failed += 1;
                health.last_error = Some(error.clone());
            }
        }
    }

    fn apply_scan_windows(self: &Rc<Self>, mut windows: Vec<EveWindow>) {
        self.ensure_client_order(&windows);
        self.sort_windows_by_client_order(&mut windows);
        self.last_windows.replace(windows.clone());
        self.status.set_text("Last scan complete");
        self.count.set_text(&format_client_count(windows.len()));
        self.last_scan_status
            .replace(format!("Complete - {} clients detected", windows.len()));
        self.empty.set_visible(windows.is_empty());
        self.sync_list(&windows);
        self.sync_cards(&windows);
    }

    fn apply_scan_error(&self, error: String) {
        tracing::warn!(error = %error, "scan failed");
        self.status.set_text("Scan failed; see logs");
        self.last_scan_status.replace(format!("Failed - {error}"));
    }

    fn schedule_preview_capture(&self) {
        if self.shutting_down.get() {
            return;
        }

        let preview = self.config.borrow().preview.clone();
        if !preview.enabled || self.preview_in_flight.get() {
            return;
        }

        let now = Instant::now();
        if self.preview_global_due.get().is_some_and(|due| due > now) {
            return;
        }

        let windows = self.last_windows.borrow();
        let global_fps_budget = preview_global_fps_budget(windows.len());
        let cards = self.cards.borrow();
        let next_due = self.preview_next_due.borrow();
        let candidate = windows.iter().find_map(|window| {
            let layout_key = window.layout_key();
            let card = cards.get(&layout_key)?;
            if preview.pause_minimized_clients && window.is_minimized {
                return None;
            }

            let fps = if window.is_active {
                if preview.pause_active_client {
                    return None;
                }
                preview.active_fps_when_hide_active
            } else if card.is_hovered() {
                preview.hover_fps
            } else {
                preview.inactive_fps
            };
            if fps == 0 || next_due.get(&layout_key).is_some_and(|due| *due > now) {
                return None;
            }

            let (target_width, target_height) = card.preview_size();
            Some((layout_key, window.xid, target_width, target_height, fps))
        });
        drop(next_due);
        drop(cards);
        drop(windows);

        let Some((layout_key, xid, target_width, target_height, fps)) = candidate else {
            return;
        };
        let sender = self.preview_request_sender.borrow();
        let Some(sender) = sender.as_ref() else {
            return;
        };

        let request = PreviewCaptureRequest {
            layout_key: layout_key.clone(),
            xid,
            target_width,
            target_height,
        };
        match sender.try_send(request) {
            Ok(()) => {
                self.preview_in_flight.set(true);
                self.preview_health.borrow_mut().requested += 1;
                self.preview_next_due.borrow_mut().insert(
                    layout_key,
                    now + Duration::from_millis(PreviewScheduler::frame_interval_ms(fps)),
                );
                self.preview_global_due
                    .set(Some(now + Duration::from_millis(1_000 / global_fps_budget)));
            }
            Err(mpsc::TrySendError::Full(_)) => {
                self.preview_health.borrow_mut().dropped += 1;
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                let mut health = self.preview_health.borrow_mut();
                health.failed += 1;
                health.last_error = Some("preview capture worker disconnected".to_string());
            }
        }
    }

    fn apply_pending_preview_frame(&self) {
        let result = {
            let receiver = self.preview_result_receiver.borrow();
            receiver
                .as_ref()
                .and_then(|receiver| receiver.try_recv().ok())
        };
        let Some((layout_key, result)) = result else {
            return;
        };

        self.preview_in_flight.set(false);
        match result {
            Ok(Some(frame)) => {
                let frame_bytes = frame.rgba.len();
                if let Some(card) = self.cards.borrow().get(&frame.layout_key) {
                    card.set_preview_frame(frame.width, frame.height, frame.rgba);
                }

                let mut health = self.preview_health.borrow_mut();
                health.completed += 1;
                health.total_capture_duration += frame.capture_duration;
                health.slowest_capture = Some(
                    health
                        .slowest_capture
                        .map(|slowest| slowest.max(frame.capture_duration))
                        .unwrap_or(frame.capture_duration),
                );
                health.last_source_pixels = frame.source_pixels;
                health.last_frame_bytes = frame_bytes;
                health.last_capture_path = Some(frame.capture_path);
                health.last_error = None;
                self.preview_failures.borrow_mut().remove(&layout_key);
            }
            Ok(None) => {
                self.preview_health.borrow_mut().unchanged += 1;
                self.preview_failures.borrow_mut().remove(&layout_key);
            }
            Err(error) => {
                let failures = {
                    let mut failures = self.preview_failures.borrow_mut();
                    let failures = failures.entry(layout_key.clone()).or_default();
                    *failures = failures.saturating_add(1);
                    *failures
                };
                self.preview_next_due
                    .borrow_mut()
                    .insert(layout_key, Instant::now() + preview_error_backoff(failures));
                let mut health = self.preview_health.borrow_mut();
                health.failed += 1;
                health.last_error = Some(error);
            }
        }
    }

    fn sync_list(self: &Rc<Self>, windows: &[EveWindow]) {
        let next_order = windows
            .iter()
            .map(EveWindow::layout_key)
            .collect::<Vec<_>>();
        let order_changed = *self.list_order.borrow() != next_order;

        if order_changed {
            self.rebuild_list(windows, next_order);
            return;
        }

        for (index, eve_window) in windows.iter().enumerate() {
            let layout_key = eve_window.layout_key();
            if let Some(row) = self.list_rows.borrow().get(&layout_key) {
                row.update(eve_window, index, windows.len());
            }
        }
    }

    fn rebuild_list(self: &Rc<Self>, windows: &[EveWindow], next_order: Vec<String>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }

        let mut rows = self.list_rows.borrow_mut();
        rows.clear();

        for (index, eve_window) in windows.iter().enumerate() {
            let layout_key = eve_window.layout_key();
            let row = self.client_row(eve_window, index, windows.len());
            self.list.append(row.widget());
            rows.insert(layout_key, row);
        }

        self.list_order.replace(next_order);
    }

    fn client_row(
        self: &Rc<Self>,
        eve_window: &EveWindow,
        index: usize,
        window_count: usize,
    ) -> ClientListRow {
        let row = gtk::ListBoxRow::new();
        row.set_activatable(true);

        let root = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        root.set_margin_top(10);
        root.set_margin_bottom(10);
        root.set_margin_start(12);
        root.set_margin_end(12);

        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);

        let name = gtk::Label::new(Some(&eve_window.character_name));
        name.set_xalign(0.0);
        name.add_css_class("heading");

        let secondary = gtk::Label::new(Some(&format_secondary(eve_window)));
        secondary.set_xalign(0.0);
        secondary.add_css_class("dim-label");
        secondary.set_wrap(true);

        text.append(&name);
        text.append(&secondary);

        let active = gtk::Label::new(Some(if eve_window.is_active { "Active" } else { "" }));
        active.add_css_class("accent");

        let reorder = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let move_up = gtk::Button::with_label("Up");
        move_up.set_sensitive(index > 0);
        let move_down = gtk::Button::with_label("Down");
        move_down.set_sensitive(index + 1 < window_count);
        reorder.append(&move_up);
        reorder.append(&move_down);

        let focus = gtk::Button::with_label("Focus");

        let layout_key = eve_window.layout_key();
        let move_up_key = layout_key.clone();
        let state = Rc::clone(self);
        move_up.connect_clicked(move |_| state.move_client_order(&move_up_key, OrderMove::Up));

        let move_down_key = layout_key;
        let state = Rc::clone(self);
        move_down
            .connect_clicked(move |_| state.move_client_order(&move_down_key, OrderMove::Down));

        let xid = Rc::new(Cell::new(eve_window.xid));
        let focus_xid = Rc::clone(&xid);
        let state = Rc::clone(self);
        focus.connect_clicked(move |_| state.focus_window(focus_xid.get()));

        root.append(&text);
        root.append(&active);
        root.append(&reorder);
        root.append(&focus);
        row.set_child(Some(&root));

        let activate_xid = Rc::clone(&xid);
        let state = Rc::clone(self);
        row.connect_activate(move |_| state.focus_window(activate_xid.get()));

        let row = ClientListRow {
            row,
            name,
            secondary,
            active,
            move_up,
            move_down,
            focus,
            xid,
        };
        row.update(eve_window, index, window_count);
        row
    }

    fn ensure_client_order(&self, windows: &[EveWindow]) {
        let mut config = self.config.borrow_mut();
        let mut changed = false;
        let mut known = config.client_order.iter().cloned().collect::<BTreeSet<_>>();

        for eve_window in windows {
            let layout_key = eve_window.layout_key();
            if known.insert(layout_key.clone()) {
                config.client_order.push(layout_key);
                changed = true;
            }
        }

        if changed {
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save client order");
            }
        }
    }

    fn sort_windows_by_client_order(&self, windows: &mut [EveWindow]) {
        let config = self.config.borrow();
        let order = config
            .client_order
            .iter()
            .enumerate()
            .map(|(index, key)| (key.as_str(), index))
            .collect::<BTreeMap<_, _>>();

        windows.sort_by_key(|window| {
            order
                .get(window.layout_key().as_str())
                .copied()
                .unwrap_or(usize::MAX)
        });
    }

    fn move_client_order(self: &Rc<Self>, layout_key: &str, direction: OrderMove) {
        if self.wm.is_none() {
            return;
        };

        let mut windows = self.cached_ordered_eve_windows();
        self.ensure_client_order(&windows);
        self.sort_windows_by_client_order(&mut windows);

        let mut visible_order = windows
            .iter()
            .map(EveWindow::layout_key)
            .collect::<Vec<_>>();
        let Some(index) = visible_order.iter().position(|key| key == layout_key) else {
            return;
        };

        let swap_index = match direction {
            OrderMove::Up if index > 0 => index - 1,
            OrderMove::Down if index + 1 < visible_order.len() => index + 1,
            _ => return,
        };
        visible_order.swap(index, swap_index);
        self.save_visible_client_order(visible_order);
        self.refresh();
    }

    fn save_visible_client_order(&self, visible_order: Vec<String>) {
        let mut config = self.config.borrow_mut();
        let visible = visible_order.iter().collect::<BTreeSet<_>>();
        let mut hidden_order = config
            .client_order
            .iter()
            .filter(|key| !visible.contains(key))
            .cloned()
            .collect::<Vec<_>>();

        config.client_order = visible_order;
        config.client_order.append(&mut hidden_order);

        if let Err(error) = config.save() {
            tracing::warn!(?error, "failed to save client order");
        }
    }

    fn reset_client_order(self: &Rc<Self>) {
        {
            let mut config = self.config.borrow_mut();
            config.client_order.clear();
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to reset client order");
            }
        }

        self.refresh();
    }

    fn run_hotkey_action(self: &Rc<Self>, action: HotkeyAction) {
        match action {
            HotkeyAction::Cycle(direction) => self.cycle_client(direction),
            HotkeyAction::ToggleCards => {
                let visible = self.config.borrow().show_cards;
                self.set_cards_visible(!visible);
            }
        }
    }

    fn run_hotkey_action_from_shortcut(self: &Rc<Self>, action: HotkeyAction) {
        if self.shortcut_context_active() {
            self.run_hotkey_action(action);
        } else {
            tracing::debug!(?action, "ignored hotkey outside FleetPeek/EVE context");
        }
    }

    fn shortcut_context_active(&self) -> bool {
        let Some(wm) = &self.wm else {
            return false;
        };

        let Ok(Some(active_xid)) = wm.get_active_window() else {
            return false;
        };

        if self
            .last_windows
            .borrow()
            .iter()
            .any(|window| window.xid == active_xid)
        {
            return true;
        }

        self.cards.borrow().values().any(|card| {
            self.card_window_xid(card)
                .map(|card_xid| card_xid == active_xid)
                .unwrap_or(false)
        })
    }

    fn action_for_key(
        &self,
        key: gtk::gdk::Key,
        modifiers: gtk::gdk::ModifierType,
    ) -> Option<HotkeyAction> {
        let config = self.config.borrow();
        if hotkey_matches(&config.hotkeys.cycle_next, key, modifiers) {
            return Some(HotkeyAction::Cycle(CycleDirection::Next));
        }
        if hotkey_matches(&config.hotkeys.cycle_previous, key, modifiers) {
            return Some(HotkeyAction::Cycle(CycleDirection::Previous));
        }
        if hotkey_matches(&config.hotkeys.toggle_cards, key, modifiers) {
            return Some(HotkeyAction::ToggleCards);
        }

        None
    }

    fn cycle_client(self: &Rc<Self>, direction: CycleDirection) {
        let windows = self.cached_ordered_eve_windows();

        if windows.is_empty() {
            return;
        }

        let active_index = windows
            .iter()
            .position(|window| window.is_active)
            .or_else(|| self.last_focused_client_index(&windows));
        let target_index = match (direction, active_index) {
            (CycleDirection::Next, Some(index)) => (index + 1) % windows.len(),
            (CycleDirection::Previous, Some(0)) => windows.len() - 1,
            (CycleDirection::Previous, Some(index)) => index - 1,
            (CycleDirection::Next, None) => 0,
            (CycleDirection::Previous, None) => windows.len() - 1,
        };

        self.focus_window(windows[target_index].xid);
    }

    fn last_focused_client_index(&self, windows: &[EveWindow]) -> Option<usize> {
        let last_key = self.last_focused_client.borrow();
        let last_key = last_key.as_deref()?;
        windows
            .iter()
            .position(|window| window.layout_key() == last_key)
    }

    fn ordered_eve_windows(&self) -> anyhow::Result<Vec<EveWindow>> {
        let Some(wm) = &self.wm else {
            return Ok(Vec::new());
        };

        let mut windows = wm.scan_eve_windows()?;
        self.ensure_client_order(&windows);
        self.sort_windows_by_client_order(&mut windows);
        Ok(windows)
    }

    fn cached_ordered_eve_windows(&self) -> Vec<EveWindow> {
        let windows = self.last_windows.borrow().clone();
        if !windows.is_empty() {
            return windows;
        }

        match self.ordered_eve_windows() {
            Ok(windows) => {
                self.last_windows.replace(windows.clone());
                windows
            }
            Err(error) => {
                tracing::warn!(?error, "failed to scan clients for cached snapshot");
                Vec::new()
            }
        }
    }

    fn sync_cards(self: &Rc<Self>, windows: &[EveWindow]) {
        if !self.config.borrow().show_cards {
            self.close_all_cards();
            return;
        }

        let mut cards = self.cards.borrow_mut();
        cards.retain(|key, card| {
            let keep = windows.iter().any(|window| window.layout_key() == *key);
            if !keep {
                self.save_single_card_position(card);
                card.close();
            }
            keep
        });

        for eve_window in windows {
            let layout_key = eve_window.layout_key();
            if let Some(card) = cards.get(&layout_key) {
                card.update(eve_window);
                continue;
            }

            let state = Rc::clone(self);
            let on_focus: Rc<dyn Fn(u32)> = Rc::new(move |xid| state.focus_window(xid));
            let card = ClientCard::new(
                &self.app,
                eve_window.clone(),
                &self.config.borrow(),
                on_focus,
            );
            let config = self.config.borrow();
            card.apply_settings(&config);
            drop(config);
            card.present();
            self.restore_card_window(&card, eve_window);
            cards.insert(layout_key, card);
        }
    }

    fn focus_window(&self, xid: u32) {
        if let Some(wm) = &self.wm {
            if let Some(window) = self
                .last_windows
                .borrow()
                .iter()
                .find(|window| window.xid == xid)
            {
                self.last_focused_client.replace(Some(window.layout_key()));
            }

            if let Err(error) = wm.focus_window(xid) {
                tracing::warn!(?error, xid, "failed to focus EVE window");
            }
            if self.config.borrow().minimize_inactive_clients {
                self.minimize_inactive_clients(xid);
            }
        }
    }

    fn minimize_inactive_clients(&self, active_xid: u32) {
        let Some(wm) = &self.wm else {
            return;
        };

        let windows = self.cached_ordered_eve_windows();

        for eve_window in windows {
            if eve_window.xid == active_xid || eve_window.is_minimized {
                continue;
            }

            if let Err(error) = wm.minimize_window(eve_window.xid) {
                tracing::debug!(
                    ?error,
                    xid = eve_window.xid,
                    character = %eve_window.character_name,
                    "failed to minimize inactive client"
                );
            }
        }
    }

    fn restore_card_window(&self, card: &ClientCard, eve_window: &EveWindow) {
        if self.wm.is_none() {
            return;
        }

        let title = card.title().to_string();
        let layout_key = card.layout_key().to_string();
        let position = self
            .config
            .borrow()
            .layout_positions
            .get(&layout_key)
            .map(|position| (position.x, position.y))
            .unwrap_or_else(|| default_card_position(eve_window.xid));
        let config = self.config.borrow();
        let safe_position =
            ensure_position_visible(position, config.card_width, config.card_height)
                .unwrap_or(position);
        drop(config);
        let always_on_top = self.config.borrow().always_on_top;

        if safe_position != position {
            let mut config = self.config.borrow_mut();
            config.layout_positions.insert(
                layout_key,
                SavedPosition {
                    x: safe_position.0,
                    y: safe_position.1,
                },
            );
            if let Err(error) = config.save() {
                tracing::debug!(?error, "failed to save monitor-safe card position");
            }
        }

        schedule_card_placement(
            title,
            safe_position,
            always_on_top,
            card.card_xid_handle(),
            0,
        );
    }

    fn save_card_positions(&self) {
        if self.wm.is_none() {
            return;
        }

        let mut config = self.config.borrow_mut();
        for card in self.cards.borrow().values() {
            if let Some(position) = self.card_position(card) {
                config.layout_positions.insert(
                    card.layout_key().to_string(),
                    SavedPosition {
                        x: position.0,
                        y: position.1,
                    },
                );
            }
        }

        if let Err(error) = config.save() {
            tracing::debug!(?error, "failed to save card positions");
        }
    }

    fn save_single_card_position(&self, card: &ClientCard) {
        let Some((x, y)) = self.card_position(card) else {
            return;
        };

        let mut config = self.config.borrow_mut();
        config
            .layout_positions
            .insert(card.layout_key().to_string(), SavedPosition { x, y });
        if let Err(error) = config.save() {
            tracing::debug!(?error, "failed to save card position");
        }
    }

    fn card_position(&self, card: &ClientCard) -> Option<(i32, i32)> {
        let wm = self.wm.as_ref()?;
        let card_xid = self.card_window_xid(card)?;
        match wm.window_position(card_xid) {
            Ok(position) => Some(position),
            Err(error) => {
                tracing::debug!(
                    ?error,
                    card_title = card.title(),
                    "cached card XID failed during position lookup"
                );
                card.clear_card_xid();
                let card_xid = self.card_window_xid(card)?;
                wm.window_position(card_xid).ok()
            }
        }
    }

    fn card_window_xid(&self, card: &ClientCard) -> Option<u32> {
        if let Some(xid) = card.card_xid() {
            return Some(xid);
        }

        let xid = self
            .wm
            .as_ref()?
            .find_window_by_title(card.title())
            .ok()??;
        card.set_card_xid(xid);
        Some(xid)
    }

    fn set_cards_always_on_top(&self, enabled: bool) {
        {
            let mut config = self.config.borrow_mut();
            config.always_on_top = enabled;
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save always-on-top setting");
            }
        }

        self.apply_card_window_state();
    }

    fn set_cards_visible(self: &Rc<Self>, enabled: bool) {
        {
            let mut config = self.config.borrow_mut();
            config.show_cards = enabled;
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save card visibility setting");
            }
        }

        if enabled {
            self.refresh();
        } else {
            self.close_all_cards();
        }
    }

    fn set_minimize_inactive_clients(&self, enabled: bool) {
        let mut config = self.config.borrow_mut();
        config.minimize_inactive_clients = enabled;
        if let Err(error) = config.save() {
            tracing::warn!(?error, "failed to save inactive-client minimize setting");
        }
    }

    fn update_preview_config(&self, update: impl FnOnce(&mut PreviewConfig)) {
        {
            let mut config = self.config.borrow_mut();
            update(&mut config.preview);
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save preview setting");
            }
        }

        self.preview_next_due.borrow_mut().clear();
        self.preview_failures.borrow_mut().clear();
        self.preview_global_due.set(None);
        self.apply_card_settings();
        if !self.config.borrow().preview.enabled {
            for card in self.cards.borrow().values() {
                card.clear_preview();
            }
        }
    }

    fn set_hotkey(&self, binding: HotkeyBinding, value: &str) {
        let mut config = self.config.borrow_mut();
        let value = value.trim().to_string();

        match binding {
            HotkeyBinding::CycleNext => config.hotkeys.cycle_next = value,
            HotkeyBinding::CyclePrevious => config.hotkeys.cycle_previous = value,
            HotkeyBinding::ToggleCards => config.hotkeys.toggle_cards = value,
        }

        if let Err(error) = config.save() {
            tracing::warn!(?error, "failed to save hotkey setting");
        }

        self.update_global_hotkeys(&config);
    }

    fn update_global_hotkeys(&self, config: &AppConfig) {
        let Ok(mut bindings) = self.global_hotkeys.lock() else {
            return;
        };

        *bindings = GlobalHotkeyBindings::from_config(config);
    }

    fn set_active_border_color(&self, color: String) {
        {
            let mut config = self.config.borrow_mut();
            config.active_border_color = color;
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save active border color");
            }

            reload_css(&self.css_provider, &config.active_border_color);
        }
    }

    fn set_card_width(&self, width: i32) {
        let width = width.max(160);
        {
            let mut config = self.config.borrow_mut();
            config.card_width = width;
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save card width");
            }
        }
        self.apply_card_size();
    }

    fn set_card_height(&self, height: i32) {
        let height = height.max(56);
        {
            let mut config = self.config.borrow_mut();
            config.card_height = height;
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save card height");
            }
        }
        self.apply_card_size();
    }

    fn set_card_opacity(&self, opacity: f64) {
        {
            let mut config = self.config.borrow_mut();
            config.card_opacity = opacity.clamp(0.35, 1.0);
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save card opacity");
            }
        }
        self.apply_card_settings();
    }

    fn set_card_display_mode(&self, mode: &str) {
        let mode = if mode == "compact" {
            "compact"
        } else {
            "detailed"
        };

        {
            let mut config = self.config.borrow_mut();
            config.card_display_mode = mode.to_string();
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save card display mode");
            }
        }
        self.apply_card_settings();
    }

    fn set_scan_interval(self: &Rc<Self>, scan_interval_ms: u64) {
        let scan_interval_ms = scan_interval_ms.max(500);
        {
            let mut config = self.config.borrow_mut();
            config.scan_interval_ms = scan_interval_ms;
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save scan interval");
            }
        }
        self.restart_scan_timer();
    }

    fn set_logging_enabled(&self, enabled: bool) {
        {
            let mut config = self.config.borrow_mut();
            config.logging_enabled = enabled;
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save logging setting");
            }
        }

        logging::set_enabled(enabled);
        tracing::info!(enabled, "file logging setting changed");
    }

    fn set_log_retention_days(&self, days: u64) {
        let days = match days {
            1 | 7 | 15 | 30 => days,
            _ => 7,
        };

        {
            let mut config = self.config.borrow_mut();
            config.log_retention_days = days;
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to save log retention setting");
            }
        }

        if let Err(error) = logging::cleanup_old_logs(days) {
            tracing::warn!(?error, days, "failed to clean old log files");
        }
    }

    fn reset_card_positions(self: &Rc<Self>) {
        self.save_card_positions();

        {
            let mut config = self.config.borrow_mut();
            config.layout_positions.clear();
            if let Err(error) = config.save() {
                tracing::warn!(?error, "failed to reset card positions");
            }
        }

        let windows = self.cached_ordered_eve_windows();

        for eve_window in &windows {
            if let Some(card) = self.cards.borrow().get(&eve_window.layout_key()) {
                let position = default_card_position(eve_window.xid);
                schedule_card_placement(
                    card.title().to_string(),
                    position,
                    self.config.borrow().always_on_top,
                    card.card_xid_handle(),
                    0,
                );
            }
        }
    }

    fn apply_card_size(&self) {
        let config = self.config.borrow();
        for card in self.cards.borrow().values() {
            card.apply_settings(&config);
        }
    }

    fn apply_card_settings(&self) {
        let config = self.config.borrow();
        for card in self.cards.borrow().values() {
            card.apply_settings(&config);
        }
    }

    fn restart_scan_timer(self: &Rc<Self>) {
        if self.shutting_down.get() {
            return;
        }

        if let Some(source) = self.scan_source.borrow_mut().take() {
            source.remove();
        }

        let interval = self.config.borrow().scan_interval_ms;
        let timer_state = Rc::clone(self);
        let source = gtk::glib::timeout_add_local(Duration::from_millis(interval), move || {
            if timer_state.shutting_down.get() {
                return gtk::glib::ControlFlow::Break;
            }

            timer_state.refresh();
            gtk::glib::ControlFlow::Continue
        });
        *self.scan_source.borrow_mut() = Some(source);
    }

    fn apply_card_window_state(&self) {
        let Some(wm) = &self.wm else {
            return;
        };

        let always_on_top = self.config.borrow().always_on_top;
        for card in self.cards.borrow().values() {
            let Some(card_xid) = self.card_window_xid(card) else {
                continue;
            };
            if let Err(error) = wm.set_always_on_top(card_xid, always_on_top) {
                tracing::debug!(?error, eve_xid = card.xid(), "cached card XID failed");
                card.clear_card_xid();
                let Some(card_xid) = self.card_window_xid(card) else {
                    continue;
                };
                if let Err(error) = wm.set_always_on_top(card_xid, always_on_top) {
                    tracing::debug!(
                        ?error,
                        eve_xid = card.xid(),
                        "failed to apply card window state"
                    );
                }
            }
        }
    }

    fn close_all_cards(&self) {
        if self.cards.borrow().is_empty() {
            return;
        }

        self.save_card_positions();
        for card in self.cards.borrow().values() {
            card.close();
        }
        self.cards.borrow_mut().clear();
    }

    fn shutdown(&self) {
        if self.shutting_down.replace(true) {
            return;
        }

        self.close_all_cards();

        let settings_window = self.settings_window.borrow_mut().take();
        if let Some(window) = settings_window {
            window.close();
        }
        let diagnostics_window = self.diagnostics_window.borrow_mut().take();
        if let Some(window) = diagnostics_window {
            window.close();
        }
        let help_window = self.help_window.borrow_mut().take();
        if let Some(window) = help_window {
            window.close();
        }

        if let Some(source) = self.scan_source.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.poll_source.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.hotkey_source.borrow_mut().take() {
            source.remove();
        }

        self.scan_request_sender.borrow_mut().take();
        self.preview_request_sender.borrow_mut().take();
        self.scan_result_receiver.borrow_mut().take();
        self.preview_result_receiver.borrow_mut().take();
        self.scan_in_flight.set(false);
        self.preview_in_flight.set(false);
        self.preview_next_due.borrow_mut().clear();
        self.preview_failures.borrow_mut().clear();
        self.preview_global_due.set(None);

        self.app.quit();
    }
}

impl ClientListRow {
    fn widget(&self) -> &gtk::ListBoxRow {
        &self.row
    }

    fn update(&self, eve_window: &EveWindow, index: usize, window_count: usize) {
        self.xid.set(eve_window.xid);
        self.name.set_text(&eve_window.character_name);
        self.secondary.set_text(&format_secondary(eve_window));
        self.active
            .set_text(if eve_window.is_active { "Active" } else { "" });
        self.move_up.set_sensitive(index > 0);
        self.move_down.set_sensitive(index + 1 < window_count);

        if eve_window.is_active {
            self.row.add_css_class("active-row");
            self.focus.set_label("Focused");
            self.focus.set_sensitive(false);
        } else {
            self.row.remove_css_class("active-row");
            self.focus.set_label("Focus");
            self.focus.set_sensitive(true);
        }
    }
}

impl ScanHealth {
    fn diagnostics_text(&self) -> String {
        let mut output = String::new();
        output.push_str(&format!("Requests sent: {}\n", self.requested));
        output.push_str(&format!("Requests skipped: {}\n", self.skipped));
        output.push_str(&format!("Successful scans: {}\n", self.completed));
        output.push_str(&format!("Failed scans: {}\n", self.failed));
        output.push_str(&format!(
            "Last duration: {}\n",
            format_optional_duration(self.last_duration)
        ));
        output.push_str(&format!(
            "Slowest duration: {}\n",
            format_optional_duration(self.slowest_duration)
        ));
        output.push_str(&format!(
            "Last success age: {}\n",
            self.last_success
                .map(|instant| format_duration(instant.elapsed()))
                .unwrap_or_else(|| "Never".to_string())
        ));
        output.push_str(&format!(
            "In-flight age: {}\n",
            self.last_started
                .map(|instant| format_duration(instant.elapsed()))
                .unwrap_or_else(|| "None".to_string())
        ));
        output.push_str(&format!(
            "Last error: {}\n\n",
            self.last_error.as_deref().unwrap_or("None")
        ));
        output
    }
}

impl PreviewHealth {
    fn diagnostics_text(&self, client_count: usize) -> String {
        let average = if self.completed == 0 {
            None
        } else {
            Some(self.total_capture_duration / self.completed as u32)
        };
        let latency_within_budget =
            average.is_none_or(|duration| duration <= PREVIEW_CAPTURE_LATENCY_BUDGET);

        let mut output = String::new();
        output.push_str(&format!(
            "Current global capture budget: {} FPS\n",
            preview_global_fps_budget(client_count)
        ));
        output.push_str("Fleet budgets: 5 clients=5 FPS, 10 clients=4 FPS, 15+=3 FPS\n");
        output.push_str(&format!("Requests sent: {}\n", self.requested));
        output.push_str(&format!("Frames completed: {}\n", self.completed));
        output.push_str(&format!("Unchanged frames skipped: {}\n", self.unchanged));
        output.push_str(&format!("Requests dropped: {}\n", self.dropped));
        output.push_str(&format!("Capture failures: {}\n", self.failed));
        output.push_str(&format!(
            "Average capture: {}\n",
            format_optional_duration(average)
        ));
        output.push_str(&format!(
            "Slowest capture: {}\n",
            format_optional_duration(self.slowest_capture)
        ));
        output.push_str(&format!("Latency budget met: {}\n", latency_within_budget));
        output.push_str(&format!(
            "Last source pixels: {}\n",
            self.last_source_pixels
        ));
        output.push_str(&format!(
            "Last rendered frame: {} KiB\n",
            self.last_frame_bytes / 1024
        ));
        output.push_str(&format!(
            "Last capture path: {}\n",
            self.last_capture_path.unwrap_or("None")
        ));
        output.push_str(&format!(
            "Last error: {}\n\n",
            self.last_error.as_deref().unwrap_or("None")
        ));
        output
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.save_card_positions();
        if let Err(error) = self.config.borrow().save() {
            tracing::warn!(?error, "failed to save layout");
        }
    }
}

fn format_secondary(eve_window: &EveWindow) -> String {
    let pid = eve_window
        .pid
        .map(|pid| format!("PID {pid}"))
        .unwrap_or_else(|| "PID unknown".to_string());
    let minimized = if eve_window.is_minimized {
        "Minimized"
    } else {
        "Visible"
    };

    format!("{} - {} - XID {}", eve_window.raw_title, pid, minimized)
}

fn display_config_value(value: &str) -> &str {
    if value.trim().is_empty() {
        "Not set"
    } else {
        value
    }
}

fn format_optional_duration(duration: Option<Duration>) -> String {
    duration
        .map(format_duration)
        .unwrap_or_else(|| "Unknown".to_string())
}

fn format_duration(duration: Duration) -> String {
    if duration.as_secs() == 0 {
        format!("{} ms", duration.as_millis())
    } else {
        format!("{:.2} s", duration.as_secs_f64())
    }
}

fn help_text() -> &'static str {
    "FleetPeek Help

Hotkeys

Configure hotkeys in Settings > Hotkeys. Click an entry, press the key combination you want, and FleetPeek will save it immediately.

Supported examples:

  .              single printable key
  Ctrl+.         Control plus period
  Alt+F1         Alt plus a function key
  Shift+F2       Shift plus a function key
  Super+Space    Super/Windows key plus Space
  Ctrl+Alt+N     multiple modifiers plus a key

Supported modifiers:

  Ctrl / Control
  Alt
  Shift
  Super / Meta / Win / Windows

Clearing hotkeys:

  Use the Clear button beside an individual hotkey, or focus the hotkey field and press Backspace, Delete, or Escape.

Runtime behavior:

  Global hotkeys only run when an EVE client or FleetPeek card is active. This keeps FleetPeek from cycling clients while you are typing or working in another application.

  FleetPeek replays grabbed keys back to the desktop, so a hotkey such as . can still type a period in other applications.

Diagnostics:

  Use Diagnostics to see detected clients, ignored EVE-ish windows, config/log paths, hotkey grab status, and duplicate hotkey warnings. Copy diagnostics when reporting bugs."
}

fn hotkey_settings_status(config: &AppConfig) -> String {
    let mut messages = Vec::new();

    for (name, value) in hotkey_binding_values(config) {
        if value.trim().is_empty() {
            continue;
        }
        if parse_hotkey_spec(value).is_none() {
            messages.push(format!("{name} is not a recognized hotkey."));
        }
    }

    if let Some(conflicts) = hotkey_conflict_summary(config) {
        messages.push(format!("Duplicate hotkeys: {conflicts}."));
    }

    if messages.is_empty() {
        "Hotkeys look valid. Global grab status is available in Diagnostics.".to_string()
    } else {
        messages.join(" ")
    }
}

fn hotkey_conflict_summary(config: &AppConfig) -> Option<String> {
    let mut seen: BTreeMap<String, Vec<&'static str>> = BTreeMap::new();
    for (name, value) in hotkey_binding_values(config) {
        let Some(spec) = parse_hotkey_spec(value) else {
            continue;
        };
        let key = format!("{}:{}", spec.keysym, u16::from(spec.modifiers));
        seen.entry(key).or_default().push(name);
    }

    let conflicts = seen
        .values()
        .filter(|names| names.len() > 1)
        .map(|names| names.join(" / "))
        .collect::<Vec<_>>();

    if conflicts.is_empty() {
        None
    } else {
        Some(conflicts.join(", "))
    }
}

fn hotkey_binding_values(config: &AppConfig) -> [(&'static str, &str); 3] {
    [
        ("Cycle next", config.hotkeys.cycle_next.as_str()),
        ("Cycle previous", config.hotkeys.cycle_previous.as_str()),
        ("Toggle cards", config.hotkeys.toggle_cards.as_str()),
    ]
}

fn settings_grid() -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.set_column_spacing(12);
    grid.set_row_spacing(10);
    grid.set_margin_top(12);
    grid.set_margin_bottom(12);
    grid.set_margin_start(12);
    grid.set_margin_end(12);
    grid
}

fn settings_tab_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("settings-tab-label");
    label
}

fn hotkey_entry(value: &str) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_text(value);
    entry.set_editable(false);
    entry.set_placeholder_text(Some("Press shortcut"));
    entry
}

fn install_hotkey_capture(entry: &gtk::Entry, state: Rc<State>, binding: HotkeyBinding) {
    let controller = gtk::EventControllerKey::new();
    let capture_entry = entry.clone();
    controller.connect_key_pressed(move |_, key, _, modifiers| {
        if is_clear_hotkey_key(key) {
            capture_entry.set_text("");
            state.set_hotkey(binding, "");
            return gtk::glib::Propagation::Stop;
        }

        let Some(hotkey) = hotkey_string_from_event(key, modifiers) else {
            return gtk::glib::Propagation::Stop;
        };

        capture_entry.set_text(&hotkey);
        state.set_hotkey(binding, &hotkey);
        gtk::glib::Propagation::Stop
    });
    entry.add_controller(controller);
}

fn install_hotkey_controller(window: &gtk::ApplicationWindow, state: Rc<State>) {
    let controller = gtk::EventControllerKey::new();
    controller.connect_key_pressed(move |_, key, _, modifiers| {
        let Some(action) = state.action_for_key(key, modifiers) else {
            return gtk::glib::Propagation::Proceed;
        };

        state.run_hotkey_action_from_shortcut(action);
        gtk::glib::Propagation::Stop
    });
    window.add_controller(controller);
}

impl GlobalHotkeyBindings {
    fn from_config(config: &AppConfig) -> Self {
        Self {
            cycle_next: config.hotkeys.cycle_next.clone(),
            cycle_previous: config.hotkeys.cycle_previous.clone(),
            toggle_cards: config.hotkeys.toggle_cards.clone(),
        }
    }

    fn action_for_event(&self, keysym: u32, modifiers: ModMask) -> Option<HotkeyAction> {
        if hotkey_spec_matches(&self.cycle_next, keysym, modifiers) {
            return Some(HotkeyAction::Cycle(CycleDirection::Next));
        }
        if hotkey_spec_matches(&self.cycle_previous, keysym, modifiers) {
            return Some(HotkeyAction::Cycle(CycleDirection::Previous));
        }
        if hotkey_spec_matches(&self.toggle_cards, keysym, modifiers) {
            return Some(HotkeyAction::ToggleCards);
        }

        None
    }
}

fn start_window_scan_worker() -> (mpsc::Sender<()>, mpsc::Receiver<WindowScanResult>) {
    let (request_sender, request_receiver) = mpsc::channel();
    let (result_sender, result_receiver) = mpsc::channel();

    thread::spawn(move || {
        let mut wm = X11WindowManager::connect();

        while request_receiver.recv().is_ok() {
            while request_receiver.try_recv().is_ok() {}

            let result = match wm.as_ref() {
                Ok(wm) => wm.scan_eve_windows().map_err(|error| format!("{error:#}")),
                Err(error) => Err(format!("{error:#}")),
            };

            if result.is_err() {
                wm = X11WindowManager::connect();
            }

            if result_sender.send(result).is_err() {
                break;
            }
        }
    });

    (request_sender, result_receiver)
}

fn start_preview_capture_worker() -> (
    mpsc::SyncSender<PreviewCaptureRequest>,
    mpsc::Receiver<PreviewCaptureResult>,
) {
    let (request_sender, request_receiver) = mpsc::sync_channel::<PreviewCaptureRequest>(1);
    let (result_sender, result_receiver) = mpsc::channel();

    thread::spawn(move || {
        let mut capture = X11PreviewCapture::connect();

        while let Ok(request) = request_receiver.recv() {
            let layout_key = request.layout_key.clone();
            let result = match capture.as_mut() {
                Ok(capture) => capture
                    .capture(request)
                    .map_err(|error| format!("{error:#}")),
                Err(error) => Err(format!("{error:#}")),
            };

            if result.is_err() {
                capture = X11PreviewCapture::connect();
            }
            if result_sender.send((layout_key, result)).is_err() {
                break;
            }
        }
    });

    (request_sender, result_receiver)
}

fn run_global_hotkey_listener(
    bindings: Arc<Mutex<GlobalHotkeyBindings>>,
    status: Arc<Mutex<HotkeyRuntimeStatus>>,
    sender: mpsc::Sender<HotkeyAction>,
) -> anyhow::Result<()> {
    let (conn, screen_num) = RustConnection::connect(None)?;
    let root = conn.setup().roots[screen_num].root;
    let mut grabbed = Vec::new();
    let mut active_bindings = GlobalHotkeyBindings::default();

    loop {
        let current_bindings = bindings
            .lock()
            .map_err(|_| anyhow::anyhow!("global hotkey bindings lock poisoned"))?
            .clone();
        if current_bindings != active_bindings {
            let grab_status =
                rebuild_global_hotkey_grabs(&conn, root, &current_bindings, &grabbed)?;
            grabbed = grab_status.grabbed;
            update_hotkey_status(
                &status,
                HotkeyRuntimeStatus {
                    message: if grab_status.failed == 0 {
                        "Active".to_string()
                    } else {
                        "Active with grab conflicts".to_string()
                    },
                    grabbed: grabbed.len(),
                    failed: grab_status.failed,
                    grabbed_bindings: grab_status.grabbed_bindings,
                    failed_bindings: grab_status.failed_bindings,
                },
            );
            active_bindings = current_bindings;
        }

        let Some(event) = conn.poll_for_event()? else {
            thread::sleep(Duration::from_millis(25));
            continue;
        };

        if let Event::KeyPress(event) = event {
            let Some(keysym) = keysym_for_keycode(&conn, event.detail)? else {
                continue;
            };

            let Ok(bindings) = bindings.lock() else {
                continue;
            };
            let Some(action) =
                bindings.action_for_event(keysym, ModMask::from(u16::from(event.state)))
            else {
                continue;
            };

            if sender.send(action).is_err() {
                return Ok(());
            }
            let _ = conn.allow_events(Allow::REPLAY_KEYBOARD, event.time);
            let _ = conn.flush();
        }
    }
}

struct HotkeyGrabStatus {
    grabbed: Vec<(Keycode, ModMask)>,
    failed: usize,
    grabbed_bindings: Vec<String>,
    failed_bindings: Vec<String>,
}

fn rebuild_global_hotkey_grabs(
    conn: &RustConnection,
    root: u32,
    bindings: &GlobalHotkeyBindings,
    grabbed: &[(Keycode, ModMask)],
) -> anyhow::Result<HotkeyGrabStatus> {
    for (keycode, modifiers) in grabbed {
        let _ = conn.ungrab_key(*keycode, root, *modifiers);
    }

    let specs = [
        ("Cycle next", bindings.cycle_next.as_str()),
        ("Cycle previous", bindings.cycle_previous.as_str()),
        ("Toggle cards", bindings.toggle_cards.as_str()),
    ];

    let mut grabbed = Vec::new();
    let mut failed = 0;
    let mut grabbed_bindings = BTreeSet::new();
    let mut failed_bindings = BTreeSet::new();
    for (name, binding) in specs {
        let Some(spec) = parse_hotkey_spec(binding) else {
            continue;
        };

        let mut binding_grabbed = false;
        let mut binding_failed = false;
        for keycode in keycodes_for_keysym(conn, spec.keysym)? {
            for modifiers in grab_modifier_variants(spec.modifiers) {
                if grabbed.contains(&(keycode, modifiers)) {
                    continue;
                }

                if let Err(error) = conn.grab_key(
                    false,
                    root,
                    modifiers,
                    keycode,
                    GrabMode::ASYNC,
                    GrabMode::SYNC,
                ) {
                    tracing::warn!(
                        ?error,
                        keycode,
                        keysym = spec.keysym,
                        "failed to grab global hotkey"
                    );
                    failed += 1;
                    binding_failed = true;
                    continue;
                }

                grabbed.push((keycode, modifiers));
                binding_grabbed = true;
            }
        }
        if binding_grabbed {
            grabbed_bindings.insert(format!("{name}: {binding}"));
        }
        if binding_failed {
            failed_bindings.insert(format!("{name}: {binding}"));
        }
    }

    conn.flush()?;
    Ok(HotkeyGrabStatus {
        grabbed,
        failed,
        grabbed_bindings: grabbed_bindings.into_iter().collect(),
        failed_bindings: failed_bindings.into_iter().collect(),
    })
}

fn update_hotkey_status(status: &Arc<Mutex<HotkeyRuntimeStatus>>, next: HotkeyRuntimeStatus) {
    if let Ok(mut status) = status.lock() {
        *status = next;
    }
}

fn keycodes_for_keysym(conn: &RustConnection, keysym: u32) -> anyhow::Result<Vec<Keycode>> {
    let setup = conn.setup();
    let first = setup.min_keycode;
    let count = setup.max_keycode - setup.min_keycode + 1;
    let mapping = conn.get_keyboard_mapping(first, count)?.reply()?;
    let per_keycode = usize::from(mapping.keysyms_per_keycode);
    let mut keycodes = Vec::new();

    for (index, keysyms) in mapping.keysyms.chunks(per_keycode).enumerate() {
        if keysyms.contains(&keysym) {
            keycodes.push(first + index as u8);
        }
    }

    Ok(keycodes)
}

fn keysym_for_keycode(conn: &RustConnection, keycode: Keycode) -> anyhow::Result<Option<u32>> {
    let mapping = conn.get_keyboard_mapping(keycode, 1)?.reply()?;
    Ok(mapping.keysyms.into_iter().find(|keysym| *keysym != 0))
}

fn hotkey_string_from_event(
    key: gtk::gdk::Key,
    modifiers: gtk::gdk::ModifierType,
) -> Option<String> {
    let key_label = hotkey_key_label(key)?;
    let mut parts = Vec::new();

    if modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        parts.push("Ctrl".to_string());
    }
    if modifiers.contains(gtk::gdk::ModifierType::ALT_MASK) {
        parts.push("Alt".to_string());
    }
    if modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
        parts.push("Shift".to_string());
    }
    if modifiers.contains(gtk::gdk::ModifierType::SUPER_MASK)
        || modifiers.contains(gtk::gdk::ModifierType::META_MASK)
    {
        parts.push("Super".to_string());
    }

    parts.push(key_label);
    Some(parts.join("+"))
}

fn hotkey_key_label(key: gtk::gdk::Key) -> Option<String> {
    let name = key.name().map(|name| name.to_string()).unwrap_or_default();
    let normalized_name = normalize_hotkey_part(&name);
    if matches!(
        normalized_name.as_str(),
        "shiftl"
            | "shiftr"
            | "controll"
            | "controlr"
            | "altl"
            | "altr"
            | "superl"
            | "superr"
            | "metal"
            | "metar"
            | "isolevel3shift"
    ) {
        return None;
    }

    if let Some(character) = key.to_unicode() {
        if !character.is_control() && character != '+' && !character.is_whitespace() {
            return Some(character.to_string());
        }
    }

    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn is_clear_hotkey_key(key: gtk::gdk::Key) -> bool {
    key.name()
        .map(|name| {
            matches!(
                normalize_hotkey_part(&name).as_str(),
                "backspace" | "delete" | "escape"
            )
        })
        .unwrap_or(false)
}

fn parse_hotkey_spec(binding: &str) -> Option<HotkeySpec> {
    let mut modifiers = ModMask::from(0_u16);
    let mut key = None;

    for part in binding.split('+') {
        let normalized = normalize_hotkey_part(part);
        if normalized.is_empty() {
            continue;
        }

        match normalized.as_str() {
            "ctrl" | "control" => modifiers |= ModMask::CONTROL,
            "alt" => modifiers |= ModMask::M1,
            "shift" => modifiers |= ModMask::SHIFT,
            "super" | "meta" | "win" | "windows" => modifiers |= ModMask::M4,
            _ => key = Some(part.trim().to_string()),
        }
    }

    let keysym = binding_key_to_keysym(&key?)?;
    Some(HotkeySpec { keysym, modifiers })
}

fn hotkey_spec_matches(binding: &str, keysym: u32, modifiers: ModMask) -> bool {
    let Some(spec) = parse_hotkey_spec(binding) else {
        return false;
    };

    spec.keysym == keysym && normalize_x11_modifiers(modifiers) == spec.modifiers
}

fn hotkey_matches(binding: &str, key: gtk::gdk::Key, modifiers: gtk::gdk::ModifierType) -> bool {
    let Some(spec) = parse_hotkey_spec(binding) else {
        return false;
    };

    key_to_keysym(key) == Some(spec.keysym) && gdk_modifiers_to_modmask(modifiers) == spec.modifiers
}

fn binding_key_to_keysym(key: &str) -> Option<u32> {
    if key.chars().count() == 1 {
        return key.chars().next().map(u32::from);
    }

    gtk::gdk::Key::from_name(key).map(|key| key.into_glib())
}

fn key_to_keysym(key: gtk::gdk::Key) -> Option<u32> {
    key.to_unicode()
        .map(u32::from)
        .or_else(|| Some(key.into_glib()))
}

fn normalize_hotkey_part(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .replace(' ', "")
        .replace('_', "")
        .replace('-', "")
}

fn normalize_x11_modifiers(modifiers: ModMask) -> ModMask {
    let mut normalized = ModMask::from(0_u16);
    if modmask_contains(modifiers, ModMask::SHIFT) {
        normalized |= ModMask::SHIFT;
    }
    if modmask_contains(modifiers, ModMask::CONTROL) {
        normalized |= ModMask::CONTROL;
    }
    if modmask_contains(modifiers, ModMask::M1) {
        normalized |= ModMask::M1;
    }
    if modmask_contains(modifiers, ModMask::M4) {
        normalized |= ModMask::M4;
    }
    normalized
}

fn gdk_modifiers_to_modmask(modifiers: gtk::gdk::ModifierType) -> ModMask {
    let mut mask = ModMask::from(0_u16);
    if modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
        mask |= ModMask::SHIFT;
    }
    if modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        mask |= ModMask::CONTROL;
    }
    if modifiers.contains(gtk::gdk::ModifierType::ALT_MASK) {
        mask |= ModMask::M1;
    }
    if modifiers.contains(gtk::gdk::ModifierType::SUPER_MASK)
        || modifiers.contains(gtk::gdk::ModifierType::META_MASK)
    {
        mask |= ModMask::M4;
    }
    mask
}

fn grab_modifier_variants(modifiers: ModMask) -> [ModMask; 4] {
    [
        modifiers,
        modifiers | ModMask::LOCK,
        modifiers | ModMask::M2,
        modifiers | ModMask::LOCK | ModMask::M2,
    ]
}

fn modmask_contains(mask: ModMask, flag: ModMask) -> bool {
    u16::from(mask) & u16::from(flag) != 0
}

fn format_client_count(count: usize) -> String {
    match count {
        0 => "No clients detected".to_string(),
        1 => "1 client detected".to_string(),
        count => format!("{count} clients detected"),
    }
}

fn default_card_position(xid: u32) -> (i32, i32) {
    let offset = (xid % 8) as i32 * 28;
    (48 + offset, 96 + offset)
}

fn ensure_position_visible(position: (i32, i32), width: i32, height: i32) -> Option<(i32, i32)> {
    let display = gtk::gdk::Display::default()?;
    let monitors = display.monitors();
    let mut fallback = None;

    for index in 0..monitors.n_items() {
        let Some(item) = monitors.item(index) else {
            continue;
        };
        let Ok(monitor) = item.downcast::<gtk::gdk::Monitor>() else {
            continue;
        };

        let geometry = monitor.geometry();
        let margin = 12;
        let min_x = geometry.x() + margin;
        let min_y = geometry.y() + margin;
        let max_x = (geometry.x() + geometry.width() - width - margin).max(min_x);
        let max_y = (geometry.y() + geometry.height() - height - margin).max(min_y);

        if fallback.is_none() {
            fallback = Some((min_x, min_y));
        }

        let visible_x =
            position.0 + width > geometry.x() && position.0 < geometry.x() + geometry.width();
        let visible_y =
            position.1 + height > geometry.y() && position.1 < geometry.y() + geometry.height();
        if visible_x && visible_y {
            return Some((
                position.0.clamp(min_x, max_x),
                position.1.clamp(min_y, max_y),
            ));
        }
    }

    fallback
}

fn schedule_card_placement(
    title: String,
    position: (i32, i32),
    always_on_top: bool,
    card_xid: Rc<Cell<Option<u32>>>,
    attempt: u8,
) {
    gtk::glib::timeout_add_local_once(Duration::from_millis(100), move || {
        match X11WindowManager::connect() {
            Ok(wm) => match wm.find_window_by_title(&title) {
                Ok(Some(found_xid)) => {
                    card_xid.set(Some(found_xid));
                    if let Err(error) = wm.move_window(found_xid, position.0, position.1) {
                        tracing::debug!(?error, "failed to restore card position");
                    }
                    if let Err(error) = wm.set_always_on_top(found_xid, always_on_top) {
                        tracing::debug!(?error, "failed to set card always-on-top");
                    }
                }
                Ok(None) if attempt < 20 => {
                    schedule_card_placement(title, position, always_on_top, card_xid, attempt + 1);
                }
                Ok(None) => tracing::debug!(title, "card window not found"),
                Err(error) => tracing::debug!(?error, "failed to find card window"),
            },
            Err(error) => tracing::debug!(?error, "failed to reconnect to X11 for card placement"),
        }
    });
}

fn parse_config_color(color: &str) -> gtk::gdk::RGBA {
    gtk::gdk::RGBA::parse(color).unwrap_or(gtk::gdk::RGBA::new(0.22, 1.0, 0.08, 1.0))
}

fn rgba_to_css(color: &gtk::gdk::RGBA) -> String {
    format!(
        "rgba({:.0}, {:.0}, {:.0}, {:.3})",
        color.red() * 255.0,
        color.green() * 255.0,
        color.blue() * 255.0,
        color.alpha()
    )
}

fn install_css(active_border_color: &str) -> gtk::CssProvider {
    let provider = gtk::CssProvider::new();
    reload_css(&provider, active_border_color);

    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    provider
}

fn reload_css(provider: &gtk::CssProvider, active_border_color: &str) {
    let active_border_color = if gtk::gdk::RGBA::parse(active_border_color).is_ok() {
        active_border_color
    } else {
        "#39ff14"
    };

    let css = "
        .client-card {
            background: rgba(18, 20, 24, 0.92);
            border: 2px solid rgba(255, 255, 255, 0.24);
            border-radius: 8px;
            padding: 8px;
            box-shadow: 0 8px 24px rgba(0, 0, 0, 0.34);
        }
        .client-card.active {
            border-color: ACTIVE_BORDER_COLOR;
        }
        .client-card.preview {
            background: #000;
            border-color: transparent;
            padding: 0;
        }
        .client-card.preview.active {
            border-color: ACTIVE_BORDER_COLOR;
        }
        .preview-character-name {
            background: rgba(0, 0, 0, 0.72);
            color: #fff;
            font-weight: 700;
            padding: 4px 7px;
            border-radius: 4px;
        }
        .accent {
            color: @accent_color;
            font-weight: 700;
        }
        row.active-row {
            border-left: 3px solid @accent_color;
        }
        notebook.settings-tabs {
            border: 1px solid rgba(255, 255, 255, 0.16);
            border-radius: 8px;
            background: rgba(255, 255, 255, 0.035);
        }
        notebook.settings-tabs > header {
            background: rgba(255, 255, 255, 0.06);
            border-bottom: 1px solid rgba(255, 255, 255, 0.16);
            padding: 6px 6px 0 6px;
        }
        notebook.settings-tabs > header tab {
            margin: 0 4px;
            padding: 10px 16px;
            border: 1px solid transparent;
            border-bottom: 3px solid transparent;
            border-radius: 8px 8px 0 0;
            background: rgba(255, 255, 255, 0.06);
        }
        notebook.settings-tabs > header tab:hover {
            background: rgba(255, 255, 255, 0.1);
        }
        notebook.settings-tabs > header tab:checked {
            background: rgba(255, 255, 255, 0.14);
            border-color: rgba(255, 255, 255, 0.2);
            border-bottom-color: @accent_color;
        }
        notebook.settings-tabs > header tab:checked .settings-tab-label {
            color: @accent_color;
        }
        .settings-tab-label {
            font-weight: 700;
        }
        "
    .replace("ACTIVE_BORDER_COLOR", active_border_color);

    provider.load_from_data(&css);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_budget_tightens_for_larger_fleets() {
        assert_eq!(preview_global_fps_budget(5), 5);
        assert_eq!(preview_global_fps_budget(6), 4);
        assert_eq!(preview_global_fps_budget(10), 4);
        assert_eq!(preview_global_fps_budget(15), 3);
    }

    #[test]
    fn preview_errors_back_off_exponentially_with_a_cap() {
        assert_eq!(preview_error_backoff(1), Duration::from_secs(1));
        assert_eq!(preview_error_backoff(4), Duration::from_secs(8));
        assert_eq!(preview_error_backoff(20), Duration::from_secs(32));
    }
}
