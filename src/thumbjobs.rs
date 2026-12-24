//! Trim now, Remove all and switching thumbnails off: the work on the kept thumbnails that someone
//! asks for, on a thread of its own.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;

use crate::thumbstore::{self, Store, Usage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ThumbJob {
    Trim,
    RemoveAll,
}

/// The work under way, if any.
#[derive(Default)]
pub struct Jobs {
    running: Option<JoinHandle<()>>,
    /// Whether it's removing everything, which is finished before Waypoint closes.
    removing: bool,
    started: bool,
}

impl Jobs {
    pub fn busy(&self) -> bool {
        self.running.as_ref().is_some_and(|work| !work.is_finished())
    }

    /// Starts a job and hands `done` what it freed. Returns false, having done nothing, while
    /// another is under way.
    pub fn start(&mut self, store: Arc<Store>, job: ThumbJob, done: impl FnOnce(Usage) + Send + 'static) -> bool {
        if self.busy() {
            return false;
        }
        self.removing = job == ThumbJob::RemoveAll;
        self.running = Some(std::thread::spawn(move || {
            done(match job {
                ThumbJob::Trim => store.trim(&thumbstore::presence),
                ThumbJob::RemoveAll => store.clear(),
            });
        }));
        true
    }

    /// Empties a store that's being switched off, and hands `done` what that freed, if anything.
    /// This is never refused: it's safe beside a trim or a removal that's still going.
    pub fn switch_off(&mut self, store: Arc<Store>, done: impl FnOnce(Usage) + Send + 'static) {
        self.removing = true;
        self.running = Some(std::thread::spawn(move || {
            let freed = store.close();
            if freed.count > 0 {
                done(freed);
            }
        }));
    }

    /// Called as Waypoint starts, and does nothing after the first time. With thumbnails switched
    /// off, any still in the folder (from a run that was killed, or another Waypoint) are removed.
    pub fn at_start(&mut self, keep: bool, folder: Option<PathBuf>) {
        if std::mem::replace(&mut self.started, true) || keep {
            return;
        }
        let Some(folder) = folder else { return };
        self.removing = true;
        self.running = Some(std::thread::spawn(move || {
            // Opening a store would make the folder, so one that isn't there is left that way.
            if folder.is_dir() {
                Store::open(folder, 0).close();
            }
        }));
    }

    /// Waits for a removal, as Waypoint closes. A trim is left: it can take long on a network
    /// share, and whatever it hasn't reached is looked at next time.
    pub fn finish(&mut self) {
        if self.removing {
            if let Some(work) = self.running.take() {
                let _ = work.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::sandbox;
    use crate::thumbstore::{Store, Usage};
    use std::path::Path;
    use std::sync::{mpsc, Arc};

    fn filled(root: &Path, pictures: &[&Path]) -> Arc<Store> {
        let store = Arc::new(Store::open(root.to_path_buf(), 10 << 20));
        for path in pictures {
            assert!(store.put(path, (1, None), &image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]))));
        }
        store
    }

    fn files(folder: &Path) -> usize {
        std::fs::read_dir(folder).map(|all| all.flatten().filter(|file| file.file_name() != thumbstore::OFF).count()).unwrap_or(0)
    }

    #[test]
    fn a_second_job_waits_for_the_first_to_finish() {
        let dir = sandbox("jobs-twice");
        let store = filled(&dir.join("kept"), &[Path::new("/p/a.jpg")]);
        let (hold, held) = mpsc::channel::<()>();
        let mut jobs = Jobs::default();
        assert!(jobs.start(store.clone(), ThumbJob::RemoveAll, move |_| {
            let _ = held.recv();
        }));
        assert!(jobs.busy());
        assert!(!jobs.start(store.clone(), ThumbJob::Trim, |_| panic!("started twice")));
        hold.send(()).unwrap();
        jobs.finish();
        assert!(!jobs.busy());
        assert!(jobs.start(store, ThumbJob::Trim, |_| {}));
    }

    #[test]
    fn trim_and_remove_all_say_what_they_freed() {
        let dir = sandbox("jobs-report");
        let here = dir.join("here.jpg");
        std::fs::write(&here, b"x").unwrap();
        // The folder is there without it, so it has gone.
        let store = filled(&dir.join("kept"), &[&dir.join("gone.jpg"), Path::new("/no/such/drive/a.jpg")]);
        let (tx, rx) = mpsc::channel::<Usage>();
        let mut jobs = Jobs::default();
        for (job, count, left) in [(ThumbJob::Trim, 1, 1), (ThumbJob::RemoveAll, 1, 0)] {
            let tx = tx.clone();
            assert!(jobs.start(store.clone(), job, move |freed| tx.send(freed).unwrap()));
            assert_eq!(rx.recv().unwrap().count, count);
            assert_eq!(store.usage().count, left);
            while jobs.busy() {
                std::thread::yield_now();
            }
        }
        assert_eq!(files(&dir.join("kept")), 0);
    }

    #[test]
    fn switching_off_leaves_the_folder_empty_and_says_how_much_went() {
        let dir = sandbox("jobs-off");
        let store = filled(&dir.join("kept"), &[Path::new("/p/a.jpg")]);
        store.flush();
        let (tx, rx) = mpsc::channel::<Usage>();
        let mut jobs = Jobs::default();
        jobs.switch_off(store.clone(), move |freed| tx.send(freed).unwrap());
        jobs.finish();
        assert_eq!(files(&dir.join("kept")), 0);
        assert!(!store.put(Path::new("/p/b.jpg"), (1, None), &image::RgbaImage::new(8, 8)));
        assert_eq!(rx.recv().unwrap().count, 1);
    }

    #[test]
    fn switching_off_with_nothing_kept_says_nothing() {
        let dir = sandbox("jobs-off-empty");
        let store = filled(&dir.join("kept"), &[]);
        let mut jobs = Jobs::default();
        jobs.switch_off(store, |_| panic!("nothing to say"));
        jobs.running.take().unwrap().join().unwrap();
    }

    /// Left behind by a run that was killed, or by another Waypoint.
    #[test]
    fn starting_with_thumbnails_off_empties_the_folder() {
        let dir = sandbox("jobs-start-off");
        filled(&dir.join("kept"), &[Path::new("/p/a.jpg")]).flush();
        let mut jobs = Jobs::default();
        jobs.at_start(false, Some(dir.join("kept")));
        jobs.finish();
        assert_eq!(files(&dir.join("kept")), 0);
        // Another Waypoint that's still open is told too.
        assert!(dir.join("kept").join(thumbstore::OFF).exists());
        // A folder that was never made isn't made now.
        let mut jobs = Jobs::default();
        jobs.at_start(false, Some(dir.join("never")));
        jobs.finish();
        assert!(!dir.join("never").exists());
    }

    #[test]
    fn starting_with_thumbnails_on_removes_nothing() {
        let dir = sandbox("jobs-start-on");
        filled(&dir.join("kept"), &[Path::new("/p/a.jpg")]).flush();
        let before = files(&dir.join("kept"));
        let mut jobs = Jobs::default();
        jobs.at_start(true, Some(dir.join("kept")));
        // Only the first call is the start: switching off later is `switch_off`'s to do.
        jobs.at_start(false, Some(dir.join("kept")));
        assert!(!jobs.busy());
        jobs.finish();
        assert_eq!(files(&dir.join("kept")), before);
    }
}
