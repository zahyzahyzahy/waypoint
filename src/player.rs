//! Plays sound files from the inspector, using what the system already has, so no sound library
//! is built in. On Windows that's the Media Control Interface, driven from a thread of its own;
//! on a Mac it's the `afplay` tool. Elsewhere there's no player here, and the inspector offers to
//! open the file in the system's own player instead. Video always opens in the system's player.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub playing: bool,
    pub paused: bool,
    /// In seconds.
    pub position: f64,
    pub length: Option<f64>,
    pub can_seek: bool,
    pub error: Option<String>,
    /// Which play this is about, so news of an earlier sound ending can't stop the next one.
    track: u64,
}

#[derive(Default)]
pub struct Player {
    current: Option<PathBuf>,
    engine: Option<engine::Engine>,
    /// The panel whose inspector started it.
    pub owner: u64,
    /// The item it was started for, which may be inside an archive while what plays is a copy.
    pub origin: Option<PathBuf>,
}

impl Player {
    /// Whether sound can be played inside Waypoint on this system.
    pub fn available() -> bool {
        engine::AVAILABLE
    }

    /// The file that's playing or paused, if any.
    pub fn current(&self) -> Option<&Path> {
        self.current.as_deref()
    }

    pub fn play(&mut self, path: &Path, length: Option<f64>) {
        if !engine::AVAILABLE {
            return;
        }
        let engine = self.engine.get_or_insert_with(engine::Engine::new);
        engine.play(path, length);
        self.current = Some(path.to_path_buf());
    }

    pub fn toggle_pause(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.toggle_pause();
        }
    }

    pub fn seek(&mut self, seconds: f64) {
        if let Some(engine) = &mut self.engine {
            engine.seek(seconds.max(0.0));
        }
    }

    pub fn stop(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.stop();
        }
        self.current = None;
    }

    /// How it's going. Once a sound has played to the end it's let go, so the file isn't held
    /// open and the inspector offers to play it again from the start.
    pub fn status(&mut self) -> Status {
        let status = match (&self.current, &mut self.engine) {
            (Some(_), Some(engine)) => engine.status(),
            _ => Status::default(),
        };
        if finished(&status) {
            self.current = None;
        }
        status
    }
}

/// A sound that's neither playing nor paused, and didn't fail (an error is kept on show), is done.
fn finished(status: &Status) -> bool {
    !status.playing && status.error.is_none()
}

/// Minutes and seconds, or hours too for long recordings.
pub fn format_time(seconds: f64) -> String {
    let whole = if seconds.is_finite() { seconds.max(0.0).round() as u64 } else { 0 };
    let (hours, minutes, seconds) = (whole / 3600, whole / 60 % 60, whole % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(windows)]
mod engine {
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::Status;

    pub const AVAILABLE: bool = true;
    const ALIAS: &str = "waypoint_sound";

    enum Command {
        Play(PathBuf, u64),
        Pause,
        Resume,
        Seek(f64),
        Stop,
    }

    pub struct Engine {
        commands: Sender<Command>,
        status: Arc<Mutex<Status>>,
        /// Counts the plays asked for.
        track: u64,
    }

    impl Engine {
        pub fn new() -> Engine {
            let (commands, receive) = std::sync::mpsc::channel();
            let status = Arc::new(Mutex::new(Status::default()));
            let shared = status.clone();
            std::thread::spawn(move || run(&receive, &shared));
            Engine { commands, status, track: 0 }
        }

        pub fn play(&mut self, path: &Path, length: Option<f64>) {
            self.track += 1;
            if let Ok(mut status) = self.status.lock() {
                *status = Status { playing: true, length, can_seek: true, track: self.track, ..Status::default() };
            }
            let _ = self.commands.send(Command::Play(path.to_path_buf(), self.track));
        }

        pub fn toggle_pause(&mut self) {
            let paused = self.status.lock().is_ok_and(|status| status.paused);
            let _ = self.commands.send(if paused { Command::Resume } else { Command::Pause });
        }

        pub fn seek(&mut self, seconds: f64) {
            let _ = self.commands.send(Command::Seek(seconds));
        }

        pub fn stop(&mut self) {
            let _ = self.commands.send(Command::Stop);
            if let Ok(mut status) = self.status.lock() {
                *status = Status { track: self.track, ..Status::default() };
            }
        }

        pub fn status(&mut self) -> Status {
            self.status.lock().map(|status| status.clone()).unwrap_or_default()
        }
    }

    /// Sends one command string to the Media Control Interface and returns its answer.
    fn mci(command: &str) -> Result<String, u32> {
        use windows::core::HSTRING;
        use windows::Win32::Media::Multimedia::mciSendStringW;
        let mut answer = [0u16; 128];
        let error = unsafe { mciSendStringW(&HSTRING::from(command), Some(&mut answer), None) };
        if error != 0 {
            return Err(error);
        }
        let end = answer.iter().position(|&unit| unit == 0).unwrap_or(answer.len());
        Ok(String::from_utf16_lossy(&answer[..end]))
    }

    /// Windows's own words for an error, up to the end of the first sentence.
    fn error_text(error: u32) -> String {
        use windows::Win32::Media::Multimedia::mciGetErrorStringW;
        let mut text = [0u16; 256];
        let known = unsafe { mciGetErrorStringW(error, &mut text) }.as_bool();
        let end = text.iter().position(|&unit| unit == 0).unwrap_or(0);
        let text = String::from_utf16_lossy(&text[..end]);
        match text.split_once(". ") {
            Some((first, _)) if known => format!("{first}."),
            _ if known && !text.is_empty() => text,
            _ => "Windows couldn't play this file".to_owned(),
        }
    }

    fn milliseconds(command: &str) -> Option<f64> {
        mci(command).ok()?.trim().parse::<f64>().ok().map(|ms| ms / 1000.0)
    }

    fn run(commands: &Receiver<Command>, status: &Mutex<Status>) {
        // The player behind the "mpegvideo" device is built from COM parts.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        let mut open = false;
        // The play being worked on; news about any other is out of date.
        let mut track = 0;
        // Seeking stops the device, so after a seek while paused it says "stopped" though it's
        // really waiting to carry on from there.
        let mut held = false;
        // It said "stopped" last time it was asked, too.
        let mut stopped_before = false;
        let update = |track: u64, change: &dyn Fn(&mut Status)| {
            if let Ok(mut status) = status.lock() {
                if status.track == track {
                    change(&mut status);
                }
            }
        };
        loop {
            let command = match commands.recv_timeout(Duration::from_millis(200)) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    if open {
                        let _ = mci(&format!("close {ALIAS}"));
                    }
                    return;
                }
            };
            match command {
                Some(Command::Play(path, play)) => {
                    if open {
                        let _ = mci(&format!("close {ALIAS}"));
                    }
                    track = play;
                    held = false;
                    stopped_before = false;
                    // Paths can't hold a double quote on Windows, so quoting it is enough.
                    // The general player handles most formats; failing that, Windows picks by the ending.
                    let opened = mci(&format!("open \"{}\" type mpegvideo alias {ALIAS}", path.display()))
                        .or_else(|_| mci(&format!("open \"{}\" alias {ALIAS}", path.display())));
                    open = opened.is_ok();
                    if open {
                        let _ = mci(&format!("set {ALIAS} time format milliseconds"));
                        let length = milliseconds(&format!("status {ALIAS} length")).filter(|&l| l > 0.0);
                        let played = mci(&format!("play {ALIAS}"));
                        if played.is_err() {
                            let _ = mci(&format!("close {ALIAS}"));
                            open = false;
                        }
                        update(track, &|s| {
                            s.length = length.or(s.length);
                            s.playing = played.is_ok();
                            s.error = played.as_ref().err().map(|&error| error_text(error));
                        });
                    } else {
                        let error = opened.err().map(error_text);
                        update(track, &|s| {
                            *s = Status { error: error.clone(), track: s.track, ..Status::default() };
                        });
                    }
                }
                Some(Command::Pause) if open => {
                    let _ = mci(&format!("pause {ALIAS}"));
                }
                Some(Command::Resume) if open => {
                    // Without "from", it carries on from wherever it was paused or moved to.
                    let _ = mci(&format!("play {ALIAS}"));
                    held = false;
                }
                Some(Command::Seek(seconds)) if open => {
                    let mode = mci(&format!("status {ALIAS} mode")).unwrap_or_default();
                    let _ = mci(&format!("seek {ALIAS} to {}", (seconds * 1000.0) as u64));
                    if mode == "playing" {
                        let _ = mci(&format!("play {ALIAS}"));
                    } else {
                        held = true;
                    }
                }
                Some(Command::Stop) => {
                    if open {
                        let _ = mci(&format!("close {ALIAS}"));
                    }
                    open = false;
                    held = false;
                }
                _ => {}
            }
            if open {
                let mode = mci(&format!("status {ALIAS} mode")).unwrap_or_default();
                let position = milliseconds(&format!("status {ALIAS} position")).unwrap_or(0.0);
                let stopped = mode == "stopped" && !held;
                if stopped && stopped_before {
                    // It played to the end. Closing lets go of the file, so it can be moved or
                    // deleted, and the next play starts from the beginning.
                    let _ = mci(&format!("close {ALIAS}"));
                    open = false;
                    update(track, &|s| {
                        s.position = 0.0;
                        s.paused = false;
                        s.playing = false;
                    });
                } else {
                    update(track, &|s| {
                        s.position = position;
                        s.paused = mode == "paused" || held;
                        s.playing = matches!(mode.as_str(), "playing" | "paused" | "seeking") || held || stopped;
                    });
                }
                stopped_before = stopped;
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod engine {
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use super::Status;

    pub const AVAILABLE: bool = true;

    #[derive(Default)]
    pub struct Engine {
        child: Option<Child>,
        started: Option<Instant>,
        paused_at: Option<Instant>,
        paused_for: Duration,
        length: Option<f64>,
        error: Option<String>,
    }

    impl Engine {
        pub fn new() -> Engine {
            Engine::default()
        }

        pub fn play(&mut self, path: &Path, length: Option<f64>) {
            self.stop();
            self.length = length;
            match Command::new("/usr/bin/afplay").arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                Ok(child) => {
                    self.child = Some(child);
                    self.started = Some(Instant::now());
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }

        fn signal(&self, which: &str) {
            if let Some(child) = &self.child {
                let _ = Command::new("/bin/kill").arg(which).arg(child.id().to_string()).status();
            }
        }

        pub fn toggle_pause(&mut self) {
            if self.child.is_none() {
                return;
            }
            match self.paused_at.take() {
                Some(since) => {
                    self.signal("-CONT");
                    self.paused_for += since.elapsed();
                }
                None => {
                    self.signal("-STOP");
                    self.paused_at = Some(Instant::now());
                }
            }
        }

        /// `afplay` can't start part way through, so there's no seeking on a Mac.
        pub fn seek(&mut self, _seconds: f64) {}

        pub fn stop(&mut self) {
            if let Some(mut child) = self.child.take() {
                // A stopped program has to be woken to hear that it should end.
                let _ = Command::new("/bin/kill").arg("-CONT").arg(child.id().to_string()).status();
                let _ = child.kill();
                let _ = child.wait();
            }
            *self = Engine::default();
        }

        pub fn status(&mut self) -> Status {
            let finished = self.child.as_mut().is_some_and(|child| !matches!(child.try_wait(), Ok(None)));
            if finished {
                self.child = None;
            }
            let playing = self.child.is_some();
            let paused = self.paused_at.is_some();
            let elapsed = self.started.map_or(Duration::ZERO, |started| {
                let now = self.paused_at.unwrap_or_else(Instant::now);
                now.saturating_duration_since(started).saturating_sub(self.paused_for)
            });
            Status { playing, paused, position: if playing { elapsed.as_secs_f64() } else { 0.0 }, length: self.length, can_seek: false, error: self.error.clone(), ..Status::default() }
        }
    }

    impl Drop for Engine {
        fn drop(&mut self) {
            if self.child.is_some() {
                self.stop();
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod engine {
    use std::path::Path;

    use super::Status;

    pub const AVAILABLE: bool = false;

    pub struct Engine;

    impl Engine {
        pub fn new() -> Engine {
            Engine
        }

        pub fn play(&mut self, _path: &Path, _length: Option<f64>) {}

        pub fn toggle_pause(&mut self) {}

        pub fn seek(&mut self, _seconds: f64) {}

        pub fn stop(&mut self) {}

        pub fn status(&mut self) -> Status {
            Status::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_minutes_and_seconds() {
        assert_eq!(format_time(0.0), "0:00");
        assert_eq!(format_time(59.6), "1:00");
        assert_eq!(format_time(225.0), "3:45");
        assert_eq!(format_time(3725.0), "1:02:05");
        assert_eq!(format_time(f64::NAN), "0:00");
        assert_eq!(format_time(-4.0), "0:00");
    }

    #[test]
    fn a_new_player_is_idle() {
        let mut player = Player::default();
        assert_eq!(player.current(), None);
        assert_eq!(player.status(), Status::default());
        player.toggle_pause();
        player.stop();
        assert_eq!(player.current(), None);
    }

    /// A sound that has played to the end is let go of; one that failed keeps its error on show.
    #[test]
    fn a_finished_sound_is_let_go() {
        assert!(finished(&Status::default()));
        assert!(!finished(&Status { playing: true, ..Status::default() }));
        assert!(!finished(&Status { playing: true, paused: true, position: 12.0, ..Status::default() }));
        assert!(!finished(&Status { error: Some("Windows couldn't play this file".to_owned()), ..Status::default() }));
    }

    /// Plays a short, silent sound made for the test to its end, and checks the file is released.
    #[cfg(windows)]
    #[test]
    fn playing_to_the_end_releases_the_file() {
        let folder = std::env::temp_dir().join(format!("waypoint-player-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("silence.wav");
        let (rate, samples) = (8000u32, 2400u32);
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(samples * 2).to_le_bytes());
        wav.resize(wav.len() + samples as usize * 2, 0);
        std::fs::write(&path, wav).unwrap();

        let mut player = Player::default();
        player.play(&path, Some(0.3));
        let started = std::time::Instant::now();
        while player.current().is_some() && started.elapsed() < std::time::Duration::from_secs(10) {
            let status = player.status();
            if status.error.is_some() {
                // No sound device here: nothing more can be checked.
                player.stop();
                std::fs::remove_dir_all(&folder).unwrap();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(player.current(), None, "still playing after 10 seconds");
        // Closing happens on the player's own thread just before it says so; give it a moment.
        let released = (0..40).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::remove_file(&path).is_ok()
        });
        assert!(released, "the finished sound is still held open");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

