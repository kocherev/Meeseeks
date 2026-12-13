mod character;
mod chat;
mod help;
#[cfg(any(target_os = "ios", test))]
mod ios;
mod network;
mod notifications;
#[cfg(feature = "preview")]
mod preview;
mod reactions;
mod roster;
mod settings;
#[cfg(test)]
mod tests;
mod thread;
mod view;

use chat::{Chat, Page};
use help::Help;
use meeseeks_device::session;
use notifications::Event;
use rune::{App, AppHandle, AppSpec, ImageCache, Key, KeyEvent, TextEdit, Tx};
use session::{Command, Session};
use std::path::PathBuf;
use view::view;

fn home() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    if let Some(dir) = std::env::var_os("MEESEEKS_APP_HOME") {
        let dir = PathBuf::from(dir);
        return dir.is_absolute().then_some(dir);
    }
    std::env::var_os("HOME")
        .map(|path| PathBuf::from(path).join("Library/Application Support/Meeseeks"))
}

impl Chat {
    fn start(handle: AppHandle<Self>) -> Self {
        let Some(home) = home() else {
            return Self {
                loaded: true,
                latest: session::Snapshot {
                    notice: Some(session::Notice::CannotOpen),
                    ..Default::default()
                },
                error: Some(Help::new(
                    "Can’t open Meeseeks",
                    "Check access to your private app folder, then reopen the app.",
                )),
                ..Self::default()
            };
        };
        let preferences = home.join("character");
        #[cfg(target_os = "ios")]
        let staged = std::env::var_os("HOME").and_then(|container| {
            chat::StagedInvitation::find(&PathBuf::from(container).join("tmp"))
        });
        #[cfg(target_os = "macos")]
        let staged = chat::StagedInvitation::find(&home);
        let looks = settings::load_appearances(&preferences);
        let session = Session::start(home, move |snapshot| {
            handle.update(move |s, tx| {
                let previous = s.latest.paired && s.latest.notifications;
                s.update(snapshot, tx);
                let push = s.latest.paired && s.latest.notifications;
                if previous != push {
                    notifications::set_enabled(push);
                }
            })
        });
        Self {
            _network: network::Monitor::start(session.path_updates()),
            session: Some(session),
            #[cfg(target_os = "ios")]
            page: Page::Roster,
            invite: TextEdit::default().secure(),
            staged,
            preferences: Some(preferences),
            looks,
            ..Self::default()
        }
    }

    fn set_notifications(&mut self, enabled: bool) {
        if self.dispatch(Command::Notifications(enabled)) && !enabled {
            notifications::set_enabled(false);
        }
    }

    fn notification(&mut self, event: Event, tx: &mut Tx) {
        match event {
            Event::Registered(token) if self.latest.paired && self.latest.notifications => {
                self.dispatch(Command::PushToken(token));
            }
            Event::Registered(_) => (),
            Event::Denied => {
                self.set_notifications(false);
                self.error = Some(Help::new(
                    "Notifications are off",
                    "Allow notifications for Meeseeks in system settings.",
                ));
            }
            Event::Unavailable => {
                self.error = Some(Help::new(
                    "Alerts aren’t ready",
                    "Check your connection and try turning notifications on again.",
                ));
            }
            Event::OpenJob(link) => {
                if self.signing_out
                    || (self.loaded && !self.latest.accepts_alert(link.job, &link.route))
                {
                    return;
                }
                self.reveal = Some(link);
                self.reveal_message(tx, false);
                if self.latest.paired && self.session.is_some() {
                    self.dispatch(Command::Retry);
                }
            }
        }
    }

    fn resume(&mut self, visible: bool, _: &mut Tx) {
        if visible != self.offscreen {
            return;
        }
        self.offscreen = !visible;
        if !visible {
            self.picker = None;
        }
        if visible && self.latest.paired && self.session.is_some() {
            self.dispatch(Command::Retry);
            if self.latest.notifications {
                notifications::resume(self.latest.push_ready);
            }
        }
    }

    fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.blocked() {
            return true;
        }
        if self.board.naming && ev.key == Key::Escape {
            self.board.naming = false;
            tx.blur();
            return true;
        }
        match ev.key {
            Key::Escape if self.picker.is_some() => self.picker = None,
            Key::Command('f') if self.latest.paired => self.show_search(tx),
            Key::Command(',') if self.latest.paired => self.show_settings(tx),
            Key::Escape if self.page != Page::Chat => self.dismiss(tx),
            Key::Escape => tx.blur(),
            _ => return false,
        }
        true
    }
}

fn main() {
    soft_glass::wrap_paragraphs();
    let app = App::new(AppSpec {
        fonts: soft_glass::FONTS,
        families: soft_glass::FAMILIES,
        min_size: Some((370., 360.)),
        setup: Some(|s: &mut Chat, waker| s.images = Some(ImageCache::new(waker))),
        #[cfg(feature = "preview")]
        scenes: preview::SCENES,
        poll: Some(|s, now, tx| {
            #[cfg(target_os = "ios")]
            if let Some(keyboard) = s.keyboard.get() {
                keyboard.poll(tx);
            }
            character::poll(s, now, tx)
        }),
        ..AppSpec::new("Meeseeks", (920., 750.), Chat::default, view)
    })
    .compositor(character::Portraits::new())
    .app_id(if cfg!(feature = "preview") {
        "com.kocherev.meeseeks.preview"
    } else {
        "com.kocherev.meeseeks"
    })
    .window_options(rune::WindowOptions {
        transparent: cfg!(target_os = "macos"),
        ..Default::default()
    })
    .font_smoothing(soft_glass::FONT_SMOOTHING)
    .titlebar(rune::Titlebar::new(50.))
    .on_key_capture(Chat::key)
    .on_visibility(Chat::resume)
    .on_focus(Chat::resume)
    .on_remote_notification_token(|_, token, _| notifications::token(token));

    #[cfg(target_os = "ios")]
    ios::install(app.handle());

    if !cfg!(feature = "preview") {
        let handle = app.handle();
        let clicks = handle.clone();
        let installed = notifications::install(move |event| {
            clicks.update(move |s, tx| s.notification(event, tx));
        });
        // Disable Rune's command-line recording and replay in the private client.
        app.args([])
            .init(move || {
                let mut state = Chat::start(handle);
                if installed.is_err() {
                    state.error = Some(Help::new(
                        "Alerts didn’t start",
                        "Reopen Meeseeks to restart notifications.",
                    ));
                }
                state
            })
            .run();
    } else {
        #[cfg(feature = "preview")]
        app.init(preview::init).run();
    }
}
