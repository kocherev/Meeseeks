mod routing;
use routing::Routes;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    rc::Rc,
};

use crate::help::Help;
use crate::session::{Command, Message, Session, Snapshot};
use meeseeks_device::{Agent, reminder};
use rune::{FileDialogOptions, Image, ImageCache, TextEdit, Tx};

// A delivery has a placeholder prompt for older clients, but no owner message.
pub fn owner_prompt(job: &Message) -> Option<&str> {
    (!job.request.starts_with(reminder::DELIVERY)).then_some(job.prompt.as_str())
}

fn has_arrival(previous: &[Message], next: &[Message]) -> bool {
    let mut newest = None;
    let mut pending = HashSet::new();
    for job in previous {
        newest = newest.max(job.id);
        if matches!(job.status.as_str(), "local" | "queued" | "running") {
            pending.insert(job.request.as_str());
        }
    }
    // A reminder arrives complete and can follow an older reply still in progress.
    next.iter().rev().any(|job| {
        (pending.contains(job.request.as_str())
            || (job.id > newest && job.request.starts_with(reminder::DELIVERY)))
            && job.reply().is_some()
    })
}

/// A development device can receive one invitation in its private container before launch.
pub struct StagedInvitation {
    path: PathBuf,
    original: std::fs::Metadata,
}

impl StagedInvitation {
    pub fn find(directory: &Path) -> Option<Self> {
        let path = directory.join("pending.meeseeks");
        let original = path.symlink_metadata().ok()?;
        (original.is_file()
            && original.nlink() == 1
            && original.mode() & 0o022 == 0
            && original.uid() == directory.metadata().ok()?.uid()
            && original.len() <= meeseeks_device::REQUEST_LIMIT as u64)
            .then_some(Self { path, original })
    }

    pub fn consume(self) -> std::io::Result<()> {
        let current = self.path.symlink_metadata()?;
        if (current.dev(), current.ino()) != (self.original.dev(), self.original.ino()) {
            return Err(std::io::Error::other("Invitation changed."));
        }
        std::fs::remove_file(self.path)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Page {
    #[default]
    Chat,
    Roster,
    Search,
    Settings,
    SignOut,
}

pub enum ImageSource {
    File(PathBuf),
    #[cfg(any(target_os = "ios", test))]
    Photo(tempfile::TempPath),
}

impl ImageSource {
    pub fn path(&self) -> &Path {
        match self {
            Self::File(path) => path,
            #[cfg(any(target_os = "ios", test))]
            Self::Photo(path) => path,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::File(path) => path.file_name().and_then(|n| n.to_str()).unwrap_or("Image"),
            #[cfg(any(target_os = "ios", test))]
            Self::Photo(_) => "Photo",
        }
    }
}

#[derive(Default)]
pub struct Chat {
    pub session: Option<Session>,
    pub _network: Option<crate::network::Monitor>,
    pub latest: Snapshot,
    pub loaded: bool,
    pub draft: TextEdit,
    pub recovery: HashMap<Agent, RecoveredDraft>,
    pub pending: Option<String>,
    pub invite: TextEdit,
    pub pairing: bool,
    pub signing_out: bool,
    pub routes: Routes,
    pub staged: Option<StagedInvitation>,
    pub query: TextEdit,
    pub matches: Option<Rc<[usize]>>,
    pub search_all: bool,
    pub page: Page,
    pub board: crate::roster::Board,
    pub sidebar_hidden: bool,
    pub keyboard: std::cell::OnceCell<crate::view::composer::Keyboard>,
    pub thread_pinned: bool,
    pub picker: Option<crate::reactions::Picker>,
    #[cfg(target_os = "ios")]
    pub editor_height: f32,
    pub settings_from_roster: bool,
    pub error: Option<Help>,
    pub looks: crate::settings::Looks,
    pub preferences: Option<PathBuf>,
    pub images: Option<ImageCache>,
    pub gallery: crate::character::Gallery,
    pub blink: Option<crate::character::Blink>,
    pub attachment: Option<(ImageSource, Image)>,
    pub offscreen: bool,
    pub reveal: Option<crate::notifications::Destination>,
    pub requested_older: Option<i64>,
    pub at_bottom: bool,
}

pub struct RecoveredDraft {
    pub name: String,
    pub text: String,
}

impl Chat {
    pub fn apply(&mut self, mut data: Snapshot) {
        if !data.paired || data.logout_failed {
            self.signing_out = false;
        }
        let failed = data.notice == Some(crate::session::Notice::CannotOpen);
        if !failed {
            self.recovery.clear();
        }
        if let (Some(base), Some(roster)) = (&self.preferences, &data.roster)
            && self.latest.roster.as_ref().map(|r| r.revision) != Some(roster.revision)
        {
            self.looks.load_custom(base, roster);
        }
        if data.paired && !self.latest.paired {
            self.draft = TextEdit::new(&data.draft);
            self.invite = TextEdit::default().secure();
            self.at_bottom = true;
        }
        if !data.paired {
            self.reveal = None;
            self.requested_older = None;
            self.picker = None;
            self.settings_from_roster = false;
        }
        if !data.paired && self.latest.paired {
            self.board = Default::default();
            if failed {
                self.keep_local_text();
            }
            self.routes.clear();
            self.close_panel();
            self.draft = TextEdit::default();
            self.pending = None;
            self.attachment = None;
            self.error = None;
        }
        if let Some(receipt) = data.sent.take() {
            // A later keystroke can arrive before the local database acknowledges the send.
            if self.pending.as_ref() == Some(&receipt) {
                if self.draft.text == receipt {
                    self.draft = TextEdit::default();
                }
                self.pending = None;
                self.attachment = None;
            }
        } else if data.send_failed {
            self.pending = None;
        }
        self.loaded = true;
        self.pairing = false;
        self.latest = data;
        if self.page == Page::Search {
            self.filter();
        }
        if self
            .picker
            .as_ref()
            .is_some_and(|p| p.message(self).is_none())
        {
            self.picker = None;
        }
        if self.requested_older != self.first_id()
            || !self.latest.has_more
            || self.latest.notice.is_some()
        {
            self.requested_older = None;
        }
    }

    pub fn update(&mut self, mut data: Snapshot, tx: &mut Tx) {
        if !self.routes.accepts(&self.latest, &data) {
            return;
        }
        let first_roster = self.latest.roster.is_none() && data.roster.is_some();
        data.selected = None;
        let located = data
            .located
            .take()
            .is_some_and(|id| self.reveal.as_ref().is_some_and(|link| link.job == id))
            || self.requested_older.is_some();
        let switched = self.latest.paired && data.paired && self.latest.agent != data.agent;
        if switched {
            self.change_agent(&data, tx);
        }
        let first = !self.loaded;
        let received = data.sent.is_some();
        if !first
            && !switched
            && !located
            && self.page == Page::Chat
            && self.at_bottom
            && !self.offscreen
            && self.latest.connected
            && data.connected
            && has_arrival(&self.latest.jobs, &data.jobs)
        {
            tx.animated();
        } else {
            tx.instant();
        }
        self.apply(data);
        if first_roster && !located && !switched {
            self.open_main(tx);
        }
        if let Some(staged) = self.staged.take() {
            if first && !self.latest.paired && self.latest.notice.is_none() {
                self.open_file(staged.path.clone());
                if self.pairing {
                    self.staged = Some(staged);
                }
            } else if !first && self.latest.paired && staged.consume().is_err() {
                self.error = Some(Help::new(
                    "Paired, with one loose end",
                    "Remove the temporary invitation from this device.",
                ));
            }
        }
        self.reveal_message(tx, located);
        if self.page == Page::Search && self.search_all && self.latest.notice.is_none() {
            self.search_history();
        } else if received && self.page == Page::Chat {
            tx.scroll_to_bottom("thread");
        }
    }

    fn filter(&mut self) {
        let needle = self.query.text.trim().to_lowercase();
        self.matches = (!needle.is_empty()).then(|| {
            self.latest
                .jobs
                .iter()
                .enumerate()
                .rev()
                .filter_map(|(i, m)| {
                    owner_prompt(m)
                        .into_iter()
                        .chain(m.reply())
                        .any(|text| text.to_lowercase().contains(&needle))
                        .then_some(i)
                })
                .collect()
        });
    }

    pub fn query_changed(&mut self, tx: &mut Tx) {
        self.picker = None;
        self.search_all = false;
        self.filter();
        tx.scroll_to_y("results", 0.);
    }

    pub fn search_history(&mut self) {
        self.search_all = self.latest.has_more && self.matches.is_some();
        self.older();
    }

    fn first_id(&self) -> Option<i64> {
        self.latest.jobs.iter().find_map(|job| job.id)
    }

    pub fn older(&mut self) {
        if self.requested_older.is_none()
            && self.latest.has_more
            && let Some(first) = self.first_id()
            && self.dispatch(Command::Older)
        {
            self.requested_older = Some(first);
        }
    }

    pub fn reveal_message(&mut self, tx: &mut Tx, located: bool) {
        let Some(link) = self.reveal.as_ref() else {
            return;
        };
        if !self.loaded || self.blocked() {
            return;
        }
        let id = link.job;
        if !self.latest.accepts_alert(id, &link.route) {
            self.reveal = None;
            return;
        }
        self.routes.navigated = true;
        if let Some(job) = self.latest.jobs.iter().find(|job| job.id == Some(id)) {
            tx.scroll_center_in("thread", job.request.clone());
            self.enter_chat(tx);
        } else if !located && self.session.is_some() {
            self.locate(id, tx);
        } else if self.first_id().is_some_and(|first| id < first) && self.latest.has_more {
            self.older();
        } else if self
            .latest
            .jobs
            .iter()
            .any(|job| job.id.is_some_and(|n| n > id))
        {
            // Never open a different record for an expired or inaccessible alert.
            self.reveal = None;
        }
    }

    pub fn dispatch(&mut self, action: Command) -> bool {
        let logout = matches!(action, Command::Logout);
        let registration = matches!(action, Command::Notifications(_) | Command::PushToken(_));
        if self.signing_out || (self.blocked() && !registration) || (logout && !self.latest.paired)
        {
            return false;
        }
        let navigation = matches!(action, Command::Select(_) | Command::Locate(_));
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.send(action).is_err())
        {
            self.error = Some(Help::new(
                "The session closed",
                "Copy any unsent text, then reopen Meeseeks.",
            ));
            return false;
        }
        if !navigation {
            self.error = None;
        }
        self.signing_out = logout;
        true
    }

    pub fn enter_chat(&mut self, tx: &mut Tx) {
        self.settings_from_roster = false;
        self.dismiss(tx);
    }

    pub fn dismiss(&mut self, tx: &mut Tx) {
        self.close_panel();
        tx.instant();
        tx.blur();
    }

    pub fn show_roster(&mut self, tx: &mut Tx) {
        self.routes.navigated = true;
        self.enter_chat(tx);
        self.page = Page::Roster;
        #[cfg(target_os = "ios")]
        crate::ios::blur();
    }

    pub fn show_settings(&mut self, tx: &mut Tx) {
        // Interpolating from the chat can leave the first iPhone frame without bodies or labels.
        tx.instant();
        if !matches!(self.page, Page::Settings | Page::SignOut) {
            self.settings_from_roster = self.page == Page::Roster;
        }
        self.reveal = None;
        self.picker = None;
        self.search_all = false;
        self.matches = None;
        self.page = Page::Settings;
        tx.blur();
    }

    pub fn show_search(&mut self, tx: &mut Tx) {
        tx.instant();
        self.settings_from_roster = false;
        self.reveal = None;
        self.picker = None;
        self.page = Page::Search;
        self.filter();
        #[cfg(not(target_os = "ios"))]
        tx.focus_when_shown("query", false);
        #[cfg(target_os = "ios")]
        tx.blur();
    }

    fn close_panel(&mut self) {
        self.reveal = None;
        self.picker = None;
        self.page = if std::mem::take(&mut self.settings_from_roster) {
            Page::Roster
        } else {
            Page::Chat
        };
        self.query = TextEdit::default();
        self.matches = None;
        self.search_all = false;
    }

    pub fn pair(&mut self) {
        if self.latest.paired || self.pairing || self.invite.text.trim().is_empty() {
            return;
        }
        let secret = self.invite.text.trim().to_owned();
        self.invite = TextEdit::default().secure();
        if !secret.starts_with('{') || !secret.ends_with('}') {
            self.error = Some(Help::INVALID_INVITATION);
            return;
        }
        self.pairing = self.dispatch(Command::Pair(secret));
    }

    pub fn open_file(&mut self, path: PathBuf) {
        if self.latest.paired || self.pairing {
            return;
        }
        if path.extension().and_then(|s| s.to_str()) == Some("meeseeks")
            && path.is_absolute()
            && let Some(file) = path.to_str()
        {
            self.invite = TextEdit::default().secure();
            self.pairing = self.dispatch(Command::Pair(file.to_owned()));
        } else {
            self.error = Some(Help::new(
                "That file isn’t an invite",
                "Choose a file that ends in .meeseeks.",
            ));
        }
    }

    pub fn choose_invitation(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions::new().filter("Invitation", &["meeseeks"]);
        tx.open_file(options, |state: &mut Self, result, _| match result {
            Ok(Some(path)) => state.open_file(path),
            Ok(None) => (),
            Err(_) => {
                state.error = Some(Help::new(
                    "Can’t read that invite",
                    "Paste the invitation text instead.",
                ))
            }
        });
    }

    pub fn changed(&mut self, _: &mut Tx) {
        self.reveal = None;
        if self.session.is_some() && self.latest.paired && !self.draft.is_composing() {
            self.dispatch(Command::Draft(self.draft.text.clone()));
        }
    }

    pub fn can_send(&self) -> bool {
        self.latest.paired
            && !self.blocked()
            && self.board.active.is_none()
            && self.available(self.latest.agent)
            && self.pending.is_none()
            && self
                .attachment
                .as_ref()
                .is_none_or(|(_, image)| image.is_ready() && image.error().is_none())
            && !self.draft.is_composing()
            && (!self.draft.text.trim().is_empty() || self.attachment.is_some())
    }

    pub fn submit(&mut self, tx: &mut Tx) {
        if tx.key_repeat() || !self.can_send() {
            return;
        }
        let message = self.draft.text.clone();
        let action = match &self.attachment {
            Some((source, _)) => Command::SendImage {
                prompt: message.clone(),
                path: source.path().to_owned(),
            },
            None => Command::Send(message.clone()),
        };
        if self.dispatch(action) {
            self.reveal = None;
            self.pending = Some(message);
        }
    }

    pub fn choose_attachment(&mut self, tx: &mut Tx) {
        let origin = self.routes.generation;
        let options = FileDialogOptions::new().filter(
            "Text or image",
            &["txt", "md", "csv", "json", "png", "jpg", "jpeg"],
        );
        tx.open_file(options, move |state: &mut Self, result, tx| match result {
            _ if !state.current(origin) => (),
            Ok(Some(path)) if state.latest.paired && state.pending.is_none() => {
                if let Err(err) = state.import(ImageSource::File(path), tx) {
                    state.error = Some(err);
                }
            }
            Ok(_) => (),
            Err(_) => {
                state.error = Some(Help::new(
                    "Can’t open the file picker",
                    "Try again or paste the text in your message.",
                ))
            }
        });
    }

    #[cfg(any(target_os = "ios", test))]
    pub fn receive_photo(
        &mut self,
        origin: u64,
        result: Result<tempfile::TempPath, Help>,
        tx: &mut Tx,
    ) {
        if self.current(origin)
            && self.latest.paired
            && self.pending.is_none()
            && let Err(error) = result.and_then(|file| self.import(ImageSource::Photo(file), tx))
        {
            self.error = Some(error);
        }
    }

    fn import(&mut self, source: ImageSource, tx: &mut Tx) -> Result<(), Help> {
        let path = source.path();
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        let info = path.symlink_metadata().map_err(|_| {
            Help::new(
                "Can’t find that file",
                "Check its location and choose it again.",
            )
        })?;
        if !info.is_file() {
            return Err(Help::new(
                "That’s not a file",
                "Choose a PNG, JPEG or text file.",
            ));
        }
        self.error = None;
        match extension.as_str() {
            "png" | "jpg" | "jpeg" => {
                if info.len() > meeseeks_device::image::MAX_BYTES as u64 {
                    return Err(Help::new(
                        "That image is too big",
                        "Choose a PNG or JPEG up to 5 MiB.",
                    ));
                }
                let cache = self.images.as_ref().ok_or(Help::IMAGE)?;
                let limits = rune::ImageLimits::new().with_max_source_pixels(20_000_000);
                let preview = cache.file_scaled_with_limits(path, 48., 3., limits);
                self.attachment = Some((source, preview));
            }
            "txt" | "md" | "csv" | "json" => {
                // Inline text so the user can inspect exactly what leaves the device.
                const LIMIT: usize = 48 * 1024;
                let mut contents = String::new();
                std::fs::File::open(path)
                    .and_then(|f| f.take(LIMIT as u64 + 1).read_to_string(&mut contents))
                    .map_err(|_| {
                        Help::new(
                            "Can’t read that text",
                            "Save the file as UTF-8 and try again.",
                        )
                    })?;
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Document");
                let sep = if self.draft.text.is_empty() {
                    ""
                } else {
                    "\n\n"
                };
                if self.draft.text.len() + name.len() + sep.len() + 1 + contents.len() > LIMIT {
                    return Err(Help::FILE_LIMIT);
                }
                self.draft = TextEdit::new(format!("{}{sep}{name}\n{contents}", self.draft.text));
                self.changed(tx);
            }
            _ => {
                return Err(Help::new(
                    "Can’t use that format",
                    "Choose a PNG, JPEG or text file.",
                ));
            }
        }
        self.focus_draft(tx);
        Ok(())
    }

    pub fn focus_draft(&self, _tx: &mut Tx) {
        #[cfg(not(target_os = "ios"))]
        _tx.focus("message", false);
        #[cfg(target_os = "ios")]
        crate::ios::focus_draft();
    }
}
