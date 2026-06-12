mod app;
mod config;
mod eve_window;
mod layout;
mod logging;
mod preview;
mod ui;
mod window_manager;

fn main() {
    let config = config::AppConfig::load();
    let _log_guard = logging::init(&config);

    app::run();
}
