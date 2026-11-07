use super::*;
use std::fs;
use std::io::Write;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

use scan::Indexer;
use search::{parse, run};
use store::{stamp_of, write_file, Index, Item, DIR, NONE};

/// A folder of made-up files in the system's temporary folder, removed afterwards.
struct Sandbox(PathBuf);

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let dir = std::env::temp_dir().join(format!("waypoint-index-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Sandbox(dir)
    }

    fn file(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn sized(&self, relative: &str, bytes: usize) -> PathBuf {
        self.file(relative, &"x".repeat(bytes))
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config(roots: &[PathBuf]) -> Config {
    Config::new(roots, &["node_modules".to_owned()], &["tmp".to_owned()], false, None)
}

fn build(config: Config) -> Indexer {
    let mut indexer = Indexer::new(Arc::new(RwLock::new(Index::default())), config);
    indexer.sync_roots();
    indexer.finish();
    indexer
}

fn now() -> i64 {
    stamp_of(Some(SystemTime::now()))
}

/// The names found, in the order they came.
fn find_in(index: &Index, text: &str, sort: ResultSort) -> Vec<String> {
    let query = parse(text, now());
    run(index, &query, query.sort.unwrap_or(sort), MOST_RESULTS, now(), &AtomicBool::new(false)).ids.iter().map(|&id| index.name(id).to_owned()).collect()
}

fn find(indexer: &Indexer, text: &str) -> Vec<String> {
    let mut names = find_in(&indexer.data.read().unwrap(), text, ResultSort::Name);
    names.sort();
    names
}

fn sample() -> Sandbox {
    let sandbox = Sandbox::new(&format!("sample-{}", std::thread::current().name().unwrap_or("x").replace("::", "-")));
    sandbox.sized("docs/report 2024.pdf", 3000);
    sandbox.file("docs/notes.txt", "remember the milk");
    sandbox.file("docs/old notes backup.txt", "older things");
    sandbox.sized("photos/beach.jpg", 20_000);
    sandbox.sized("photos/2023/party.png", 500);
    sandbox.file("node_modules/lib.js", "left out");
    sandbox.file("scratch.tmp", "left out");
    sandbox
}

#[test]
fn building_finds_everything_except_what_is_left_out() {
    let sandbox = sample();
    let indexer = build(config(std::slice::from_ref(&sandbox.0)));
    let index = indexer.data.read().unwrap();
    // docs, photos, photos/2023 and five files.
    assert_eq!(index.live(), 8);
    assert!(index.find(&sandbox.0.join("photos/2023/party.png")).is_some());
    assert!(index.find(&sandbox.0.join("node_modules")).is_none(), "a left-out folder isn't indexed");
    assert!(index.find(&sandbox.0.join("scratch.tmp")).is_none(), "a left-out ending isn't indexed");
    let party = index.find(&sandbox.0.join("photos/2023/party.png")).unwrap();
    assert_eq!(index.path(party), sandbox.0.join("photos").join("2023").join("party.png"));
    assert_eq!(index.size_of(party), 500);
}

#[test]
fn every_word_must_be_in_the_name_or_the_folders_above() {
    let sandbox = sample();
    let indexer = build(config(std::slice::from_ref(&sandbox.0)));
    assert_eq!(find(&indexer, "party"), ["party.png"]);
    assert_eq!(find(&indexer, "photos party"), ["party.png"]);
    assert_eq!(find(&indexer, "2023 PARTY"), ["party.png"], "case doesn't matter");
    assert!(find(&indexer, "beach party").is_empty());
    assert_eq!(find(&indexer, "notes"), ["notes.txt", "old notes backup.txt"]);
    assert_eq!(find(&indexer, "notes -backup"), ["notes.txt"]);
    assert_eq!(find(&indexer, "\"old notes\""), ["old notes backup.txt"], "quotes keep words together");
    assert_eq!(find(&indexer, "photos"), ["2023", "beach.jpg", "party.png", "photos"]);
    assert!(find(&indexer, "").is_empty(), "nothing typed finds nothing");
}

#[test]
fn filters_narrow_things_down() {
    let sandbox = sample();
    let old = sandbox.file("photos/old.gif", "gif");
    fs::File::options().write(true).open(&old).unwrap().set_modified(SystemTime::now() - Duration::from_secs(40 * 86_400)).unwrap();
    let indexer = build(config(std::slice::from_ref(&sandbox.0)));
    assert_eq!(find(&indexer, "ext:pdf"), ["report 2024.pdf"]);
    assert_eq!(find(&indexer, "ext:jpg,png"), ["beach.jpg", "party.png"]);
    assert_eq!(find(&indexer, "type:image"), ["beach.jpg", "old.gif", "party.png"]);
    assert_eq!(find(&indexer, "type:folder"), ["2023", "docs", "photos"]);
    assert_eq!(find(&indexer, "size:>2kb"), ["beach.jpg", "report 2024.pdf"]);
    assert_eq!(find(&indexer, "size:1kb..5kb"), ["report 2024.pdf"]);
    assert_eq!(find(&indexer, "type:image size:<1kb"), ["old.gif", "party.png"]);
    assert_eq!(find(&indexer, "type:image modified:<7d"), ["beach.jpg", "party.png"]);
    assert_eq!(find(&indexer, "type:image modified:>30d"), ["old.gif"]);
    let photos = sandbox.0.join("photos").to_string_lossy().into_owned();
    assert_eq!(find(&indexer, &format!("in:\"{photos}\" type:file")), ["beach.jpg", "old.gif", "party.png"]);
    assert_eq!(find(&indexer, "in:2023"), ["party.png"], "a folder name works for in: too");
    assert!(find(&indexer, &format!("in:\"{}\"", sandbox.0.join("nowhere").display())).is_empty());
    assert_eq!(find(&indexer, "notes ext:txt"), ["notes.txt", "old notes backup.txt"]);
}

#[test]
fn what_is_typed_is_taken_apart_carefully() {
    let now = now();
    let query = parse("Report  ext:.PDF size:>=1.5MB modified:<2w in:~/Work -draft sort:size type:pictures,video", now);
    assert_eq!(query.words, ["report"]);
    assert_eq!(query.extensions, ["pdf"]);
    assert_eq!(query.smallest, Some(1_572_864));
    assert_eq!(query.after, Some(now - 14 * 86_400_000));
    assert_eq!(query.without, ["draft"]);
    assert_eq!(query.sort, Some(ResultSort::Size));
    assert_eq!(query.types.len(), 2);
    if let Some(home) = dirs::home_dir() {
        assert_eq!(query.within, [home.join("Work")]);
    }
    let odd = parse("size:huge modified:sometime type:nonsense C:\\Users", now);
    assert_eq!(odd.problems, ["size:huge", "modified:sometime", "type:nonsense"]);
    assert_eq!(odd.words, ["c:", "users"], "a drive isn't mistaken for a filter");
    let year = parse("modified:2024", now);
    let (start, end) = (year.after.unwrap(), year.before.unwrap());
    assert!((end - start) / 86_400_000 >= 364, "a year on its own covers all of it");
}

#[test]
fn results_come_in_the_order_asked_for() {
    let sandbox = Sandbox::new("order");
    let set_age = |path: &Path, days: u64| fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - Duration::from_secs(days * 86_400)).unwrap();
    set_age(&sandbox.sized("b/item two.txt", 30), 1);
    set_age(&sandbox.sized("a/item ten.txt", 10), 5);
    set_age(&sandbox.sized("c/item.txt", 20), 9);
    sandbox.sized("c/a long name with item somewhere.txt", 1);
    let indexer = build(config(std::slice::from_ref(&sandbox.0)));
    let index = indexer.data.read().unwrap();
    let in_order = |sort| find_in(&index, "item", sort);
    assert_eq!(in_order(ResultSort::Name), ["a long name with item somewhere.txt", "item ten.txt", "item two.txt", "item.txt"]);
    assert_eq!(in_order(ResultSort::Size)[..3], ["item two.txt", "item.txt", "item ten.txt"]);
    assert_eq!(in_order(ResultSort::Modified)[0], "a long name with item somewhere.txt");
    assert_eq!(in_order(ResultSort::Modified)[1..], ["item two.txt", "item ten.txt", "item.txt"]);
    assert_eq!(in_order(ResultSort::Location), ["item ten.txt", "item two.txt", "a long name with item somewhere.txt", "item.txt"]);
    let best = in_order(ResultSort::Relevance);
    assert_eq!(best[0], "item.txt", "the exact name comes first");
    assert_eq!(best.last().unwrap(), "a long name with item somewhere.txt", "a word deep in a long name comes last");
    assert_eq!(find_in(&index, "item sort:size", ResultSort::Name)[0], "item two.txt", "sort: in the text wins");
}

/// A page of pasted text looks for the first words only, and says how many it left out.
#[test]
fn only_so_many_words_are_looked_for() {
    let many: Vec<String> = (0..search::MOST_WORDS + 5).map(|n| format!("w{n}")).collect();
    let query = parse(&many.join(" "), now());
    assert_eq!(query.words.len(), search::MOST_WORDS);
    assert_eq!(query.unused_words, 5);
    assert_eq!(query.words[0], "w0", "the first words are the ones kept");
    let few = parse("one two -three", now());
    assert_eq!(few.unused_words, 0);
}

/// Names the index couldn't hold, and folders that aren't in it, are refused rather than stored.
#[test]
fn odd_items_are_refused() {
    let mut index = Index::default();
    let root = index.add_root(Path::new("/r"), 0, true).unwrap();
    let item = |name: &str| Item { name: name.to_owned(), size: 0, modified: 0, flags: 0 };
    assert!(index.add(root, &item("")).is_none(), "an empty name");
    assert!(index.add(root, &item("a\0b")).is_none(), "a name with a zero in it");
    assert!(index.add(root, &item(&"x".repeat(u16::MAX as usize + 1))).is_none(), "a name too long to note");
    assert!(index.add(root + 100, &item("orphan")).is_none(), "a folder that isn't there");
    assert!(index.add(root, &item("fine.txt")).is_some());
}

/// Only Waypoint's own unfinished saves from another run are tidied away, never the index itself,
/// this run's saves, or anything else that happens to look alike.
#[test]
fn only_leftover_saves_are_tidied() {
    let sandbox = Sandbox::new("leftovers");
    let file = sandbox.0.join("index.bin");
    let other = std::process::id().wrapping_add(1);
    let names = [
        ("index.bin", true),
        (&*format!("index.new-{other}-3"), false),
        (&*format!("index.new-{other}"), false),
        (&*format!("index.new-{}-1", std::process::id()), true),
        ("index.new-abc", true),
        (&*format!("index.new-{other}-3-9"), true),
        (&*format!("notes.new-{other}-3"), true),
    ];
    for (name, _) in &names {
        fs::write(sandbox.0.join(name), b"x").unwrap();
    }
    store::clear_leftovers_older_than(&file, Duration::ZERO);
    for (name, kept) in &names {
        assert_eq!(sandbox.0.join(name).exists(), *kept, "{name}");
    }
}

#[test]
fn results_are_capped_but_counted() {
    let mut index = Index::default();
    let root = index.add_root(Path::new("/r"), 0, true).unwrap();
    for n in 0..50 {
        index.add(root, &Item { name: format!("file {n}.txt"), size: n, modified: 0, flags: 0 }).unwrap();
    }
    let found = run(&index, &parse("file", now()), ResultSort::Size, 10, now(), &AtomicBool::new(false));
    assert_eq!(found.total, 50);
    assert_eq!(found.ids.len(), 10);
    assert_eq!(index.name(found.ids[0]), "file 49.txt", "the biggest ten, biggest first");
    assert_eq!(index.name(found.ids[9]), "file 40.txt");
}

/// A folder chosen through a link (a Mac's /tmp or /var, say) gets its changes reported under
/// its real path; they're still taken in.
#[cfg(unix)]
#[test]
fn changes_reported_under_a_folders_real_path_are_taken_in() {
    let sandbox = sample();
    let link = sandbox.0.with_extension("link");
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(&sandbox.0, &link).unwrap();
    let mut indexer = build(config(std::slice::from_ref(&link)));
    let made = sandbox.file("docs/brand new.txt", "new");
    indexer.apply_changes([fs::canonicalize(&made).unwrap()]);
    indexer.finish();
    assert_eq!(find(&indexer, "brand"), ["brand new.txt"]);
    let _ = fs::remove_file(&link);
}

#[test]
fn changes_the_watcher_sees_are_taken_in() {
    let sandbox = sample();
    let mut indexer = build(config(std::slice::from_ref(&sandbox.0)));
    let before = sandbox.0.join("docs/notes.txt");
    let after = sandbox.0.join("docs/shopping list.txt");
    fs::rename(&before, &after).unwrap();
    fs::remove_file(sandbox.0.join("photos/beach.jpg")).unwrap();
    let made = sandbox.file("new folder/inside/deep file.md", "new");
    fs::rename(sandbox.0.join("photos/2023"), sandbox.0.join("photos/2023 trip")).unwrap();
    let grown = sandbox.sized("docs/report 2024.pdf", 9000);
    indexer.apply_changes([
        before,
        after,
        sandbox.0.join("photos/beach.jpg"),
        sandbox.0.join("new folder"),
        made,
        sandbox.0.join("photos/2023"),
        sandbox.0.join("photos/2023 trip"),
        grown,
        // Somewhere left out, and somewhere not indexed at all.
        sandbox.0.join("node_modules/lib.js"),
        std::env::temp_dir().join("elsewhere.txt"),
    ]);
    indexer.finish();
    assert!(find(&indexer, "notes").iter().all(|name| name != "notes.txt"));
    assert_eq!(find(&indexer, "shopping"), ["shopping list.txt"]);
    assert!(find(&indexer, "beach").is_empty());
    assert_eq!(find(&indexer, "deep"), ["deep file.md"], "a new folder is read through");
    assert_eq!(find(&indexer, "inside"), ["deep file.md", "inside"]);
    assert_eq!(find(&indexer, "trip party"), ["party.png"], "a renamed folder keeps what's in it");
    assert!(find(&indexer, "2023 -trip").is_empty());
    assert_eq!(find(&indexer, "size:>8kb"), ["report 2024.pdf"]);
    // Nothing is listed twice, even though the new folder and its file were both reported.
    assert_eq!(find(&indexer, "deep").len(), 1);
}

#[test]
fn changes_made_while_away_are_found_by_checking_changed_folders() {
    let sandbox = sample();
    let first = build(config(std::slice::from_ref(&sandbox.0)));
    let saved = first.data.read().unwrap().encode();
    drop(first);
    std::thread::sleep(Duration::from_millis(50));
    sandbox.file("photos/2023/cake.jpg", "new");
    fs::remove_file(sandbox.0.join("docs/notes.txt")).unwrap();

    let index = Index::decode(&saved).unwrap();
    let mut indexer = Indexer::new(Arc::new(RwLock::new(index)), config(std::slice::from_ref(&sandbox.0)));
    indexer.sync_roots();
    indexer.finish();
    assert_eq!(find(&indexer, "cake"), ["cake.jpg"]);
    assert_eq!(find(&indexer, "notes"), ["old notes backup.txt"]);
    assert_eq!(find(&indexer, "beach"), ["beach.jpg"], "what didn't change is still there");
}

/// Editing a file in place doesn't change its folder's time, so a check at start still reads
/// every folder: the new size is known.
#[test]
fn files_edited_in_place_while_away_are_found() {
    let sandbox = sample();
    let first = build(config(std::slice::from_ref(&sandbox.0)));
    let saved = first.data.read().unwrap().encode();
    drop(first);
    let notes = sandbox.0.join("docs/notes.txt");
    let folder_time = fs::metadata(notes.parent().unwrap()).unwrap().modified().unwrap();
    fs::OpenOptions::new().append(true).open(&notes).unwrap().write_all(&[b'x'; 20_000]).unwrap();
    assert_eq!(fs::metadata(notes.parent().unwrap()).unwrap().modified().unwrap(), folder_time, "the folder's time stays");

    let mut indexer = Indexer::new(Arc::new(RwLock::new(Index::decode(&saved).unwrap())), config(std::slice::from_ref(&sandbox.0)));
    indexer.sync_roots();
    indexer.finish();
    assert_eq!(find(&indexer, "notes size:>16kb"), ["notes.txt"]);
}

#[test]
fn saving_and_reading_back_gives_the_same_index() {
    let sandbox = sample();
    let roots = [sandbox.0.join("docs"), sandbox.0.join("photos")];
    let with_text = Config::new(&roots, &[], &[], true, None);
    let indexer = build(with_text);
    let trip = indexer.data.read().unwrap().find(&sandbox.0.join("photos/2023")).unwrap();
    indexer.data.write().unwrap().remove_tree(trip);
    let file = sandbox.0.join("saved/names.wpi");
    let index = indexer.data.read().unwrap();
    write_file(&file, &index.encode()).unwrap();
    let back = Index::load(&file).unwrap();
    assert_eq!(back.live(), index.live());
    assert_eq!(back.removed(), 0, "the gaps are closed up");
    assert_eq!(back.roots.iter().map(|root| root.path.clone()).collect::<Vec<_>>(), roots);
    assert_eq!(back.settings_key, index.settings_key);
    for text in ["notes", "beach", "ext:pdf", "content:milk", "party"] {
        assert_eq!(find_in(&back, text, ResultSort::Name), find_in(&index, text, ResultSort::Name), "{text}");
    }
    assert_eq!(find_in(&back, "content:milk", ResultSort::Name), ["notes.txt"]);
    let report = back.find(&sandbox.0.join("docs/report 2024.pdf")).unwrap();
    assert_eq!(back.size_of(report), 3000);
    assert_eq!(back.modified_of(report), index.modified_of(index.find(&sandbox.0.join("docs/report 2024.pdf")).unwrap()));
    // Saving again replaces the file whole.
    write_file(&file, &back.encode()).unwrap();
    assert_eq!(Index::load(&file).unwrap().live(), back.live());
    let leftovers = fs::read_dir(file.parent().unwrap()).unwrap().count();
    assert_eq!(leftovers, 1, "no temporary file is left behind");
}

#[test]
fn a_damaged_or_foreign_file_is_refused() {
    let sandbox = sample();
    let indexer = build(config(std::slice::from_ref(&sandbox.0)));
    let file = sandbox.0.join("saved.wpi");
    write_file(&file, &indexer.data.read().unwrap().encode()).unwrap();
    let good = fs::read(&file).unwrap();

    let mut flipped = good.clone();
    let middle = flipped.len() / 2;
    flipped[middle] ^= 0x55;
    let mut wrong_version = good.clone();
    wrong_version[8] = 99;
    for (bytes, why) in [(b"not an index at all".to_vec(), "foreign"), (good[..good.len() / 2].to_vec(), "cut short"), (flipped, "damaged"), (wrong_version, "version"), (Vec::new(), "empty")] {
        fs::write(&file, bytes).unwrap();
        assert!(Index::load(&file).is_err(), "{why}");
    }
    // A body that unpacks fine but doesn't add up is refused too, never trusted.
    let mut body = indexer.data.read().unwrap().encode();
    let last = body.len() - 3;
    body[last] = 0xFF;
    body.truncate(last + 1);
    assert!(Index::decode(&body).is_err());
    assert!(Index::decode(&[]).is_err());
}

#[test]
fn a_damaged_file_is_built_again_by_the_running_index() {
    let sandbox = sample();
    let file = sandbox.0.join("saved/names.wpi");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"WPINDEX\0garbage garbage garbage").unwrap();
    let service = IndexService::start(config(&[sandbox.0.join("docs")]), Some(file.clone()), false);
    let ready = wait_for(|| service.status().state == State::Ready && service.status().items == 3);
    assert!(ready, "{:?}", service.status());
    assert!(service.status().note.unwrap_or_default().contains("built again"));
    drop(service);
    assert_eq!(Index::load(&file).unwrap().live(), 3, "the new one is saved when it stops");
}

/// Turned off, the index stops without its last save, so it can't bring back a saved index the
/// person deletes straight afterwards.
#[test]
fn a_turned_off_index_never_writes_again() {
    let sandbox = sample();
    let file = sandbox.0.join("saved/names.wpi");
    let service = IndexService::start(config(&[sandbox.0.join("docs")]), Some(file.clone()), false);
    assert!(wait_for(|| service.status().state == State::Ready && service.status().items == 3), "{:?}", service.status());
    let _ = super::delete_saved(&file);
    service.turn_off();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!file.exists(), "nothing was saved after it was turned off");
}

fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn a_drive_that_goes_away_keeps_its_items() {
    let sandbox = sample();
    let drive = sandbox.0.join("docs");
    let mut indexer = build(config(std::slice::from_ref(&drive)));
    let away = sandbox.0.join("unplugged");
    fs::rename(&drive, &away).unwrap();
    assert_eq!(indexer.check_roots(), [(drive.clone(), false)]);
    indexer.finish();
    assert_eq!(find(&indexer, "notes"), ["notes.txt", "old notes backup.txt"], "kept while the drive is away");
    {
        let index = indexer.data.read().unwrap();
        let id = index.find(&drive.join("notes.txt")).unwrap();
        let entry = search::entry_for(&index, id, &[index.roots[0].item]);
        assert!(entry.location.unwrap().contains("not connected"));
    }
    // Starting again without the drive keeps everything too.
    indexer.sync_roots();
    indexer.finish();
    assert_eq!(find(&indexer, "notes").len(), 2);

    fs::rename(&away, &drive).unwrap();
    sandbox.file("docs/plugged back.txt", "");
    assert_eq!(indexer.check_roots(), [(drive.clone(), true)]);
    indexer.finish();
    assert_eq!(find(&indexer, "plugged"), ["plugged back.txt"], "a drive that's back is checked for changes");
}

#[test]
fn words_inside_text_files_can_be_searched() {
    let sandbox = sample();
    sandbox.file("docs/recipe.md", "Flour, SUGAR and eggs");
    sandbox.sized("docs/huge.txt", scan::LARGEST_TEXT_FILE as usize + 10);
    fs::write(sandbox.0.join("docs/binary.txt"), b"sugar\0\0\0").unwrap();
    // A Word document: a ZIP holding its words in word/document.xml.
    sandbox.file("parts/word/document.xml", "<w:document><w:p><w:r><w:t>Holiday ITIN</w:t></w:r><w:r><w:t>ERARY</w:t></w:r></w:p></w:document>");
    let parts = sandbox.0.join("parts");
    let made = crate::archive::create_zip(&[parts.join("word")], &parts, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    fs::rename(made, sandbox.0.join("docs/plan.docx")).unwrap();
    fs::remove_dir_all(&parts).unwrap();
    let indexer = build(Config::new(std::slice::from_ref(&sandbox.0), &[], &[], true, None));
    assert_eq!(find(&indexer, "content:sugar"), ["recipe.md"], "binary and big files are left out");
    assert_eq!(find(&indexer, "content:milk"), ["notes.txt"]);
    assert_eq!(find(&indexer, "content:flour content:eggs"), ["recipe.md"]);
    assert!(find(&indexer, "notes content:sugar").is_empty());
    assert_eq!(find(&indexer, "content:itinerary"), ["plan.docx"], "words in a document, across Word's runs");
    let without = build(config(std::slice::from_ref(&sandbox.0)));
    assert!(find(&without, "content:sugar").is_empty(), "only when it's turned on");
}

#[test]
fn removing_a_chosen_folder_drops_what_was_in_it() {
    let sandbox = sample();
    let mut indexer = build(config(&[sandbox.0.join("docs"), sandbox.0.join("photos")]));
    assert_eq!(find(&indexer, "ext:txt").len(), 2);
    indexer.config = config(&[sandbox.0.join("photos")]);
    indexer.sync_roots();
    indexer.finish();
    assert!(find(&indexer, "ext:txt").is_empty());
    assert_eq!(find(&indexer, "beach"), ["beach.jpg"]);
    let index = indexer.data.read().unwrap();
    assert_eq!(index.roots.len(), 1);
    assert_eq!(index.compacted().live(), index.live());
}

#[test]
fn folders_inside_other_chosen_ones_are_only_indexed_once() {
    let sandbox = sample();
    let both = config(&[sandbox.0.join("photos"), sandbox.0.clone()]);
    assert_eq!(both.roots, std::slice::from_ref(&sandbox.0));
    let indexer = build(both);
    assert_eq!(find(&indexer, "beach"), ["beach.jpg"]);
}

#[test]
fn a_folder_that_contains_itself_is_indexed_once() {
    let sandbox = Sandbox::new("loop");
    sandbox.file("a/b/file.txt", "hello");
    if !crate::fsguard::link_folder(&sandbox.0.join("a"), &sandbox.0.join("a/b/back")) {
        eprintln!("Couldn't make a folder link here, so the loop test was skipped.");
        return;
    }
    let indexer = build(config(std::slice::from_ref(&sandbox.0)));
    assert_eq!(find(&indexer, "file"), ["file.txt"]);
    assert_eq!(find(&indexer, "back"), ["back"], "the link itself is listed, not followed");
}

#[test]
fn the_running_index_follows_changes_and_answers_searches() {
    let sandbox = sample();
    let file = sandbox.0.join("saved/names.wpi");
    let service = IndexService::start(config(std::slice::from_ref(&sandbox.0)), Some(file), false);
    assert!(wait_for(|| service.status().state == State::Ready), "{:?}", service.status());
    let handle = service.handle();
    let ctx = egui::Context::default();
    let search = |text: &str| -> Vec<String> {
        let (rx, _guard) = handle.search(text.to_owned(), ResultSort::Name, ctx.clone());
        let mut names = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                ListMsg::Batch(batch) => names.extend(batch.into_iter().map(|entry| entry.name)),
                ListMsg::Note(_) => {}
                ListMsg::Done(error) => {
                    assert!(error.is_none(), "{error:?}");
                    return names;
                }
            }
        }
    };
    assert_eq!(search("beach"), ["beach.jpg"]);
    if service.status().watching {
        sandbox.file("photos/sunset.jpg", "new");
        assert!(wait_for(|| search("sunset") == ["sunset.jpg"]), "the watcher's change arrived");
        fs::remove_file(sandbox.0.join("photos/sunset.jpg")).unwrap();
        assert!(wait_for(|| search("sunset").is_empty()), "and the removal");
    } else {
        eprintln!("Folder watching isn't available here, so live changes weren't tested.");
    }
    service.set_paused(true);
    assert!(wait_for(|| service.status().state == State::Paused));
    drop(service);
    let (rx, _guard) = handle.search("beach".to_owned(), ResultSort::Name, ctx.clone());
    assert!(matches!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), ListMsg::Done(Some(_))), "an index that's turned off says so");
}

#[test]
fn a_panel_lists_index_results_with_where_they_are() {
    let sandbox = sample();
    let service = IndexService::start(config(std::slice::from_ref(&sandbox.0)), None, false);
    assert!(wait_for(|| service.status().state == State::Ready));
    let ctx = egui::Context::default();
    let mut pane = crate::pane::Pane::new(sandbox.0.join("docs"), &ctx);
    let recents = std::collections::HashMap::new();
    let opts = crate::pane::ListOptions { show_hidden: true, show_system: true, sort_recents: false, folder_sizes: false, folder_sizes_hard_disk: false, folder_sizes_network: false, recents: &recents };
    let settle = |pane: &mut crate::pane::Pane| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            pane.poll(&opts, &ctx, false);
            if !pane.loading && !pane.search_waiting() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        pane.rebuild_view(&opts);
    };
    settle(&mut pane);
    pane.search_index(service.handle(), ResultSort::Name, &ctx);
    assert_eq!(pane.search_scope(), crate::pane::SearchScope::Index);
    pane.filter = "type:image".into();
    pane.filter_changed(&ctx);
    settle(&mut pane);
    let shown: Vec<(String, String)> = pane.view.iter().map(|&at| &pane.entries[at as usize]).map(|entry| (entry.name.clone(), entry.location.clone().unwrap_or_default())).collect();
    let photos = sandbox.0.join("photos").to_string_lossy().into_owned();
    let trip = sandbox.0.join("photos").join("2023").to_string_lossy().into_owned();
    assert_eq!(shown, [("beach.jpg".to_owned(), photos), ("party.png".to_owned(), trip)], "the index's order, not filtered again by name");
    assert_eq!(pane.search_note.as_deref(), Some("2 found in the index"));
    pane.set_search_scope(crate::pane::SearchScope::Folder, &[], &ctx);
    assert!(!pane.indexed && !pane.deep);
}

#[test]
fn a_collection_catches_up_with_the_index_without_emptying_first() {
    let sandbox = Sandbox::new("collection");
    sandbox.file("first.jpg", "x");
    let service = IndexService::start(config(std::slice::from_ref(&sandbox.0)), None, false);
    assert!(wait_for(|| service.status().state == State::Ready));
    let ctx = egui::Context::default();
    let mut pane = crate::pane::Pane::new(sandbox.0.clone(), &ctx);
    let recents = std::collections::HashMap::new();
    let opts = crate::pane::ListOptions { show_hidden: true, show_system: true, sort_recents: false, folder_sizes: false, folder_sizes_hard_disk: false, folder_sizes_network: false, recents: &recents };
    let settle = |pane: &mut crate::pane::Pane| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            pane.poll(&opts, &ctx, false);
            if !pane.loading && !pane.search_waiting() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        pane.rebuild_view(&opts);
    };
    settle(&mut pane);
    pane.search_index(service.handle(), ResultSort::Name, &ctx);
    pane.filter = "ext:jpg".into();
    pane.filter_changed(&ctx);
    settle(&mut pane);
    pane.collection = Some("Pictures".into());
    assert_eq!(pane.title(), "Pictures", "a collection is named like a folder");
    assert_eq!(pane.view.len(), 1);
    pane.select_all();

    let before = service.status().items;
    sandbox.file("second.jpg", "y");
    assert!(wait_for(|| service.status().items > before), "the index notices the new file");
    pane.rerun_quietly(&ctx);
    pane.poll(&opts, &ctx, false);
    assert!(!pane.entries.is_empty(), "what was listed stays while the search runs again");
    settle(&mut pane);
    let names: Vec<&str> = pane.view.iter().map(|&at| pane.entries[at as usize].name.as_str()).collect();
    assert_eq!(names, ["first.jpg", "second.jpg"]);
    assert_eq!(pane.selected_count, 1, "and what was selected still is");
    pane.set_search_scope(crate::pane::SearchScope::Folder, &[], &ctx);
    assert!(pane.collection.is_none(), "leaving the index leaves the collection");
}

/// Run with `cargo test --release -- --ignored --nocapture index_speed` to see the times.
#[test]
#[ignore]
fn index_speed_over_a_million_names() {
    let mut index = Index::default();
    let root = index.add_root(Path::new("/data"), 0, true).unwrap();
    let words = ["report", "photo", "invoice", "holiday", "draft", "summary", "budget", "notes", "scan", "letter"];
    let endings = ["pdf", "jpg", "txt", "docx", "png", "xlsx", "md", "zip"];
    let started = Instant::now();
    let mut folders = Vec::new();
    for f in 0..1000u32 {
        let folder = index.add(root, &Item { name: format!("{} {f}", words[f as usize % words.len()]), size: 0, modified: 0, flags: DIR }).unwrap();
        folders.push(folder);
    }
    let mut n = 0u64;
    while index.live() < 1_000_000 {
        let folder = folders[(n % 1000) as usize];
        let word = words[(n / 7 % words.len() as u64) as usize];
        let name = format!("{word} {} final v{}.{}", n * 2_654_435_761 % 100_000, n % 13, endings[(n % endings.len() as u64) as usize]);
        index.add(folder, &Item { name, size: n * 37 % 50_000_000, modified: (n as i64) * 1000, flags: 0 });
        n += 1;
    }
    println!("built {} names in {:?}, {} MB of names", index.live(), started.elapsed(), index.names.len() * 2 / 1_000_000);
    assert_eq!(index.parent.iter().filter(|&&parent| parent == NONE).count(), 1);
    for text in ["report 4242", "holiday ext:jpg", "invoice size:>40mb", "zzz nothing", "e", "photo 12 sort:name", "summary sort:location", "in:draft v7 ext:pdf"] {
        let started = Instant::now();
        let query = parse(text, now());
        let found = run(&index, &query, query.sort.unwrap_or(ResultSort::Relevance), MOST_RESULTS, now(), &AtomicBool::new(false));
        let took = started.elapsed();
        println!("{text:>28}: {:>8} found in {took:?}", found.total);
    }
    let started = Instant::now();
    let body = index.encode();
    let file = std::env::temp_dir().join(format!("waypoint-index-speed-{}.wpi", std::process::id()));
    write_file(&file, &body).unwrap();
    println!("saved {} MB in {:?}", fs::metadata(&file).unwrap().len() / 1_000_000, started.elapsed());
    let started = Instant::now();
    let back = Index::load(&file).unwrap();
    println!("read back {} names in {:?}", back.live(), started.elapsed());
    let _ = fs::remove_file(&file);
}
