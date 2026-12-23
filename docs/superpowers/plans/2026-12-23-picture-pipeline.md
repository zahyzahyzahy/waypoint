# Picture Pipeline Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Thumbnails that come fast and are kept between runs, HEIC/AVIF/TIFF/RAW through the system's decoders, sharp zoom, animated GIF and WebP, and a quicker batch resize.

**Architecture:** A new `decode` module is the one way pictures are read: the system decoder (ImageIO on a Mac, WIC on Windows) first, today's `image` crate code as the fallback. A new `thumbstore` module keeps 192-pixel thumbnails on disk under a size limit. The existing `preview::Loader` gains store look-ups, a full-size picture slot and an animation slot. Everything slow stays on the loader's threads.

**Tech Stack:** Rust, eframe/egui 0.37 (wgpu, OpenGL fallback), `image` 0.25, `objc2-*` for ImageIO, `windows` 0.62 for WIC, `dirs`, `serde_json`.

**Spec:** `docs/superpowers/specs/2026-12-23-picture-pipeline-design.md`

## Global Constraints

- Work on a new branch `picture-pipeline` cut from freshly fetched `origin/main`. `renderer-move` is merged; do not commit to it.
- No dependency that compiles C code. `objc2-*` crates and `windows` features may be added.
- `cargo test --release` passes and `cargo clippy --all-targets --release` gives 0 warnings after every task. Code for another system is behind `cfg` and must still compile there; CI is the check.
- Today's `image` crate path stays as the fallback on every system. Nothing that shows a thumbnail or preview today may stop doing so.
- Existing limits stay: `MAX_IMAGE_FILE`, the decode memory limits, `thumbnails_allowed`.
- Decoding, storing and trimming never run on the window's thread.
- Nothing is read from or written to the store while "Keep thumbnails between runs" is off, for a path inside an archive, for GitHub paths, or for system icons.
- Timing is recorded only while `timings::on()`.
- Words the user reads are plain: "thumbnails", "pictures", "kept between runs"; never "cache", "texture", "decode".
- New work goes in new files; `preview.rs` gets only the wiring.
- Commit messages end with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`. Do not push.

## Review Focus

1. **A limit too small to hold one thumbnail, or 0.** Nothing is stored, nothing loops, thumbnails still show. Test in Task 3.
2. **A damaged index or thumbnail file, or a store folder that can't be written.** The store rebuilds or stays empty and Waypoint behaves as if it were off; no crash, no error message per picture. Test in Task 3.
3. **A picture replaced on disk under the same name.** The new picture's thumbnail is shown, never the old one, and the old one is removed by Trim. Test in Task 3.
4. **A very large picture (30,000 pixels a side, or near `MAX_IMAGE_FILE`).** The thumbnail is made at reduced size without a full decode where the system decoder ran, and the full-size request is capped. Test in Tasks 2 and 5.
5. **An animated picture with zero-length delays, one frame, or thousands of frames.** No division by zero, no busy repaint, memory capped at 64 MB. Test in Task 6.

---

### Task 1: Timing for the figures, and the baseline

**Files:**
- Modify: `src/timings.rs`, `src/preview.rs`, `src/ui/inspector.rs`, `src/fsops.rs`, `src/app.rs`
- Create: `test-reports/pictures-2026-12.md`

**Interfaces:**
- Produces, in `timings.rs`:
  - `pub fn note_folder_start()` — called when a pane lists a new folder.
  - `pub fn note_thumbnail_shown()` — called by `Loader::poll` for each finished `THUMBNAIL_SIZE` picture; adds to a count and stamps the time since `note_folder_start`.
  - `pub fn folder_totals() -> Option<FolderTotals>` with `pub struct FolderTotals { pub shown: u32, pub until_last: Duration, pub decode_sum: Duration, pub from_store: u32 }`.
  - `pub fn note_from_store()`, `pub fn note_sharp(took: Duration)`, `pub fn last_sharp() -> Option<Duration>`, `pub fn note_resize(took: Duration, pictures: u32)`, `pub fn last_resize() -> Option<(Duration, u32)>`.
  - `timing_lines` gains three lines: `"Folder: 412 thumbnails in 1.84 s (decoding 9.2 s summed, 0 kept)"`, `"Sharp picture: 310 ms"`, `"Resize: 100 pictures in 12.4 s"`; each shows `–` until known.
- `set_on(false)` clears all of them, as it clears the existing times.

- [ ] **Step 1: Write the failing tests** in `timings.rs`:

```rust
#[test]
fn folder_totals_count_only_while_on() {
    set_on(false);
    note_folder_start();
    note_thumbnail_shown();
    assert!(folder_totals().is_none());
    set_on(true);
    note_folder_start();
    note_decode(Duration::from_millis(5));
    note_decode(Duration::from_millis(7));
    note_thumbnail_shown();
    note_thumbnail_shown();
    note_from_store();
    let totals = folder_totals().unwrap();
    assert_eq!((totals.shown, totals.from_store), (2, 1));
    assert_eq!(totals.decode_sum, Duration::from_millis(12));
    note_folder_start();
    assert_eq!(folder_totals().unwrap().shown, 0);
    set_on(false);
}

#[test]
fn the_new_lines_show_dashes_until_known() {
    let lines = timing_lines("Metal", None, 0, None, None, None, None, None);
    assert!(lines.iter().any(|line| line == "Folder: –"));
    assert!(lines.iter().any(|line| line == "Sharp picture: –"));
    assert!(lines.iter().any(|line| line == "Resize: –"));
}
```

`timing_lines` takes three more arguments in this order: `folder: Option<&FolderTotals>`, `sharp: Option<Duration>`, `resize: Option<(Duration, u32)>`. Fold this test with the existing timing test that flips the process-wide switch into one test, so two tests never flip it at once.

- [ ] **Step 2: Run** `cargo test --release timings::` — Expected: FAIL, functions not found.
- [ ] **Step 3: Implement** the functions with atomics, as the existing times are kept. Call `note_folder_start` where a pane's listing is replaced by a different folder's, `note_thumbnail_shown` in `Loader::poll`, `note_resize` around the resize job in `fsops`. `note_sharp` and `note_from_store` are called by Tasks 3 and 5; allow dead code on them until then.
- [ ] **Step 4: Run** `cargo test --release` and `cargo clippy --all-targets --release` — Expected: all pass, 0 warnings.
- [ ] **Step 5: Make the measuring folder.** In the scratchpad, generate 1,000 JPEGs of 6000×4000 with varied content (so they compress like photos, 4–10 MB each), and on a Mac convert 50 to HEIC with `sips -s format heic`. Record in the report that these are generated and carry no embedded camera thumbnail, so the gain on real camera photos is understated.
- [ ] **Step 6: Take the baseline** on a release build of this commit: open the folder in large icons with Show timings on; record the Folder line for a first visit and a second visit in the same run, and after a restart; zoom a picture to 400% and note that it is blurry (no figure exists yet); resize 100 pictures to the Small preset and record the Resize line. Write them to `test-reports/pictures-2026-12.md` under "Before".
- [ ] **Step 7: Commit** — `Time whole folders of thumbnails, sharp zoom and resize while the overlay is on`.

---

### Task 2: One way to read a picture, and the new formats

**Files:**
- Create: `src/decode.rs`, `src/decode_mac.rs` (`cfg(target_os = "macos")`), `src/decode_win.rs` (`cfg(windows)`)
- Modify: `src/main.rs` (mods), `src/preview.rs` (`load_image`, `load_details`), `src/fsops.rs` (`kind_of`), `src/ui/inspector.rs` (`image_view`), `Cargo.toml`

**Interfaces:**
- Produces, in `decode.rs`:
  - `pub struct Picture { pub image: image::RgbaImage, pub real: (u32, u32) }` — `image` is upright; `real` is the file's own upright pixel size.
  - `pub fn decode(path: &Path, longest_side: Option<u32>) -> Option<Picture>` — system decoder first, then `crate_decode`. With `Some(n)` the result's longest side is exactly `min(n, real longest side)`.
  - `pub fn real_size(path: &Path) -> Option<(u32, u32)>` — without decoding pixels.
  - `pub(crate) fn fit_within(real: (u32, u32), longest: u32) -> (u32, u32)` — keeps the shape, never enlarges, never returns a 0 side.
  - `pub fn only_system_reads(lower_extension: &str) -> bool` — true for `heic heif avif tif tiff dng cr2 cr3 nef arw raf orf rw2 pef srw`.
  - `fn crate_decode(path: &Path, longest_side: Option<u32>) -> Option<Picture>` — today's body of `preview::load_image` from `ImageReader::open` on, moved here unchanged in behaviour (orientation applied, same limits).
- `decode_mac::system_decode(path, longest_side) -> Option<Picture>`: ImageIO. `CGImageSourceCreateWithURL`; for `Some(n)`, `CGImageSourceCreateThumbnailAtIndex` with the transform option on, max pixel size `n`, and thumbnail creation from the full picture always when the embedded one is smaller than `n`; for `None`, `CGImageSourceCreateImageAtIndex` plus the orientation. Draw into an sRGB RGBA bitmap context and un-premultiply. `real` from the source's pixel-size properties, swapped for sideways orientations.
- `decode_win::system_decode(...)`: WIC. `CoInitializeEx` on the calling thread, `IWICImagingFactory`, decoder from file name, frame 0, scale with `IWICBitmapScaler` (Fant) to `fit_within`, orientation from the frame's metadata with `IWICBitmapFlipRotator`, convert to 32bppRGBA through `IWICColorTransform`/format converter. Add the `Win32_Graphics_Imaging` feature.
- Both refuse a `None` (full) request whose result would exceed 8,192 pixels on a side by decoding to 8,192 instead, and return `None` for files over `MAX_IMAGE_FILE` (make that constant `pub(crate)`).
- Consumed by later tasks: `decode`, `real_size`, `only_system_reads`, `Picture`.

- [ ] **Step 1: Write the failing tests** in `decode.rs`:

```rust
#[test]
fn fitting_keeps_the_shape_and_never_enlarges() {
    assert_eq!(fit_within((6000, 4000), 192), (192, 128));
    assert_eq!(fit_within((4000, 6000), 192), (128, 192));
    assert_eq!(fit_within((100, 50), 192), (100, 50));
    assert_eq!(fit_within((30_000, 3), 192), (192, 1));
}

#[test]
fn a_picture_is_read_small_and_knows_its_real_size() {
    let dir = sandbox("decode-small");
    let path = dir.join("wide.png");
    image::RgbaImage::from_pixel(800, 400, image::Rgba([10, 200, 30, 255])).save(&path).unwrap();
    let picture = decode(&path, Some(192)).unwrap();
    assert_eq!(picture.real, (800, 400));
    assert_eq!((picture.image.width(), picture.image.height()), (192, 96));
    let pixel = picture.image.get_pixel(96, 48);
    assert!(pixel[1] > 180 && pixel[0] < 40 && pixel[3] == 255);
    assert_eq!(real_size(&path), Some((800, 400)));
    assert_eq!(decode(&path, None).unwrap().image.width(), 800);
}

#[test]
fn a_turned_photo_comes_back_upright() {
    // A 40×20 JPEG whose EXIF orientation is 6 (turn right to view).
    let path = turned_jpeg(&sandbox("decode-turned"), 40, 20, 6);
    let picture = decode(&path, None).unwrap();
    assert_eq!(picture.real, (20, 40));
    assert_eq!((picture.image.width(), picture.image.height()), (20, 40));
}

#[test]
fn what_cannot_be_read_gives_nothing() {
    let dir = sandbox("decode-bad");
    let path = dir.join("broken.jpg");
    std::fs::write(&path, b"not a picture").unwrap();
    assert!(decode(&path, Some(192)).is_none());
    assert!(decode(&dir.join("missing.png"), Some(192)).is_none());
}

#[test]
fn the_formats_only_the_system_reads_are_listed() {
    for ext in ["heic", "heif", "avif", "tiff", "dng", "cr3", "nef", "arw"] {
        assert!(only_system_reads(ext), "{ext}");
    }
    assert!(!only_system_reads("jpg") && !only_system_reads("png"));
}

#[cfg(target_os = "macos")]
#[test]
fn a_mac_reads_heic_and_a_huge_picture_small() {
    let dir = sandbox("decode-heic");
    let png = dir.join("p.png");
    image::RgbaImage::from_pixel(640, 480, image::Rgba([200, 30, 30, 255])).save(&png).unwrap();
    let heic = dir.join("p.heic");
    let made = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "heic"]).arg(&png).arg("--out").arg(&heic).output().unwrap();
    assert!(made.status.success(), "sips could not make a HEIC");
    let picture = decode(&heic, Some(192)).unwrap();
    assert_eq!(picture.real, (640, 480));
    assert_eq!(picture.image.width(), 192);
    assert!(picture.image.get_pixel(96, 72)[0] > 150);
}
```

`turned_jpeg` is a test helper that writes a JPEG and inserts an APP1 EXIF segment holding only the orientation tag. Add one more test in `fsops`: `kind_of("a.avif", false)`, `"a.heif"`, `"a.dng"`, `"a.cr3"`, `"a.arw"` are `Kind::Image`.

- [ ] **Step 2: Run** `cargo test --release decode::` — Expected: FAIL, module not found.
- [ ] **Step 3: Implement** `decode.rs` with `crate_decode` moved from `preview::load_image`, then the Mac decoder, then the Windows decoder. `preview::load_image` keeps its branches for system icons, videos, sound artwork, PDF and SVG and calls `decode(path, Some(size))` for everything else. `load_details` uses `decode::real_size` when the `image` crate gives no dimensions.
- [ ] **Step 4: Add the formats** to `kind_of`, and in `inspector::image_view` show "This picture can't be shown here" when `sh.loader.image_failed(...)` is true, in place of "Loading…".
- [ ] **Step 5: Run** `cargo test --release` and clippy — Expected: all pass, 0 warnings. On the Mac, run a release build on the measuring folder and confirm by a picture run that JPEG, PNG, GIF, WebP, BMP, SVG, PDF and a HEIC all show thumbnails.
- [ ] **Step 6: Commit** — `Read pictures through the system's decoders, with HEIC, AVIF, TIFF and RAW`.

---

### Task 3: The thumbnail store

**Files:**
- Create: `src/thumbstore.rs`
- Modify: `src/main.rs`, `src/preview.rs` (`Loader`, `work`), `src/settings.rs`, `src/app.rs` (open the store at start and when settings change)

**Interfaces:**
- Consumes: `decode::Picture`; `timings::note_from_store`.
- Produces, in `thumbstore.rs`:
  - `pub fn folder() -> Option<PathBuf>` — `dirs::cache_dir()?/Waypoint/thumbnails`.
  - `pub type Stamp = (u64, Option<SystemTime>)` (file size, modified).
  - `pub fn storable(path: &Path) -> bool` — false inside an archive, for GitHub paths and for `preview::SYSTEM_ICON` keys.
  - `pub struct Usage { pub bytes: u64, pub count: u64 }`
  - `pub enum Presence { Same, Changed, Gone, Unreachable }`
  - `pub struct Store` (shared as `Arc<Store>`, all methods `&self`, safe from several threads):
    - `pub fn open(root: PathBuf, limit_bytes: u64) -> Store` — never fails; an unusable folder or index gives an empty store that stores nothing.
    - `pub fn get(&self, path: &Path, stamp: Stamp) -> Option<image::RgbaImage>` — marks it used; a file that won't read is deleted and `None` returned.
    - `pub fn put(&self, path: &Path, stamp: Stamp, thumbnail: &image::RgbaImage) -> bool` — writes to a temporary name and renames; then removes least-recently-used thumbnails until within the limit; returns whether it was stored.
    - `pub fn usage(&self) -> Usage`
    - `pub fn set_limit(&self, limit_bytes: u64)` — trims to it.
    - `pub fn trim(&self, look: &dyn Fn(&Path, Stamp) -> Presence) -> Usage` — removes `Changed` and `Gone`, keeps `Same` and `Unreachable`; returns what was freed.
    - `pub fn clear(&self) -> Usage` — removes every thumbnail and the index; returns what was freed.
    - `pub fn flush(&self)` — writes the index if it changed.
  - `pub fn presence(path: &Path, stamp: Stamp) -> Presence` — `Unreachable` when the path's drive or mount point is not there, `Gone` when the parent folder exists and the file doesn't, else `Same`/`Changed` by size and modified time.
- The thumbnail file's name is a hash of the path and stamp that is the same in every run and build (not `DefaultHasher`). The index (`index.json`) holds, per name: original path, bytes on disk, last used (seconds). File format of the thumbnails is the builder's choice; it must keep see-through parts.
- Produces, in `settings.rs`: `pub keep_thumbnails: bool` (default true), `pub thumbnail_limit_mb: u32` (default 500, clamp 50..=20_000), `pub thumbnails_notice_shown: bool` (default false), each with `#[serde(default)]` behaviour matching the other settings.
- Produces, in `preview.rs`: `pub fn set_store(&mut self, store: Option<Arc<Store>>)` on `Loader`; `pub fn first_stored(&self) -> bool` that turns true once any thumbnail has been stored in this run. In `work`, a `Job::Image` whose size is `THUMBNAIL_SIZE` and whose path is `storable`: read `fs::metadata` for the stamp, try `get` (call `timings::note_from_store`), else decode and `put`.

- [ ] **Step 1: Write the failing tests** in `thumbstore.rs` (each in its own temporary folder):

```rust
fn thumb(shade: u8) -> image::RgbaImage { image::RgbaImage::from_pixel(192, 128, image::Rgba([shade, 0, 0, 255])) }
fn stamp(size: u64) -> Stamp { (size, Some(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000))) }

#[test]
fn what_is_put_comes_back_and_survives_reopening() {
    let root = sandbox("store-roundtrip");
    let store = Store::open(root.clone(), 10 << 20);
    assert!(store.put(Path::new("/photos/a.jpg"), stamp(10), &thumb(200)));
    store.flush();
    let again = Store::open(root, 10 << 20);
    let back = again.get(Path::new("/photos/a.jpg"), stamp(10)).unwrap();
    assert_eq!((back.width(), back.height()), (192, 128));
    assert!(back.get_pixel(5, 5)[0] > 150);
    assert_eq!(again.usage().count, 1);
}

#[test]
fn a_changed_file_never_gets_the_old_thumbnail() {
    let store = Store::open(sandbox("store-changed"), 10 << 20);
    store.put(Path::new("/photos/a.jpg"), stamp(10), &thumb(200));
    assert!(store.get(Path::new("/photos/a.jpg"), stamp(11)).is_none());
    let freed = store.trim(&|_, at| if at == stamp(10) { Presence::Changed } else { Presence::Same });
    assert_eq!(freed.count, 1);
    assert_eq!(store.usage().count, 0);
}

#[test]
fn the_limit_removes_what_was_used_longest_ago() {
    let store = Store::open(sandbox("store-limit"), u64::MAX);
    for n in 0..10u64 { store.put(Path::new(&format!("/p/{n}.jpg")), stamp(n), &thumb(n as u8)); }
    let each = store.usage().bytes / 10;
    assert!(store.get(Path::new("/p/0.jpg"), stamp(0)).is_some()); // now the newest used
    store.set_limit(each * 3 + each / 2);
    assert!(store.usage().bytes <= each * 3 + each / 2);
    assert!(store.get(Path::new("/p/0.jpg"), stamp(0)).is_some());
    assert!(store.get(Path::new("/p/1.jpg"), stamp(1)).is_none());
}

#[test]
fn a_limit_too_small_stores_nothing_and_does_not_loop() {
    let store = Store::open(sandbox("store-tiny"), 0);
    assert!(!store.put(Path::new("/p/a.jpg"), stamp(1), &thumb(9)));
    assert_eq!(store.usage().count, 0);
}

#[test]
fn damage_is_survived() {
    let root = sandbox("store-damage");
    let store = Store::open(root.clone(), 10 << 20);
    store.put(Path::new("/p/a.jpg"), stamp(1), &thumb(9));
    store.flush();
    for entry in std::fs::read_dir(&root).unwrap().flatten() { std::fs::write(entry.path(), b"rubbish").unwrap(); }
    let again = Store::open(root.clone(), 10 << 20);
    assert!(again.get(Path::new("/p/a.jpg"), stamp(1)).is_none());
    assert!(again.put(Path::new("/p/a.jpg"), stamp(1), &thumb(9)));
    // A folder that can't be made: a file stands where it should be.
    let blocked = root.join("blocked");
    std::fs::write(&blocked, b"x").unwrap();
    let none = Store::open(blocked, 10 << 20);
    assert!(!none.put(Path::new("/p/a.jpg"), stamp(1), &thumb(9)));
    assert!(none.get(Path::new("/p/a.jpg"), stamp(1)).is_none());
}

#[test]
fn trimming_leaves_drives_that_are_not_connected_and_clearing_takes_everything() {
    let root = sandbox("store-trim");
    let store = Store::open(root.clone(), 10 << 20);
    store.put(Path::new("/gone/a.jpg"), stamp(1), &thumb(1));
    store.put(Path::new("/unplugged/b.jpg"), stamp(2), &thumb(2));
    store.put(Path::new("/here/c.jpg"), stamp(3), &thumb(3));
    let freed = store.trim(&|path, _| match path.to_str().unwrap() {
        p if p.starts_with("/gone") => Presence::Gone,
        p if p.starts_with("/unplugged") => Presence::Unreachable,
        _ => Presence::Same,
    });
    assert_eq!((freed.count, store.usage().count), (1, 2));
    assert_eq!(store.clear().count, 2);
    assert_eq!(std::fs::read_dir(&root).map(|d| d.count()).unwrap_or(0), 0);
}

#[test]
fn some_things_are_never_stored() {
    assert!(!storable(Path::new(&format!("{}folder", crate::preview::SYSTEM_ICON))));
    assert!(storable(Path::new("/photos/a.jpg")));
}
```

Add to the last test one archive path and one GitHub path built the way `archive::inside` and `github::is_github` recognise them, each asserted not `storable`. Add a `presence` test over a real temporary file: `Same`, then `Changed` after rewriting it longer, then `Gone` after deleting it.

- [ ] **Step 2: Run** `cargo test --release thumbstore::` — Expected: FAIL, module not found.
- [ ] **Step 3: Implement** `thumbstore.rs`.
- [ ] **Step 4: Write the failing loader test** in `preview.rs`: with a store set, loading a generated PNG at `THUMBNAIL_SIZE` through the same function `work` uses puts one thumbnail in the store; loading it again after deleting the original's bytes from memory (replace the file with one of the same size and modified time that is not a picture) still returns a picture, proving it came from the store; with `set_store(None)` the second load returns nothing. Run it — Expected: FAIL.
- [ ] **Step 5: Wire** the store into `Loader`/`work`, add the settings, and in `app.rs` open the store at start when `keep_thumbnails` is on (`thumbnail_limit_mb << 20`) and flush it when the app closes and at most once a minute while it changes.
- [ ] **Step 6: Run** `cargo test --release` and clippy — Expected: all pass, 0 warnings.
- [ ] **Step 7: Commit** — `Keep thumbnails between runs, under a size limit`.

---

### Task 4: Settings › Thumbnails, and the one-time note

**Files:**
- Modify: `src/ui/settings_page.rs` (`files_page`), `src/app.rs`, `src/actions.rs` (reuse `reveal`), `src/commands.rs`

**Interfaces:**
- Consumes: `thumbstore::{folder, Store, Usage, presence}`, the three settings, `Loader::first_stored`, `Loader::set_store`.
- Produces: `pub(crate) fn usage_text(usage: &Usage) -> String` in `settings_page.rs` — `"212 MB in 18,430 thumbnails"`, `"Nothing kept yet"` for zero; `pub(crate) fn freed_text(usage: &Usage) -> String` — `"Removed 18,430 thumbnails, 212 MB"`, `"Nothing to remove"` for zero.
- Under the existing Thumbnails choice in `files_page`, in this order:
  1. toggle "Keep thumbnails between runs" — tip "Thumbnails of pictures you've seen are kept on this computer, so folders open with their pictures at once."
  2. "Kept in:" with the folder's full path as selectable text and a button "Show in Finder" / "Show in Explorer" / "Show in Files" by system.
  3. "Size now:" `usage_text`.
  4. "Limit:" a number in MB bound to `thumbnail_limit_mb`.
  5. buttons "Trim now" (tip "Removes thumbnails of pictures that have changed or gone. Pictures on drives that aren't connected are left.") and "Remove all".
- Turning the toggle off calls `clear`, then `set_store(None)`; on opens the store again. Trim and Remove all run on a background thread and report with `sh.say(freed_text(..), false)`. Rows 2–5 are greyed while the toggle is off.
- In `App`, once per frame: if `loader.first_stored()` and `!settings.thumbnails_notice_shown`, say "Thumbnails are now kept between runs. Settings › Files shows where, and can remove them." and set the flag.
- Commands with no default key: "Remove all kept thumbnails", "Trim kept thumbnails" (group "View").

- [ ] **Step 1: Write the failing tests:**

```rust
#[test]
fn sizes_are_said_plainly() {
    assert_eq!(usage_text(&Usage { bytes: 0, count: 0 }), "Nothing kept yet");
    assert_eq!(usage_text(&Usage { bytes: 212 << 20, count: 18_430 }), "212 MB in 18,430 thumbnails");
    assert_eq!(usage_text(&Usage { bytes: 900 << 10, count: 1 }), "0.9 MB in 1 thumbnail");
    assert_eq!(freed_text(&Usage { bytes: 0, count: 0 }), "Nothing to remove");
    assert_eq!(freed_text(&Usage { bytes: 212 << 20, count: 18_430 }), "Removed 18,430 thumbnails, 212 MB");
}
```

and in `commands.rs`, that both new commands are listed with no default key.

- [ ] **Step 2: Run** them — Expected: FAIL.
- [ ] **Step 3: Implement** the texts, the settings rows, the commands and the one-time note.
- [ ] **Step 4: Run** `cargo test --release` and clippy — Expected: all pass, 0 warnings.
- [ ] **Step 5: Look at it.** With a scratch `HOME`, a picture run that opens Settings › Files shows the rows; opening the measuring folder writes thumbnails into the folder the row names; the note appears once and not on the next run; Remove all leaves the folder empty; turning the toggle off and opening a picture folder leaves it empty.
- [ ] **Step 6: Commit** — `Show where thumbnails are kept, with a limit, Trim now and Remove all`.

---

### Task 5: Sharp zoom

**Files:**
- Create: `src/sharp.rs`
- Modify: `src/main.rs`, `src/preview.rs`, `src/ui/inspector.rs`

**Interfaces:**
- Consumes: `decode::decode(path, None)`, `timings::note_sharp`.
- Produces, in `sharp.rs`:
  - `pub const LARGEST_SIDE: u32 = 8192;`
  - `pub fn full_side(max_texture_side: usize) -> u32` — `min(max_texture_side, 8192)`, at least 1.
  - `pub fn needs_full(real: (u32, u32), shown_points: f32, pixels_per_point: f32, have_longest: u32, full_side: u32) -> bool` — true when the picture's longest side on screen, in device pixels, is more than `have_longest`, and the file has more pixels than `have_longest`, and `min(real longest, full_side) > have_longest`.
- Produces, on `Loader`: `pub fn full_image(&mut self, path: &Path, modified: Option<SystemTime>, side: u32) -> Option<egui::TextureHandle>` — one slot; asking for a different picture drops the held one and queues `Job::Full`; `pub fn drop_full(&mut self)`. The slot is not counted in `TEXTURE_BYTES`. A full job is never dropped from the queue in favour of thumbnails, and a new one replaces a queued one.
- In `inspector::image_view`: compute the scale as today; when `needs_full`, ask `full_image` and draw it when ready, else keep drawing the preview. `drop_full` when the selected entry changes or the inspector hides. Time from the first `needs_full` frame to the full texture arriving goes to `timings::note_sharp`.

- [ ] **Step 1: Write the failing tests** in `sharp.rs`:

```rust
#[test]
fn the_full_picture_is_wanted_only_when_it_would_show_more() {
    // 6000×4000 shown fitted in 500 points on a 2x screen: 1000 pixels, the 1400 preview is enough.
    assert!(!needs_full((6000, 4000), 500.0, 2.0, 1400, 8192));
    // Zoomed so it spans 3000 points: needs more than 1400.
    assert!(needs_full((6000, 4000), 3000.0, 2.0, 1400, 8192));
    // A small picture never needs it, however far it is zoomed.
    assert!(!needs_full((800, 600), 5000.0, 2.0, 1400, 8192));
    // A renderer that can't hold more than the preview gains nothing.
    assert!(!needs_full((6000, 4000), 3000.0, 2.0, 1400, 1024));
}

#[test]
fn the_full_side_is_capped() {
    assert_eq!(full_side(16_384), 8192);
    assert_eq!(full_side(4096), 4096);
    assert_eq!(full_side(0), 1);
}
```

and in `decode.rs`: a generated 9000×100 PNG decoded with `None` through the capped entry point used by `Job::Full` has longest side 8192 and `real == (9000, 100)`.

- [ ] **Step 2: Run** them — Expected: FAIL.
- [ ] **Step 3: Implement** `sharp.rs`, the loader slot and job, and the inspector change.
- [ ] **Step 4: Run** `cargo test --release` and clippy — Expected: all pass, 0 warnings.
- [ ] **Step 5: Look at it.** In a scripted picture run on a 6000×4000 picture with fine detail (a generated one with one-pixel lines), zoom to actual size: the picture after the swap shows the lines, the picture before shows them smeared, and the thumbnails in the list behind are still there.
- [ ] **Step 6: Commit** — `Load the full picture when the inspector zooms past the preview`.

---

### Task 6: Animated pictures

**Files:**
- Create: `src/animation.rs`
- Modify: `src/main.rs`, `src/preview.rs`, `src/ui/inspector.rs`, `src/ui/files.rs`, `src/settings.rs`, `src/ui/settings_page.rs`

**Interfaces:**
- Produces, in `animation.rs`:
  - `pub const FRAME_BYTES: usize = 64 << 20;`
  - `pub fn may_animate(lower_name: &str) -> bool` — ends `.gif` or `.webp`.
  - `pub struct Clip { pub frames: Vec<egui::ColorImage>, pub delays: Vec<Duration> }`
  - `pub fn load(path: &Path, size: u32) -> Option<Clip>` — `None` for a picture with fewer than two frames; frames scaled to fit `size`; stops adding frames at `frames_within`.
  - `pub fn frames_within(width: u32, height: u32, budget: usize) -> usize` — at least 1.
  - `pub fn clean_delay(delay: Duration) -> Duration` — anything under 20 ms becomes 100 ms, as browsers do.
  - `pub fn frame_at(delays: &[Duration], elapsed: Duration) -> (usize, Duration)` — the frame showing at `elapsed` when looping, and how long until the next one; `(0, Duration::MAX)` for an empty or single-frame list.
- Produces, on `Loader`: `pub fn clip(&mut self, path: &Path, size: u32, modified: Option<SystemTime>) -> Option<&[(egui::TextureHandle, Duration)]>` — queues `Job::Clip`; holds at most two clips (the inspector's and the hovered tile's), outside `TEXTURE_BYTES`.
- Produces, in `settings.rs`: `pub play_animations: bool` (default true); in Settings › Files a toggle "Play animated pictures" — tip "GIFs and animated WebPs move in the inspector, and under the pointer in icon views."
- Inspector: when `play_animations` and `may_animate` and a clip is ready, draw `frame_at` and call `ctx.request_repaint_after(until_next)` only while the window has focus and the clip is not paused; a click on the picture toggles pause (a drag still pans). Icon views: the same while the tile is hovered, at `THUMBNAIL_SIZE`.

- [ ] **Step 1: Write the failing tests** in `animation.rs`:

```rust
#[test]
fn the_frame_follows_the_clock_and_loops() {
    let delays = [Duration::from_millis(100), Duration::from_millis(50), Duration::from_millis(100)];
    assert_eq!(frame_at(&delays, Duration::ZERO), (0, Duration::from_millis(100)));
    assert_eq!(frame_at(&delays, Duration::from_millis(120)), (1, Duration::from_millis(30)));
    assert_eq!(frame_at(&delays, Duration::from_millis(250)).0, 0);
    assert_eq!(frame_at(&[], Duration::from_secs(9)), (0, Duration::MAX));
    assert_eq!(frame_at(&[Duration::from_millis(10)], Duration::from_secs(9)), (0, Duration::MAX));
}

#[test]
fn delays_too_short_to_show_are_slowed() {
    assert_eq!(clean_delay(Duration::ZERO), Duration::from_millis(100));
    assert_eq!(clean_delay(Duration::from_millis(10)), Duration::from_millis(100));
    assert_eq!(clean_delay(Duration::from_millis(40)), Duration::from_millis(40));
}

#[test]
fn frames_are_capped_by_memory() {
    assert_eq!(frames_within(1000, 1000, 64 << 20), 16);
    assert_eq!(frames_within(20_000, 20_000, 64 << 20), 1);
}

#[test]
fn a_moving_gif_loads_as_a_clip_and_a_still_one_does_not() {
    let dir = sandbox("clip");
    let moving = write_gif(&dir.join("m.gif"), 3, 0); // three frames, zero delay
    let clip = load(&moving, 192).unwrap();
    assert_eq!(clip.frames.len(), 3);
    assert!(clip.delays.iter().all(|delay| *delay == Duration::from_millis(100)));
    let still = write_gif(&dir.join("s.gif"), 1, 0);
    assert!(load(&still, 192).is_none());
    assert!(may_animate("a.gif") && may_animate("a.webp") && !may_animate("a.png"));
}
```

`write_gif` is a test helper using `image::codecs::gif::GifEncoder`.

- [ ] **Step 2: Run** `cargo test --release animation::` — Expected: FAIL.
- [ ] **Step 3: Implement** `animation.rs` with `image`'s `AnimationDecoder` for GIF and WebP, then the loader slot, the setting, the inspector and the icon-view hover.
- [ ] **Step 4: Run** `cargo test --release` and clippy — Expected: all pass, 0 warnings.
- [ ] **Step 5: Look at it.** With Show timings on and a GIF selected, "Frames in the last second" is above zero while it plays and falls to zero when paused, when another file is chosen, and with the setting off.
- [ ] **Step 6: Commit** — `Play animated GIFs and WebPs in the inspector and under the pointer`.

---

### Task 7: Batch resize

**Files:**
- Modify: `src/resize.rs`, `src/fsops.rs`

**Interfaces:**
- Consumes: `decode::{decode, only_system_reads}`, `timings::note_resize`.
- Produces, in `resize.rs`:
  - `can_resize` is also true for a path where `only_system_reads(extension)` on a Mac or Windows; false for those on Linux.
  - `resize_one` reads formats `format_of` knows exactly as today. For the others it uses `decode(path, None)` and saves `Name (Small).jpg` as JPEG at `spec.jpeg_quality`.
  - `pub fn workers() -> usize` — one fewer than the processor's cores, between 1 and 4.
  - `pub fn resize_many(sources: &[PathBuf], spec: &ResizeSpec, workers: usize, stopped: &(dyn Fn() -> bool + Sync), done: &mut dyn FnMut(&Path, Result<Option<PathBuf>, String>))` — resizes up to `workers` at once; calls `done` once per source, in the order of `sources`; after `stopped()` turns true it starts no more pictures and calls `done` for none of the unstarted ones.
- In `fsops`, a `JobKind::Resize` job runs through `resize_many` in place of the per-source call. Progress, the made files recorded for undo, the "already small" count and failure messages stay exactly as they are.

- [ ] **Step 1: Write the failing tests** in `resize.rs`:

```rust
#[test]
fn many_are_resized_at_once_and_reported_in_order() {
    let dir = sandbox("many");
    let sources: Vec<PathBuf> = (0..12).map(|n| picture(&dir, &format!("p{n:02}.png"), 400, 300)).collect();
    let mut seen = Vec::new();
    resize_many(&sources, &spec(100, 100, ResizeFit::Fit), 4, &|| false, &mut |path, result| {
        seen.push(path.to_path_buf());
        assert_eq!(size(&result.unwrap().unwrap()), (100, 75));
    });
    assert_eq!(seen, sources);
}

#[test]
fn stopping_starts_no_more() {
    let dir = sandbox("many-stop");
    let sources: Vec<PathBuf> = (0..40).map(|n| picture(&dir, &format!("p{n:02}.png"), 400, 300)).collect();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut count = 0;
    resize_many(&sources, &spec(100, 100, ResizeFit::Fit), 2, &|| stop.load(Ordering::Relaxed), &mut |_, _| {
        count += 1;
        stop.store(true, Ordering::Relaxed);
    });
    assert!(count < 40);
    let made = std::fs::read_dir(&dir).unwrap().count() - 40;
    assert!(made <= count + 2, "no more than the ones already under way");
}

#[test]
fn a_failure_among_many_is_reported_for_its_own_picture() {
    let dir = sandbox("many-bad");
    let good = picture(&dir, "good.png", 400, 300);
    let bad = dir.join("bad.png");
    std::fs::write(&bad, b"rubbish").unwrap();
    let mut results = Vec::new();
    resize_many(&[good, bad.clone()], &spec(100, 100, ResizeFit::Fit), 2, &|| false, &mut |path, result| results.push((path.to_path_buf(), result.is_ok())));
    assert_eq!(results[1], (bad, false));
    assert!(results[0].1);
}

#[cfg(target_os = "macos")]
#[test]
fn a_heic_is_resized_into_a_jpeg() {
    let dir = sandbox("heic-resize");
    let heic = heic_picture(&dir, 400, 300); // made with sips, as in decode's test
    assert!(can_resize(&heic));
    let made = resize_one(&heic, &spec(100, 100, ResizeFit::Fit)).unwrap().unwrap();
    assert_eq!(made.extension().unwrap(), "jpg");
    assert_eq!(size(&made), (100, 75));
}
```

The existing tests in `resize.rs` must pass unchanged; they are what proves results for today's formats do not change.

- [ ] **Step 2: Run** `cargo test --release resize::` — Expected: FAIL.
- [ ] **Step 3: Implement** `resize_many` with scoped threads, then the new input formats, then the `fsops` change.
- [ ] **Step 4: Run** `cargo test --release` and clippy — Expected: all pass, 0 warnings.
- [ ] **Step 5: Commit** — `Resize several pictures at once, and take HEIC, AVIF, TIFF and RAW`.

---

### Task 8: The figures, and what the user reads

**Files:**
- Modify: `test-reports/pictures-2026-12.md`, `README.md`, `ROADMAP.md`, `Mac test list.md`

- [ ] **Step 1: Take the "After" figures** exactly as the baseline was taken in Task 1, on a release build: first visit with an empty store, second visit in the same run, first visit after a restart (store full), the Sharp picture line at actual size, and the Resize line for the same 100 pictures. Add the store's size for the 1,000 pictures.
- [ ] **Step 2: Write the report**: a before/after table, the machine, that the pictures were generated and what that understates, and a "Not tried" list: real camera photos and RAW, Windows (WIC, HEIC and RAW extensions, the store's folder), Linux, a network drive, an unplugged drive with Trim now.
- [ ] **Step 3: Update** the README (formats, kept thumbnails and where, sharp zoom, animated pictures, resize), the ROADMAP's "Done lately", and add to `Mac test list.md`: the Settings rows and both buttons, the one-time note, a HEIC and a RAW from a real camera, zoom to actual size on a camera photo, a GIF in the inspector and under the pointer, resize a HEIC.
- [ ] **Step 4: Run** `cargo test --release` and clippy — Expected: all pass, 0 warnings.
- [ ] **Step 5: Commit** — `Record what the picture pipeline gained and what's still to try`.
