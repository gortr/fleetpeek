#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EveWindow {
    pub xid: u32,
    pub pid: Option<u32>,
    pub raw_title: String,
    pub character_name: String,
    pub is_active: bool,
    pub is_minimized: bool,
}

impl EveWindow {
    pub fn layout_key(&self) -> String {
        if !self.character_name.trim().is_empty() {
            return format!("character:{}", self.character_name.trim());
        }

        if !self.raw_title.trim().is_empty() {
            return format!("title:{}", self.raw_title.trim());
        }

        format!("xid:{}", self.xid)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetectionRejection {
    BlankTitle,
    LauncherOrHelper,
    GenericTitle,
    MissingEvePrefix,
    EmptyCharacterName,
    BrowserWindow,
    UnverifiedGameProcess,
}

impl DetectionRejection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BlankTitle => "blank title",
            Self::LauncherOrHelper => "launcher/helper window",
            Self::GenericTitle => "generic title awaiting character name",
            Self::MissingEvePrefix => "title does not start with EVE -",
            Self::EmptyCharacterName => "empty character name",
            Self::BrowserWindow => "browser/webview window",
            Self::UnverifiedGameProcess => {
                "title matched but game process identity was not verified"
            }
        }
    }
}

pub fn extract_character_name(title: &str) -> String {
    let Some(rest) = title.trim().strip_prefix("EVE - ") else {
        return String::new();
    };

    strip_trailing_bracket_sections(rest).trim().to_string()
}

#[allow(dead_code)]
pub fn is_probable_eve_client(title: &str) -> bool {
    eve_client_rejection_reason(title).is_none()
}

pub fn eve_client_rejection_reason(title: &str) -> Option<DetectionRejection> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Some(DetectionRejection::BlankTitle);
    }

    let lowered = trimmed.to_ascii_lowercase();
    let rejected_fragments = [
        "eve launcher",
        "launcher.exe",
        "launcher",
        "qtwebengine",
        "wine desktop",
    ];

    if rejected_fragments
        .iter()
        .any(|fragment| lowered.contains(fragment))
    {
        return Some(DetectionRejection::LauncherOrHelper);
    }

    // Launcher and Wine titles can briefly be generic. Wait until the game client
    // exposes a character title; Steam/Lutris/Proton may need more refinement here.
    if matches!(trimmed, "EVE" | "EVE Online") {
        return Some(DetectionRejection::GenericTitle);
    }

    if !trimmed.starts_with("EVE - ") {
        return Some(DetectionRejection::MissingEvePrefix);
    }

    if extract_character_name(trimmed).is_empty() {
        return Some(DetectionRejection::EmptyCharacterName);
    }

    None
}

pub fn eve_client_rejection_reason_with_identity(
    title: &str,
    wm_class: Option<&str>,
    process_command: Option<&str>,
) -> Option<DetectionRejection> {
    if let Some(reason) = eve_client_rejection_reason(title) {
        return Some(reason);
    }

    let identity = format!(
        "{} {}",
        wm_class.unwrap_or_default(),
        process_command.unwrap_or_default()
    )
    .to_ascii_lowercase();
    let browser_markers = [
        "firefox",
        "chrome",
        "chromium",
        "brave-browser",
        "vivaldi",
        "opera",
        "microsoft-edge",
        "qtwebengine",
        "webkit",
    ];
    if browser_markers
        .iter()
        .any(|marker| identity.contains(marker))
    {
        return Some(DetectionRejection::BrowserWindow);
    }

    let game_markers = [
        "exefile.exe",
        "eve.exe",
        "eveonline",
        "eve online",
        "steam_app_8500",
        "tranquility",
    ];
    if game_markers.iter().any(|marker| identity.contains(marker)) {
        return None;
    }

    Some(DetectionRejection::UnverifiedGameProcess)
}

fn strip_trailing_bracket_sections(input: &str) -> &str {
    let mut end = input.trim_end().len();
    let bytes = input.as_bytes();

    loop {
        while end > 0 && bytes[end - 1].is_ascii_whitespace() {
            end -= 1;
        }

        if end == 0 || bytes[end - 1] != b']' {
            break;
        }

        let Some(open) = input[..end].rfind('[') else {
            break;
        };

        if input[open..end].contains('\n') {
            break;
        }

        end = open;
    }

    &input[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_character_name() {
        assert_eq!(extract_character_name("EVE - Ada Lovelace"), "Ada Lovelace");
        assert_eq!(
            extract_character_name("EVE - Ada Lovelace [Omega]"),
            "Ada Lovelace"
        );
        assert_eq!(
            extract_character_name("EVE - Ada Lovelace [Omega] [TQ]"),
            "Ada Lovelace"
        );
        assert_eq!(extract_character_name("EVE Launcher"), "");
    }

    #[test]
    fn rejects_launcher_titles() {
        assert!(!is_probable_eve_client("EVE Launcher"));
        assert!(!is_probable_eve_client("QtWebEngineProcess"));
        assert!(!is_probable_eve_client("EVE Online"));
        assert!(is_probable_eve_client("EVE - Ada Lovelace"));
    }

    #[test]
    fn reports_rejection_reasons() {
        assert_eq!(
            eve_client_rejection_reason("EVE Launcher"),
            Some(DetectionRejection::LauncherOrHelper)
        );
        assert_eq!(
            eve_client_rejection_reason("EVE Online"),
            Some(DetectionRejection::GenericTitle)
        );
        assert_eq!(eve_client_rejection_reason("EVE - Ada Lovelace"), None);
    }

    #[test]
    fn requires_game_identity_and_rejects_browser_titles() {
        assert_eq!(
            eve_client_rejection_reason_with_identity(
                "EVE - Browser Tab",
                Some("firefox"),
                Some("/usr/lib/firefox/firefox")
            ),
            Some(DetectionRejection::BrowserWindow)
        );
        assert_eq!(
            eve_client_rejection_reason_with_identity(
                "EVE - Ada Lovelace",
                Some("steam_app_8500"),
                Some("/games/eve/Exefile.exe")
            ),
            None
        );
        assert_eq!(
            eve_client_rejection_reason_with_identity("EVE - Suspicious", Some("unknown"), None),
            Some(DetectionRejection::UnverifiedGameProcess)
        );
    }
}
