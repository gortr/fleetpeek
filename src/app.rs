use gtk::prelude::*;

use crate::ui::main_window::FleetPeekMainWindow;

pub fn run() {
    let app = gtk::Application::builder()
        .application_id("io.github.gortr.fleetpeek")
        .build();

    app.connect_activate(|app| {
        let main_window = FleetPeekMainWindow::new(app);
        main_window.show();
    });

    app.run();
}
