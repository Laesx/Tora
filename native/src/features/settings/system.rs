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
            "Shows what plays, and turns player detection on and off.",
            toggle("tray", icon, |s, on| s.tray_icon_enabled = on),
        )];
        if tray::HIDES {
            rows.push(
                Row::new(
                    "Close to the tray",
                    "The close button hides the window. Quit is in the icon's menu.",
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
                        "Start with the computer",
                        "",
                        toggle("autostart", start, |s, on| s.start_with_windows = on),
                    ),
                    Row::new(
                        "Start without a window",
                        if mac { "Only the menu bar icon shows." } else { "Only the tray icon shows." },
                        toggle("start-hidden", s.start_hidden, |s, on| s.start_hidden = on),
                    )
                    .under(start && icon),
                ],
            },
        ]
    }
}
