use std::{cell::Cell, rc::Rc};

use gtk::prelude::*;

use crate::{config::AppConfig, eve_window::EveWindow};

pub struct ClientCard {
    window: gtk::ApplicationWindow,
    root: gtk::Box,
    preview_overlay: gtk::Overlay,
    picture: gtk::Picture,
    preview_name: gtk::Label,
    name: gtk::Label,
    status: gtk::Label,
    title: String,
    layout_key: String,
    xid: Rc<Cell<u32>>,
    card_xid: Rc<Cell<Option<u32>>>,
    hovered: Rc<Cell<bool>>,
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
        let card_xid = Rc::new(Cell::new(None));
        let hovered = Rc::new(Cell::new(false));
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

        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_keep_aspect_ratio(true);

        let preview_name = gtk::Label::new(Some(&eve_window.character_name));
        preview_name.set_halign(gtk::Align::Start);
        preview_name.set_valign(gtk::Align::End);
        preview_name.set_margin_start(8);
        preview_name.set_margin_bottom(8);
        preview_name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        preview_name.set_max_width_chars(28);
        preview_name.add_css_class("preview-character-name");

        let preview_overlay = gtk::Overlay::new();
        preview_overlay.set_child(Some(&picture));
        preview_overlay.add_overlay(&preview_name);
        preview_overlay.set_visible(false);

        let name = gtk::Label::new(Some(&eve_window.character_name));
        name.set_xalign(0.0);
        name.add_css_class("heading");

        let status = gtk::Label::new(None);
        status.set_xalign(0.0);
        status.add_css_class("dim-label");

        root.append(&preview_overlay);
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

        let motion = gtk::EventControllerMotion::new();
        let hover_state = Rc::clone(&hovered);
        motion.connect_enter(move |_, _, _| hover_state.set(true));
        let hover_state = Rc::clone(&hovered);
        motion.connect_leave(move |_| hover_state.set(false));
        root.add_controller(motion);

        window.set_child(Some(&root));

        let card = Self {
            window,
            root,
            preview_overlay,
            picture,
            preview_name,
            name,
            status,
            title,
            layout_key,
            xid,
            card_xid,
            hovered,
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
        self.preview_name.set_text(&eve_window.character_name);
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
        let preview_enabled = config.preview.enabled;
        let height = if preview_enabled {
            ((config.card_width as f64 * 9.0 / 16.0).round() as i32).max(90)
        } else {
            config.card_height
        };
        self.set_card_size(config.card_width, height);
        self.preview_overlay.set_visible(preview_enabled);
        self.window
            .set_opacity(config.card_opacity.clamp(0.35, 1.0));

        if preview_enabled {
            self.root.add_css_class("preview");
            self.root.remove_css_class("compact");
            self.root.set_spacing(0);
            self.root.set_margin_top(0);
            self.root.set_margin_bottom(0);
            self.root.set_margin_start(0);
            self.root.set_margin_end(0);
            self.picture
                .set_size_request(config.card_width.max(1), height.max(1));
            self.name.set_visible(false);
            self.status.set_visible(false);
        } else if config.card_display_mode == "compact" {
            self.root.remove_css_class("preview");
            self.root.add_css_class("compact");
            self.name.set_visible(true);
            self.status.set_visible(false);
            self.root.set_spacing(0);
            self.root.set_margin_top(8);
            self.root.set_margin_bottom(8);
            self.root.set_margin_start(12);
            self.root.set_margin_end(12);
        } else {
            self.root.remove_css_class("preview");
            self.root.remove_css_class("compact");
            self.name.set_visible(true);
            self.status.set_visible(true);
            self.root.set_spacing(4);
            self.root.set_margin_top(10);
            self.root.set_margin_bottom(10);
            self.root.set_margin_start(12);
            self.root.set_margin_end(12);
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

    pub fn card_xid(&self) -> Option<u32> {
        self.card_xid.get()
    }

    pub fn set_card_xid(&self, xid: u32) {
        self.card_xid.set(Some(xid));
    }

    pub fn clear_card_xid(&self) {
        self.card_xid.set(None);
    }

    pub fn card_xid_handle(&self) -> Rc<Cell<Option<u32>>> {
        Rc::clone(&self.card_xid)
    }

    pub fn is_hovered(&self) -> bool {
        self.hovered.get()
    }

    pub fn preview_size(&self) -> (u16, u16) {
        let width = self.picture.width().max(1).min(i32::from(u16::MAX)) as u16;
        let height = self.picture.height().max(1).min(i32::from(u16::MAX)) as u16;
        (width, height)
    }

    pub fn set_preview_frame(&self, width: u16, height: u16, rgba: Vec<u8>) {
        let bytes = gtk::glib::Bytes::from_owned(rgba);
        let texture = gtk::gdk::MemoryTexture::new(
            i32::from(width),
            i32::from(height),
            gtk::gdk::MemoryFormat::R8g8b8a8,
            &bytes,
            usize::from(width) * 4,
        );
        self.picture.set_paintable(Some(&texture));
    }

    pub fn clear_preview(&self) {
        self.picture
            .set_paintable(Option::<&gtk::gdk::Paintable>::None);
    }
}
