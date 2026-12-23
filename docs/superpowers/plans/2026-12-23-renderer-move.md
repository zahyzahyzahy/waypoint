# Modern Renderer With Fallback and Timing Overlay Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Waypoint draws through wgpu (Metal, DirectX 12, Vulkan) by default, starts on OpenGL when wgpu can't start, and has a hidden overlay showing where time goes.

**Architecture:** A new `src/render.rs` owns the renderer choice, the fallback decision and the name of what's in use; `src/main.rs` calls `run_native` once with wgpu and, if that fails before the app exists, once more with OpenGL. A new `src/timings.rs` owns the overlay's figures behind one on/off flag; `src/preview.rs` reports thumbnail times to it only while it's on, and `src/ui/overlays.rs` draws the panel.

**Tech Stack:** Rust 2021, eframe/egui 0.37 with both the `glow` and `wgpu` features, wgpu 30 (already in `Cargo.lock`).

**Spec:** `docs/superpowers/specs/2026-12-23-renderer-move-design.md`

## Global Constraints

- Work on a branch named `renderer-move`, not on `main`.
- Both renderers stay compiled in. No renderer setting in the Settings page.
- `WAYPOINT_RENDERER=gl` forces OpenGL; with it set, wgpu isn't tried.
- An error after the app was created is not retried.
- Nothing looks or behaves differently: no drawing code changes outside what Glass on a Mac needs.
- The overlay is off at start, not saved, has no default key, measures nothing while off, and never forces a redraw.
- No new dependencies beyond eframe's `wgpu` feature.
- User-facing wording is plain English, as in the rest of the app ("Show timings", "Drawing: Metal").
- `cargo test --release` and `cargo clippy --all-targets --release` pass after every task (the CI commands in `.github/workflows/build.yml`).

## Review Focus

1. **wgpu starts but the window is opaque on a Mac.** Glass should still frost the desktop; if it can't, Glass on a Mac must use OpenGL (Task 2, `wants_opengl_for_glass`).
2. **`WAYPOINT_RENDERER` with odd values** (`GL`, ` gl `, `metal`, empty). Only `gl`, ignoring case and surrounding spaces, forces OpenGL; anything else means the default (Task 1 tests).
3. **Both renderers fail.** Waypoint should end with the error printed and a non-zero exit, not hang or loop (Task 1 tests on `should_fall_back`: an OpenGL failure is never retried).
4. **Overlay opened before any frame was recorded, or after a long idle.** It should show dashes, not divide by zero or show stale figures as current (Task 3 tests on an empty and an aged-out `Frames`).
5. **Screenshot runs under wgpu.** `--screenshot` must still save a picture and exit within its 120 seconds (Task 2 check by hand; it has no self-check today).

---

### Task 1: Renderer choice and fallback

**Files:**
- Create: `src/render.rs`
- Modify: `Cargo.toml` (eframe features), `src/main.rs` (`mod render;`, the `NativeOptions` and `run_native` block at lines 104–126), `src/app.rs` (`App::new`)

**Interfaces:**
- Produces, all in `src/render.rs`:
  - `pub enum Choice { Modern, OpenGl }` (derives `Clone, Copy, PartialEq, Eq, Debug`)
  - `pub fn first_choice(variable: Option<&str>) -> Choice`
  - `pub fn should_fall_back(tried: Choice, app_created: bool) -> bool`
  - `pub fn label(modern_backend: Option<&str>, fell_back: bool) -> String`
  - `pub fn set_in_use(label: String)` and `pub fn in_use() -> String` (a `OnceLock<String>`; `in_use` returns `"OpenGL"` if never set)
  - `pub fn note_app_created()` and `pub fn app_created() -> bool` (an `AtomicBool`)

- [ ] **Step 1: Write the failing tests** in `src/render.rs` under `#[cfg(test)] mod tests`

```rust
#[test]
fn only_gl_forces_opengl() {
    assert_eq!(first_choice(None), Choice::Modern);
    assert_eq!(first_choice(Some("gl")), Choice::OpenGl);
    assert_eq!(first_choice(Some(" GL ")), Choice::OpenGl);
    assert_eq!(first_choice(Some("")), Choice::Modern);
    assert_eq!(first_choice(Some("metal")), Choice::Modern);
}

#[test]
fn falls_back_only_from_modern_before_the_app_exists() {
    assert!(should_fall_back(Choice::Modern, false));
    assert!(!should_fall_back(Choice::Modern, true));
    assert!(!should_fall_back(Choice::OpenGl, false));
    assert!(!should_fall_back(Choice::OpenGl, true));
}

#[test]
fn names_what_is_drawing() {
    assert_eq!(label(Some("Metal"), false), "Metal");
    assert_eq!(label(None, false), "OpenGL");
    assert_eq!(label(None, true), "OpenGL (fallback)");
}
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test --release render::`
Expected: does not compile, the functions aren't defined.

- [ ] **Step 3: Implement `src/render.rs`** with the signatures above, and add `mod render;` to `src/main.rs`.

- [ ] **Step 4: Run the tests**

Run: `cargo test --release render::`
Expected: 3 passed.

- [ ] **Step 5: Add `"wgpu"` to eframe's feature list in `Cargo.toml`**, keeping `"glow"`.

- [ ] **Step 6: Start with the chosen renderer and fall back in `src/main.rs`**

Replace the single `run_native` call with a helper `fn run(choice: render::Choice, fell_back: bool, viewport: egui::ViewportBuilder, options: app::Options, taking_picture: bool) -> eframe::Result`, which sets `NativeOptions::renderer` to `eframe::Renderer::Wgpu` or `Glow`. `main` calls it with `render::first_choice(std::env::var("WAYPOINT_RENDERER").ok().as_deref())`; on `Err`, if `render::should_fall_back(choice, render::app_created())`, it prints the error to stderr and calls `run` again with `Choice::OpenGl` and `fell_back = true`. `viewport` and `options` are cloned for the first call (`app::Options` gains `#[derive(Clone)]`).

In the creation closure, before `App::new`: call `render::note_app_created()`, then `render::set_in_use(render::label(backend, fell_back))`, where `backend` is `cc.wgpu_render_state.as_ref().map(|state| state.adapter.get_info().backend)` turned into `"Metal"`, `"DirectX 12"`, `"Vulkan"` or `"OpenGL"` (wgpu's own GL backend) by a private `fn backend_name(backend: eframe::wgpu::Backend) -> &'static str`.

- [ ] **Step 7: Confirm the second start works in one process**

Temporarily make the first `run` return an error before the closure runs (for example, ask wgpu for no backends at all through `NativeOptions::wgpu_options`), start Waypoint, and confirm the window opens on OpenGL. Remove the temporary change. If the second `run_native` fails on this system, replace the in-process retry with starting `std::env::current_exe()` again with `WAYPOINT_RENDERER=gl` and the same arguments, then exiting with the child's status; note in the commit message which was needed.

- [ ] **Step 8: Run everything**

Run: `cargo test --release` then `cargo clippy --all-targets --release`
Expected: all pass, no warnings.

Run: `cargo run --release`, then `WAYPOINT_RENDERER=gl cargo run --release`
Expected: the window opens and looks the same both times.

- [ ] **Step 9: Commit**

```bash
git add Cargo.toml Cargo.lock src/render.rs src/main.rs src/app.rs
git commit -m "Draw with wgpu, falling back to OpenGL when it can't start"
```

---

### Task 2: Glass and screenshots on the new renderer

**Files:**
- Modify: `src/main.rs` (the `run` helper from Task 1), `src/render.rs`

**Interfaces:**
- Consumes: `render::Choice`, `render::first_choice`
- Produces: `pub fn wants_opengl_for_glass(style_is_glass: bool, is_mac: bool, modern_is_see_through: bool) -> bool` in `src/render.rs`, used only if Step 2 can't make wgpu see-through.

- [ ] **Step 1: Check Glass on a Mac under wgpu**

Run Waypoint, choose Settings › Appearance › Glass. Expected: the desktop shows frosted behind the window, as it does with `WAYPOINT_RENDERER=gl`.

- [ ] **Step 2: If the window is opaque, ask wgpu for a see-through surface**

The viewport is already `with_transparent(true)`. Check that the surface's alpha mode is not `Opaque` (eframe's `egui_wgpu::WgpuConfiguration` in `NativeOptions::wgpu_options`; on Metal the wanted mode is `PostMultiplied` or `PreMultiplied`), and that the clear colour has zero alpha (`App::clear_color` in `src/app.rs`, if overridden). Repeat Step 1.

- [ ] **Step 3: Only if Step 2 can't be made to work, keep Glass on OpenGL**

Write the failing test, then implement:

```rust
#[test]
fn glass_on_a_mac_keeps_opengl_when_the_modern_window_is_opaque() {
    assert!(wants_opengl_for_glass(true, true, false));
    assert!(!wants_opengl_for_glass(true, true, true));
    assert!(!wants_opengl_for_glass(false, true, false));
    assert!(!wants_opengl_for_glass(true, false, false));
}
```

`main` reads the saved style before choosing (settings are loaded in `src/settings.rs`) and starts on OpenGL when it returns true. Switching to Glass during a run then says, in the Appearance page, that it shows after a restart. Record in the spec that this path was taken.

- [ ] **Step 4: Check a screenshot run**

Run: `cargo run --release -- --screenshot <scratch>/shot.png` and the same with `WAYPOINT_RENDERER=gl`.
Expected: both exit by themselves with status 0, and the two pictures look the same.

- [ ] **Step 5: Check the rest by eye**, in both renderers: thumbnails in the three icon sizes, the inspector's zoom and pan on a large picture, a PDF page, each icon pack, and the lifted-tile shadows in Ledger.

- [ ] **Step 6: Run the checks and commit**

Run: `cargo test --release` then `cargo clippy --all-targets --release`

```bash
git add src/main.rs src/render.rs src/app.rs
git commit -m "Keep the Glass style and picture runs working on wgpu"
```

---

### Task 3: Timing figures

**Files:**
- Create: `src/timings.rs`
- Modify: `src/main.rs` (`mod timings;`), `src/preview.rs` (`work` at line 326, `Loader::poll` at line 193, a new `Loader::waiting`)

**Interfaces:**
- Produces, in `src/timings.rs`:
  - `pub fn on() -> bool`, `pub fn set_on(on: bool)` (an `AtomicBool`, false at start)
  - `pub fn note_decode(took: Duration)`, `pub fn note_handover(took: Duration)`
  - `pub fn last_decode() -> Option<Duration>`, `pub fn last_handover() -> Option<Duration>`
  - `pub struct Frames` with `pub fn new() -> Self`, `pub fn push(&mut self, at: Instant, seconds: f32)`, `pub fn summary(&self, now: Instant) -> Option<FrameSummary>`
  - `pub struct FrameSummary { pub latest_ms: f32, pub average_ms: f32, pub worst_ms: f32, pub last_second: u32 }`
- Produces, in `src/preview.rs`: `pub fn waiting(&self) -> usize` on `Loader` (the number of jobs in the queue).

"Frame time" is the time Waypoint spent building the frame, as eframe reports it (`frame.info().cpu_usage`). "Hand-over" is the time `Loader::poll` spends giving one finished picture to egui; the copy to the graphics card happens inside the renderer afterwards and can't be timed per picture.

- [ ] **Step 1: Write the failing tests** in `src/timings.rs`

```rust
#[test]
fn nothing_recorded_gives_no_summary() {
    assert!(Frames::new().summary(Instant::now()).is_none());
}

#[test]
fn summarises_the_last_two_seconds() {
    let start = Instant::now();
    let mut frames = Frames::new();
    frames.push(start, 0.050);                                  // too old by the time we ask
    frames.push(start + Duration::from_millis(1500), 0.004);
    frames.push(start + Duration::from_millis(2600), 0.010);
    frames.push(start + Duration::from_millis(3000), 0.006);
    let summary = frames.summary(start + Duration::from_millis(3000)).unwrap();
    assert!((summary.latest_ms - 6.0).abs() < 0.01);
    assert!((summary.worst_ms - 10.0).abs() < 0.01);
    assert!((summary.average_ms - 20.0 / 3.0).abs() < 0.01);
    assert_eq!(summary.last_second, 2);
}

#[test]
fn frames_older_than_two_seconds_give_no_summary() {
    let start = Instant::now();
    let mut frames = Frames::new();
    frames.push(start, 0.004);
    assert!(frames.summary(start + Duration::from_secs(5)).is_none());
}

#[test]
fn thumbnail_times_are_kept_only_while_on() {
    set_on(false);
    note_decode(Duration::from_millis(7));
    assert_eq!(last_decode(), None);
    set_on(true);
    note_decode(Duration::from_millis(7));
    assert_eq!(last_decode(), Some(Duration::from_millis(7)));
    set_on(false);
    assert_eq!(last_decode(), None);
}
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test --release timings::`
Expected: does not compile.

- [ ] **Step 3: Implement `src/timings.rs`.** `Frames` is a `VecDeque<(Instant, f32)>`; `push` drops entries older than two seconds. The two thumbnail times are `AtomicU64` microseconds with 0 meaning none; `set_on(false)` clears them.

- [ ] **Step 4: Run the tests**

Run: `cargo test --release timings::`
Expected: 4 passed.

- [ ] **Step 5: Report thumbnail times from `src/preview.rs`.** In `work`, around the `load_image` call for `Job::Image` only: if `timings::on()`, take an `Instant` before and call `timings::note_decode` after. In `Loader::poll`, around the `ctx.load_texture` call in the `Loaded::Image` arm, the same with `note_handover`. Add `Loader::waiting`. No `Instant` is taken while the flag is off.

- [ ] **Step 6: Run the checks and commit**

Run: `cargo test --release` then `cargo clippy --all-targets --release`

```bash
git add src/timings.rs src/main.rs src/preview.rs
git commit -m "Keep frame and thumbnail timings while the overlay is on"
```

---

### Task 4: The overlay, its command and the Drawing line

**Files:**
- Modify: `src/commands.rs` (the `Action` enum and the list near line 168), `src/actions.rs` (the dispatch `match`, near line 643), `src/app.rs` (`App::update`, and a `timings::Frames` field on `Shared` or `App`), `src/ui/overlays.rs`, `src/ui/settings_page.rs` (the Appearance page, after "Style" at line 226), `README.md`, `ROADMAP.md`
- Modify: `docs/superpowers/specs/2026-12-23-renderer-move-design.md` (two wording fixes, Step 5)

**Interfaces:**
- Consumes: `timings::{on, set_on, Frames, FrameSummary, last_decode, last_handover}`, `Loader::waiting`, `render::in_use`
- Produces: `Action::ShowTimings`; `pub(crate) fn timings_panel(ctx: &egui::Context, lines: &[String])` in `src/ui/overlays.rs`; `pub(crate) fn timing_lines(renderer: &str, frames: Option<&FrameSummary>, waiting: usize, decode: Option<Duration>, handover: Option<Duration>) -> Vec<String>` in `src/timings.rs`.

- [ ] **Step 1: Write the failing tests**

In `src/timings.rs`:

```rust
#[test]
fn lines_show_dashes_for_what_is_not_known() {
    let lines = timing_lines("Metal", None, 0, None, None);
    assert_eq!(lines, [
        "Drawing: Metal",
        "Frame: – ms (average –, worst –)",
        "Frames in the last second: –",
        "Thumbnails waiting: 0",
        "Last thumbnail: decode –, hand-over –",
    ]);
}

#[test]
fn lines_show_figures_to_one_decimal() {
    let summary = FrameSummary { latest_ms: 6.0, average_ms: 6.67, worst_ms: 10.0, last_second: 2 };
    let lines = timing_lines("OpenGL (fallback)", Some(&summary), 12,
        Some(Duration::from_micros(7300)), Some(Duration::from_micros(400)));
    assert_eq!(lines, [
        "Drawing: OpenGL (fallback)",
        "Frame: 6.0 ms (average 6.7, worst 10.0)",
        "Frames in the last second: 2",
        "Thumbnails waiting: 12",
        "Last thumbnail: decode 7.3 ms, hand-over 0.4 ms",
    ]);
}
```

In `src/commands.rs`, beside the existing tests:

```rust
#[test]
fn show_timings_is_listed_with_no_default_key() {
    let command = COMMANDS.iter().find(|c| c.action == Action::ShowTimings).expect("listed");
    assert_eq!(command.title, "Show timings");
    assert!(command.keys.is_empty());
}
```

(Use the list's and fields' real names as the neighbouring tests in that module do.)

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test --release timing_lines` and `cargo test --release show_timings`
Expected: do not compile.

- [ ] **Step 3: Implement.**
  - `timing_lines` as tested.
  - `Action::ShowTimings`, listed as `g(A::ShowTimings, "View", "Show timings", "performance frame rate speed fps renderer drawing thumbnails", &[])` (use the group name the other view toggles use). Its handler flips `timings::set_on(!timings::on())`.
  - In `App::update`, only while `timings::on()`: push `frame.info().cpu_usage` (when `Some`) into the `Frames`, build the lines and call `timings_panel`. Nothing calls `request_repaint` for it.
  - `timings_panel`: an `egui::Area` anchored to the bottom right, above the status bar, in the theme's panel colour and the monospace font, not interactable, so clicks pass through.
  - Appearance page: under a new heading "Drawing", one label `format!("Drawing: {}", render::in_use())`.

- [ ] **Step 4: Run the tests, then look at it**

Run: `cargo test --release` then `cargo clippy --all-targets --release`
Expected: all pass.

Run Waypoint, open the command list, choose Show timings in a folder of pictures, scroll, then leave it alone for ten seconds. Expected: figures change while scrolling; when idle the panel stops changing and Waypoint's CPU use drops to what it is with the overlay off.

- [ ] **Step 5: Bring the words up to date.**
  - `README.md`: under "What it does", one bullet on drawing (wgpu by default, OpenGL when it can't start, `WAYPOINT_RENDERER=gl` to force it) and the Show timings command.
  - `ROADMAP.md`: add the move to "Done lately".
  - The spec: "Settings › About" becomes "Settings › Appearance, under Drawing" (there is no About page), and "decode and to upload" becomes "decode and to hand over to the renderer", with the one-line reason from Task 3.

- [ ] **Step 6: Commit**

```bash
git add src/commands.rs src/actions.rs src/app.rs src/timings.rs src/ui/overlays.rs src/ui/settings_page.rs README.md ROADMAP.md docs/superpowers/specs/2026-12-23-renderer-move-design.md
git commit -m "Add the Show timings overlay and say what's drawing in Settings"
```

---

### Task 5: Before and after figures, and the other systems

**Files:**
- Create: `test-reports/renderer-2026-12.md`
- Modify: `Mac test list.md` (add the Glass and Show timings checks)

**Interfaces:**
- Consumes: the finished branch, and `main` at the commit the branch started from.

- [ ] **Step 1: Measure both builds on this Mac**, `main` and `renderer-move`, each with `cargo build --release`, and for the branch also with `WAYPOINT_RENDERER=gl`. Record in `test-reports/renderer-2026-12.md`:
  - size of `target/release/waypoint` (15,981,936 bytes on `main` today)
  - time from start to the first frame (three starts each, the middle one)
  - memory at idle with one folder open, after 30 seconds
  - frame time (average and worst from Show timings) while scrolling a folder of several thousand pictures in the medium icon view; `main` has no overlay, so compare the branch on wgpu with the branch on OpenGL

- [ ] **Step 2: Push the branch and read the CI run.** `.github/workflows/build.yml` builds and runs the self-checks on Windows, macOS and Linux. Expected: all three pass. Add each system's download size from the run to the report.

- [ ] **Step 3: Say plainly in the report what wasn't checked by hand:** a real Windows and Linux window on wgpu, the fallback on a machine with no modern graphics driver, and Wayland. List them in the report as things to try before a release.

- [ ] **Step 4: Judge the anti-goals.** If start time or idle memory is clearly worse than `main`, stop and report the figures before merging; trimming wgpu's backends and features per system is the first thing to try.

- [ ] **Step 5: Commit**

```bash
git add test-reports/renderer-2026-12.md "Mac test list.md"
git commit -m "Record what the renderer move cost and what's still to try"
```
