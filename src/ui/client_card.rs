use std::{cell::Cell, rc::Rc};

use gtk::prelude::*;

use crate::{config::AppConfig, eve_window::EveWindow};

pub struct ClientCard {
    window: gtk::ApplicationWindow,
    root: gtk::Box,
    name: gtk::Label,
    status: gtk::Label,
    title: String,
    layout_key: String,
    xid: Rc<Cell<u32>>,
}

impl ClientCard {
    pub fn new(
        app: &gtk::Application,
        eve_window: EveWindow,
        config: &AppConfig,
        on_focus: Rc<dyn Fn(u32)>,
    ) -> Self {
        let title = format!("FleetPeek - {}", eve_window.character_name);
        let layout_key = eve_window.layout_key();
        let xid = Rc::new(Cell::new(eve_window.xid));
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title(&title)
            .default_width(config.card_width)
            .default_height(config.card_height)
            .decorated(false)
            .resizable(false)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.set_margin_top(10);
        root.set_margin_bottom(10);
        root.set_margin_start(12);
        root.set_margin_end(12);
        root.add_css_class("client-card");

        let name = gtk::Label::new(Some(&eve_window.character_name));
        name.set_xalign(0.0);
        name.add_css_class("heading");

        let status = gtk::Label::new(None);
        status.set_xalign(0.0);
        status.add_css_class("dim-label");

        root.append(&name);
        root.append(&status);

        let drag = gtk::GestureClick::new();
        drag.set_button(3);
        let drag_window = window.clone();
        drag.connect_pressed(move |gesture, _, x, y| {
            let Some(surface) = drag_window.surface() else {
                return;
            };
            let Ok(toplevel) = surface.downcast::<gtk::gdk::Toplevel>() else {
                return;
            };
            let Some(device) = gesture.current_event_device() else {
                return;
            };

            toplevel.begin_move(
                &device,
                gesture.current_button() as i32,
                x,
                y,
                gesture.current_event_time(),
            );
        });
        root.add_controller(drag);

        let click = gtk::GestureClick::new();
        click.set_button(1);
        let focus_xid = Rc::clone(&xid);
        click.connect_released(move |_, _, _, _| {
            on_focus(focus_xid.get());
        });
        root.add_controller(click);

        window.set_child(Some(&root));

        let card = Self {
            window,
            root,
            name,
            status,
            title,
            layout_key,
            xid,
        };
        card.update(&eve_window);
        card.apply_settings(config);
        card
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn close(&self) {
        self.window.close();
    }

    pub fn update(&self, eve_window: &EveWindow) {
        self.xid.set(eve_window.xid);
        self.name.set_text(&eve_window.character_name);
        self.status.set_text(if eve_window.is_active {
            "Active"
        } else if eve_window.is_minimized {
            "Minimized - click to focus"
        } else {
            "Click to focus"
        });

        if eve_window.is_active {
            self.root.add_css_class("active");
        } else {
            self.root.remove_css_class("active");
        }
    }

    pub fn set_card_size(&self, width: i32, height: i32) {
        self.window.set_default_size(width, height);
        self.window.set_size_request(width, height);
    }

    pub fn apply_settings(&self, config: &AppConfig) {
        self.set_card_size(config.card_width, config.card_height);
        self.window
            .set_opacity(config.card_opacity.clamp(0.35, 1.0));

        if config.card_display_mode == "compact" {
            self.root.add_css_class("compact");
            self.status.set_visible(false);
            self.root.set_spacing(0);
            self.root.set_margin_top(8);
            self.root.set_margin_bottom(8);
        } else {
            self.root.remove_css_class("compact");
            self.status.set_visible(true);
            self.root.set_spacing(4);
            self.root.set_margin_top(10);
            self.root.set_margin_bottom(10);
        }
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn layout_key(&self) -> &str {
        &self.layout_key
    }

    pub fn xid(&self) -> u32 {
        self.xid.get()
    }
}
