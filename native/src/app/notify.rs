//! Messages of the system's notification center, for what happens while Tora isn't looked at. In front it
//! says the same in a toast.
//!
//! macOS only shows them for an app in a bundle, Windows for one with an identity ([`init`]).

use gpui::{App, SharedString, SystemNotification, SystemNotificationAction, SystemNotificationResponse};

use super::identity::{APP_NAME, IDENTIFIER};
use super::window;
use crate::store::{self, actions, nav};

pub fn init(cx: &mut App) {
    cx.set_app_identity(IDENTIFIER, APP_NAME);
    cx.on_system_notification_response(answered);
}

/// `tag`: what it is about; a new one with the same tag replaces the last. `action`: the label of its button.
pub fn post(tag: &str, title: &str, body: String, action: Option<&'static str>, cx: &mut App) {
    if cx.active_window().is_some() {
        let text = format!("{title}: {body}");
        return match action {
            Some(label) => {
                let tag = tag.to_string();
                store::toast_with(cx, text, label, move |cx| act(&tag, true, cx));
            }
            None => store::toast(cx, store::Tone::Info, text),
        };
    }
    cx.show_system_notification(SystemNotification {
        tag: SharedString::from(tag.to_string()),
        title: SharedString::from(title.to_string()),
        body: body.into(),
        actions: action.map(|label| SystemNotificationAction { id: "act".into(), label: label.into() }).into_iter().collect(),
    });
}

fn answered(response: SystemNotificationResponse, cx: &mut App) {
    act(&response.tag, response.action_id.is_some(), cx);
}

/// "episode:<anime>:<episode>"
fn episode(tag: &str) -> Option<(i64, u32)> {
    let (id, episode) = tag.strip_prefix("episode:")?.split_once(':')?;
    Some((id.parse().ok()?, episode.parse().ok()?))
}

/// Its button plays the episode; a click on the message itself shows the anime.
fn act(tag: &str, button: bool, cx: &mut App) {
    if !store::ready(cx) {
        return;
    }
    match episode(tag) {
        Some((id, episode)) if button => actions::play_episode(id, episode, cx),
        found => {
            window::show(cx);
            if let Some((id, _)) = found {
                nav::open_anime(id, false, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::episode;

    #[test]
    fn a_tag_names_the_episode() {
        assert_eq!(episode("episode:21:1100"), Some((21, 1100)));
        assert_eq!(episode("episodes"), None);
        assert_eq!(episode("episode:21"), None);
    }
}
