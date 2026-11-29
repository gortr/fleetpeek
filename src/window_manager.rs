use std::fs;

use anyhow::{Context, Result};
use x11rb::{
    connection::Connection,
    protocol::xproto::{
        Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageData, ClientMessageEvent,
        ConfigureWindowAux, ConnectionExt, EventMask, GetPropertyReply, PropMode, Window,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as WrapperConnectionExt,
    CURRENT_TIME,
};

use crate::eve_window::{
    eve_client_rejection_reason, eve_client_rejection_reason_with_identity, extract_character_name,
    EveWindow,
};

pub struct X11WindowManager {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
}

#[derive(Clone, Debug)]
pub struct IgnoredWindow {
    pub xid: Window,
    pub pid: Option<u32>,
    pub title: String,
    pub wm_class: Option<String>,
    pub process_command: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug)]
struct Atoms {
    net_client_list: Atom,
    net_wm_name: Atom,
    wm_name: Atom,
    wm_class: Atom,
    net_wm_pid: Atom,
    net_active_window: Atom,
    net_wm_state: Atom,
    net_wm_state_hidden: Atom,
    net_wm_state_above: Atom,
    net_client_list_stacking: Atom,
    wm_change_state: Atom,
}

impl X11WindowManager {
    pub fn connect() -> Result<Self> {
        let (conn, screen_num) =
            RustConnection::connect(None).context("failed to connect to X11 display")?;
        let root = conn.setup().roots[screen_num].root;
        let atoms = Atoms::new(&conn)?;

        Ok(Self { conn, root, atoms })
    }

    pub fn scan_eve_windows(&self) -> Result<Vec<EveWindow>> {
        let active = self.get_active_window().ok().flatten();
        let mut windows = Vec::new();

        for xid in self.top_level_windows()? {
            let Some(raw_title) = self.window_title(xid)? else {
                continue;
            };

            if let Some(reason) = eve_client_rejection_reason(&raw_title) {
                if should_log_rejected_window(&raw_title) {
                    tracing::debug!(
                        xid,
                        pid = ?self.window_pid(xid).ok().flatten(),
                        title = %raw_title,
                        reason = reason.as_str(),
                        "ignored window during EVE scan"
                    );
                }
                continue;
            }

            let pid = self.window_pid(xid)?;
            let wm_class = self.window_class(xid)?;
            let process_command = pid.and_then(process_command);
            if let Some(reason) = eve_client_rejection_reason_with_identity(
                &raw_title,
                wm_class.as_deref(),
                process_command.as_deref(),
            ) {
                tracing::debug!(
                    xid,
                    ?pid,
                    title = %raw_title,
                    wm_class = ?wm_class,
                    process_command = ?process_command,
                    reason = reason.as_str(),
                    "ignored title-matching non-game window"
                );
                continue;
            }

            windows.push(EveWindow {
                xid,
                pid,
                character_name: extract_character_name(&raw_title),
                is_active: active == Some(xid),
                is_minimized: self.is_minimized(xid)?,
                raw_title,
            });
        }

        windows.sort_by(|left, right| {
            left.character_name
                .to_ascii_lowercase()
                .cmp(&right.character_name.to_ascii_lowercase())
        });

        Ok(windows)
    }

    pub fn scan_ignored_eve_windows(&self) -> Result<Vec<IgnoredWindow>> {
        let mut ignored = Vec::new();

        for xid in self.top_level_windows()? {
            let Some(title) = self.window_title(xid)? else {
                continue;
            };
            let pid = self.window_pid(xid)?;
            let wm_class = self.window_class(xid)?;
            let process_command = pid.and_then(process_command);
            let Some(reason) = eve_client_rejection_reason_with_identity(
                &title,
                wm_class.as_deref(),
                process_command.as_deref(),
            ) else {
                continue;
            };
            if !should_log_rejected_window(&title) {
                continue;
            }

            ignored.push(IgnoredWindow {
                xid,
                pid,
                title,
                wm_class,
                process_command,
                reason: reason.as_str().to_string(),
            });
        }

        ignored.sort_by(|left, right| {
            left.title
                .to_ascii_lowercase()
                .cmp(&right.title.to_ascii_lowercase())
        });
        Ok(ignored)
    }

    pub fn focus_window(&self, xid: Window) -> Result<()> {
        self.unminimize_best_effort(xid);

        let data = ClientMessageData::from([1, CURRENT_TIME, 0, 0, 0]);
        let event = ClientMessageEvent::new(32, xid, self.atoms.net_active_window, data);

        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .context("failed to send _NET_ACTIVE_WINDOW")?;

        self.conn
            .configure_window(
                xid,
                &ConfigureWindowAux::new().stack_mode(x11rb::protocol::xproto::StackMode::ABOVE),
            )
            .context("failed to raise window")?;

        self.conn.flush().context("failed to flush X11 requests")
    }

    pub fn minimize_window(&self, xid: Window) -> Result<()> {
        let data = ClientMessageData::from([3, 0, 0, 0, 0]);
        let event = ClientMessageEvent::new(32, xid, self.atoms.wm_change_state, data);

        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .context("failed to send WM_CHANGE_STATE")?;

        self.conn
            .flush()
            .context("failed to flush minimize request")
    }

    pub fn find_window_by_title(&self, title: &str) -> Result<Option<Window>> {
        for xid in self.discoverable_windows()? {
            if self.window_title(xid)?.as_deref() == Some(title) {
                return Ok(Some(xid));
            }
        }

        Ok(None)
    }

    pub fn move_window(&self, xid: Window, x: i32, y: i32) -> Result<()> {
        self.conn
            .configure_window(xid, &ConfigureWindowAux::new().x(x).y(y))
            .context("failed to move window")?;
        self.conn.flush().context("failed to flush X11 move")
    }

    pub fn window_position(&self, xid: Window) -> Result<(i32, i32)> {
        let translated = self
            .conn
            .translate_coordinates(xid, self.root, 0, 0)?
            .reply()?;
        Ok((i32::from(translated.dst_x), i32::from(translated.dst_y)))
    }

    pub fn set_always_on_top(&self, xid: Window, enabled: bool) -> Result<()> {
        let action = if enabled { 1 } else { 0 };
        let data = ClientMessageData::from([action, self.atoms.net_wm_state_above, 0, 1, 0]);
        let event = ClientMessageEvent::new(32, xid, self.atoms.net_wm_state, data);

        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .context("failed to send _NET_WM_STATE_ABOVE")?;

        self.set_above_state_property(xid, enabled)?;

        if enabled {
            self.conn
                .configure_window(
                    xid,
                    &ConfigureWindowAux::new()
                        .stack_mode(x11rb::protocol::xproto::StackMode::ABOVE),
                )
                .context("failed to restack always-on-top window")?;
        }

        self.conn
            .flush()
            .context("failed to flush always-on-top request")
    }

    fn set_above_state_property(&self, xid: Window, enabled: bool) -> Result<()> {
        let mut states = self.window_states(xid).unwrap_or_default();
        if enabled {
            if !states.contains(&self.atoms.net_wm_state_above) {
                states.push(self.atoms.net_wm_state_above);
            }
        } else {
            states.retain(|state| *state != self.atoms.net_wm_state_above);
        }

        let _ = self
            .conn
            .change_property32(
                PropMode::REPLACE,
                xid,
                self.atoms.net_wm_state,
                AtomEnum::ATOM,
                &states,
            )
            .context("failed to update _NET_WM_STATE")?;

        Ok(())
    }

    pub fn get_active_window(&self) -> Result<Option<Window>> {
        let reply = self
            .conn
            .get_property(
                false,
                self.root,
                self.atoms.net_active_window,
                AtomEnum::WINDOW,
                0,
                1,
            )?
            .reply()?;

        Ok(reply.value32().and_then(|mut values| values.next()))
    }

    fn top_level_windows(&self) -> Result<Vec<Window>> {
        self.read_window_list(self.atoms.net_client_list)
            .context("failed to read _NET_CLIENT_LIST")
    }

    fn discoverable_windows(&self) -> Result<Vec<Window>> {
        let mut windows = self.top_level_windows().unwrap_or_default();
        windows.extend(
            self.read_window_list(self.atoms.net_client_list_stacking)
                .unwrap_or_default(),
        );
        windows.extend(self.conn.query_tree(self.root)?.reply()?.children);
        windows.sort_unstable();
        windows.dedup();
        Ok(windows)
    }

    fn read_window_list(&self, atom: Atom) -> Result<Vec<Window>> {
        let reply = self
            .conn
            .get_property(false, self.root, atom, AtomEnum::WINDOW, 0, u32::MAX)?
            .reply()
            .context("failed to read window list")?;

        Ok(reply
            .value32()
            .map(|values| values.collect())
            .unwrap_or_default())
    }

    fn window_title(&self, xid: Window) -> Result<Option<String>> {
        if let Some(title) = self.read_string_property(xid, self.atoms.net_wm_name)? {
            return Ok(Some(title));
        }

        self.read_string_property(xid, self.atoms.wm_name)
    }

    fn window_pid(&self, xid: Window) -> Result<Option<u32>> {
        let reply = self
            .conn
            .get_property(false, xid, self.atoms.net_wm_pid, AtomEnum::CARDINAL, 0, 1)?
            .reply()?;

        Ok(reply.value32().and_then(|mut values| values.next()))
    }

    fn window_class(&self, xid: Window) -> Result<Option<String>> {
        self.read_string_property(xid, self.atoms.wm_class)
            .map(|value| value.map(|value| value.replace('\0', " ")))
    }

    fn is_minimized(&self, xid: Window) -> Result<bool> {
        let states = self.window_states(xid)?;
        Ok(states.contains(&self.atoms.net_wm_state_hidden))
    }

    fn unminimize_best_effort(&self, xid: Window) {
        let _ = self.conn.map_window(xid);
        let _ = self.conn.change_window_attributes(
            xid,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        );
    }

    fn window_states(&self, xid: Window) -> Result<Vec<Atom>> {
        let reply = self
            .conn
            .get_property(
                false,
                xid,
                self.atoms.net_wm_state,
                AtomEnum::ATOM,
                0,
                u32::MAX,
            )?
            .reply()?;

        Ok(reply
            .value32()
            .map(|values| values.collect())
            .unwrap_or_default())
    }

    fn read_string_property(&self, xid: Window, atom: Atom) -> Result<Option<String>> {
        let reply = self
            .conn
            .get_property(false, xid, atom, AtomEnum::ANY, 0, u32::MAX)?
            .reply()?;

        property_to_string(reply)
    }
}

impl Atoms {
    fn new(conn: &RustConnection) -> Result<Self> {
        Ok(Self {
            net_client_list: intern(conn, b"_NET_CLIENT_LIST")?,
            net_wm_name: intern(conn, b"_NET_WM_NAME")?,
            wm_name: AtomEnum::WM_NAME.into(),
            wm_class: AtomEnum::WM_CLASS.into(),
            net_wm_pid: intern(conn, b"_NET_WM_PID")?,
            net_active_window: intern(conn, b"_NET_ACTIVE_WINDOW")?,
            net_wm_state: intern(conn, b"_NET_WM_STATE")?,
            net_wm_state_hidden: intern(conn, b"_NET_WM_STATE_HIDDEN")?,
            net_wm_state_above: intern(conn, b"_NET_WM_STATE_ABOVE")?,
            net_client_list_stacking: intern(conn, b"_NET_CLIENT_LIST_STACKING")?,
            wm_change_state: intern(conn, b"WM_CHANGE_STATE")?,
        })
    }
}

fn process_command(pid: u32) -> Option<String> {
    let bytes = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    if bytes.is_empty() {
        return fs::read_to_string(format!("/proc/{pid}/comm"))
            .ok()
            .map(|value| value.trim().to_string());
    }

    Some(
        bytes
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn intern(conn: &RustConnection, name: &[u8]) -> Result<Atom> {
    Ok(conn.intern_atom(false, name)?.reply()?.atom)
}

fn property_to_string(reply: GetPropertyReply) -> Result<Option<String>> {
    if reply.value.is_empty() {
        return Ok(None);
    }

    Ok(Some(
        String::from_utf8_lossy(&reply.value)
            .trim_matches(char::from(0))
            .trim()
            .to_string(),
    ))
}

fn should_log_rejected_window(title: &str) -> bool {
    let lowered = title.to_ascii_lowercase();
    lowered.contains("eve")
        || lowered.contains("launcher")
        || lowered.contains("wine")
        || lowered.contains("proton")
        || lowered.contains("lutris")
        || lowered.contains("steam")
}
