//! The tray and starting with the computer.

use gpui::Context;

use super::playback::toggle;
use super::{Group, Row, Settings};
use crate::app::tray;
use crate::store;

impl Settings {
    pub(super) fn system(&mut self, cx: &mut Context<Self>) -> Vec<Group> {
        let s = &store::session(cx).settings;
        let mac = cfg!(target_os = "macos");
        let icon = s.tray_icon_enabled;
        let mut rows = vec![Row::new(
            if mac { "Menu bar icon" } else { "Tray icon" },
            if mac { "Click it for what's playing and what's next." } else { "Shows what's playing." },
            toggle("tray", icon, |s, on| s.tray_icon_enabled = on),
        )];
        if tray::HIDES {
            rows.push(
                Row::new(
                    "Close to the tray",
                    "Closing the window keeps Tora running.",
                    toggle("close-to-tray", s.close_to_tray, |s, on| s.close_to_tray = on),
                )
                .under(icon),
            );
        }
        if cfg!(windows) {
            rows.push(
                Row::new("Minimize to the tray", "", toggle("minimize-to-tray", s.minimize_to_tray, |s, on| s.minimize_to_tray = on))
                    .under(icon),
            );
        }
        let start = s.start_with_windows;
        vec![
            Group { title: if mac { "Menu bar" } else { "Tray" }, rows },
            Group {
                title: "Startup",
                rows: vec![
                    Row::new(
                        "Start at login",
                        "",
                        toggle("autostart", start, |s, on| s.start_with_windows = on),
                    ),
                    Row::new(
                        "Start hidden",
                        if mac { "Only the menu bar icon shows." } else { "Only the tray icon shows." },
                        toggle("start-hidden", s.start_hidden, |s, on| s.start_hidden = on),
                    )
                    .under(start && icon),
                ],
            },
        ]
    }
}
