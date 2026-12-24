//! How far an update has got, what the note in the status bar says about it, and what a click on
//! the note does.

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Stage {
    /// No newer version is known.
    #[default]
    Nothing,
    /// A newer version is out. `here` is whether this Waypoint can be replaced where it is.
    Found { version: String, here: bool },
    /// Being fetched and checked; `percent` is how much has arrived.
    Fetching { version: String, percent: u8 },
    /// The new version is checked and waiting beside the old one.
    Ready { version: String },
    /// The swap is under way.
    Restarting { version: String },
    /// The new version is running and waits for this one to close.
    Reopened { version: String },
    Failed { version: String, why: String },
}

/// What a click on the note asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Click {
    Nothing,
    OpenPage,
    Fetch,
    /// Fetch again from the start, asking GitHub afresh.
    Retry,
    Stop,
    Restart,
}

/// The note in the status bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub text: String,
    pub hint: String,
    pub is_error: bool,
}

impl Stage {
    /// What a click does now. `busy` is while a copy, move or transfer is under way.
    pub fn click(&self, busy: bool) -> Click {
        match self {
            Stage::Found { here: true, .. } => Click::Fetch,
            Stage::Found { here: false, .. } => Click::OpenPage,
            Stage::Fetching { .. } => Click::Stop,
            Stage::Ready { .. } if !busy => Click::Restart,
            Stage::Failed { .. } => Click::Retry,
            Stage::Nothing | Stage::Ready { .. } | Stage::Restarting { .. } | Stage::Reopened { .. } => Click::Nothing,
        }
    }

    pub fn note(&self, busy: bool) -> Option<Note> {
        let (text, hint) = match self {
            Stage::Nothing => return None,
            Stage::Found { version, here: true } => (format!("Waypoint {version} is out. Update"), "Click to download it. Nothing changes until you restart".to_owned()),
            Stage::Found { version, here: false } => (format!("Waypoint {version} is out"), "A newer version is ready. This copy can't replace itself where it is, so click to open the download page".to_owned()),
            Stage::Fetching { version, percent } => (format!("Updating to {version}… {percent}%"), "Downloading and checking the new version. Click to stop".to_owned()),
            Stage::Ready { version } if busy => ("Restart to update when the copying is done".to_owned(), format!("Waypoint {version} is ready. Restarting now would cut off what's being copied, moved or transferred")),
            Stage::Ready { version } => ("Restart to update".to_owned(), format!("Waypoint {version} is ready. Click to close this window and open the new version. Other Waypoint windows keep the old version until you reopen them")),
            Stage::Restarting { version } => (format!("Starting {version}…"), "This window closes once the new version is running".to_owned()),
            Stage::Reopened { version } if busy => (format!("Updated to {version}"), "This window closes when the copying is done".to_owned()),
            Stage::Reopened { version } => (format!("Updated to {version}"), "This window is closing".to_owned()),
            Stage::Failed { version, why } => (format!("Couldn't update to {version}. {why}"), format!("{why} This version still works as before. Click to try again")),
        };
        Some(Note { text, hint, is_error: matches!(self, Stage::Failed { .. }) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version() -> String {
        "0.4.0".to_owned()
    }

    fn text(stage: &Stage, busy: bool) -> String {
        stage.note(busy).unwrap().text
    }

    #[test]
    fn nothing_is_said_until_a_newer_version_is_found() {
        assert_eq!(Stage::Nothing.note(false), None);
        assert_eq!(Stage::Nothing.click(false), Click::Nothing);
    }

    #[test]
    fn a_newer_version_is_offered_or_only_told_of_where_it_can_not_be_put_in() {
        let here = Stage::Found { version: version(), here: true };
        assert_eq!((text(&here, false), here.click(false)), ("Waypoint 0.4.0 is out. Update".into(), Click::Fetch));
        let elsewhere = Stage::Found { version: version(), here: false };
        assert_eq!((text(&elsewhere, false), elsewhere.click(false)), ("Waypoint 0.4.0 is out".into(), Click::OpenPage));
    }

    #[test]
    fn a_click_stops_the_download() {
        let stage = Stage::Fetching { version: version(), percent: 42 };
        assert_eq!((text(&stage, true), stage.click(true)), ("Updating to 0.4.0… 42%".into(), Click::Stop));
    }

    #[test]
    fn a_copy_under_way_holds_back_the_restart_and_the_note_says_so() {
        let stage = Stage::Ready { version: version() };
        assert_eq!((text(&stage, false), stage.click(false)), ("Restart to update".into(), Click::Restart));
        assert_eq!((text(&stage, true), stage.click(true)), ("Restart to update when the copying is done".into(), Click::Nothing));
        // The other windows are spoken of where the restart is offered.
        assert!(stage.note(false).unwrap().hint.contains("Other Waypoint windows"));
    }

    #[test]
    fn clicks_during_the_restart_do_nothing() {
        for stage in [Stage::Restarting { version: version() }, Stage::Reopened { version: version() }] {
            assert_eq!(stage.click(false), Click::Nothing);
            assert!(stage.note(false).is_some_and(|note| !note.is_error));
        }
    }

    #[test]
    fn a_failure_says_why_and_a_click_tries_again() {
        let stage = Stage::Failed { version: version(), why: "The connection dropped.".into() };
        let note = stage.note(false).unwrap();
        assert!(note.is_error && note.text.contains("The connection dropped."), "{note:?}");
        // The note may be cut short, so the reason is in the hint too.
        assert!(note.hint.starts_with("The connection dropped."), "{note:?}");
        assert_eq!(stage.click(false), Click::Retry);
    }
}
