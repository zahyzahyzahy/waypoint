# Carbon Look Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A flat, dense default look (Carbon, dark and light), window buttons in the tab row, storage bars on connected shares, and fast motion with Off / Reduced / Fast / Lively.

**Architecture:** Carbon is a seventh style drawn by a `flat` flag on `Palette`, next to `ledger` and `glass`. Window chrome is a small module of its own (`src/ui/chrome.rs`) used by the tab strip and the sidebar. Motion goes through one module (`src/motion.rs`) that holds the level and the two durations, so every animation asks it instead of reading `style.animation_time` directly.

**Tech Stack:** Rust, eframe/egui 0.37, `windows` crate, objc2-app-kit.

**Spec:** `docs/superpowers/specs/2026-12-24-carbon-look-design.md`

## Global Constraints

- Other looks draw exactly as before unless the spec says "every look" (window buttons, meter colours).
- Fast: fades 90 ms, movement 120 ms, nothing over 150 ms. Reduced: fades 90 ms, no movement.
- Nothing blocks the UI thread: free space for shares is read on the thread that already scans volumes.
- Linux keeps its system title bar.
- Must compile for `aarch64-apple-darwin` and `x86_64-pc-windows-gnu`; `cargo test` passes on the Mac.
- Comments and UI copy in the project's plain voice; no new dependencies.

## Review Focus

- Saved settings from before this change with `animations: false` or `lively_motion: true` → Off and Lively respectively; Gentle → Fast. (Task 5 test.)
- Someone who picked Dusk, Sage, Glass, Classic themself stays on it; stock Ledger moves to Carbon. (Task 1 test.)
- A share whose free space can't be read (total 0) shows no bar and no divide-by-zero. (Task 4 test.)
- Windows maximised: no resize bands, and the close button reaches the screen corner. (Task 3, manual list.)
- Two panels side by side: only the top-right panel's tab row carries the window buttons; with the sidebar hidden on a Mac only the top-left carries the gap. (Task 3, picture.)

---

### Task 1: Carbon schemes, the style, and the default

**Files:** Modify `src/theme.rs`, `src/settings.rs`.

**Interfaces — produces:** `Palette.flat: bool`; schemes `"Carbon Dark"`, `"Carbon Light"`; `STYLES[0]` named `"Carbon"`.

- [ ] Test in `settings.rs`: defaults are `Carbon Light`/`Carbon Dark`; settings at `defaults_version: 4` on Ledger move to Carbon; ones on `Dusk *` stay; `defaults_version` ends at 5.
- [ ] Test in `theme.rs`: `scheme_named("Carbon Dark")` has `flat`, `dark`, `radius <= 2.0`, `lift == 0.0`; `Carbon Light` has `flat`, `!dark`; both are in `SCHEMES`.
- [ ] Add `flat` to `Palette` (false in `dark()`/`light()`). Add the two schemes with the spec's dark colours; light: list `FFFFFF`, side `F3F4F5`, bar `EBEDEE`, field `FFFFFF`, border `D9DCDF`, text `1F2224`, dim `62686D`, faint `9AA0A5`, accent `0F7FC4`, selected `D8ECF9`, on_selected `1F2224`, hover `E9EBED`, folder `E0A920`, danger `D6453F`, alt_row = list, group = dim. Dark: on_selected = text, alt_row = list, group = dim, ground/card = side/list. Radius 2.
- [ ] `panel_radius()` returns 0 when `flat`. Add the style first in `STYLES`: "Flat, dark and dense: square panels edge to edge."
- [ ] `CURRENT_DEFAULTS = 5`; in `bring_up_to_date`, below the Ledger block: at `< 5`, if all three schemes start with `"Ledger "`, choose Carbon. Defaults point at Carbon.
- [ ] `cargo test settings:: theme::` passes. Commit.

### Task 2: The flat layout

**Files:** Modify `src/ui/mod.rs`, `src/ui/bars.rs`, `src/ui/sidebar.rs`, `src/ui/files.rs`, `src/theme.rs`.

**Interfaces — produces:** `bars::tab_bar_h(p: &Palette) -> f32` (34 flat, else `TAB_BAR_H`), `bars::nav_bar_h(p) -> f32` (36 flat, else `NAV_BAR_H`); every use of the two constants for layout goes through them.

- [ ] Sidebar panel when `flat`: no inner margin, fill `p.side`, separator line shown; the sidebar's rows are full width with square highlights. Status bar 26 px, fill `p.side`, hairline above.
- [ ] Sidebar: rows 25 px when flat; section heading in sentence case with the arrow at the right, `p.dim`; the filter field sits below the corner strip with 6 px side margins.
- [ ] `row_height`: Details/Tree/List return 25 at default spacing when flat (`ROW_LINE_H + 2.0 * (spacing - 1.5)`), passing the palette's `flat` in.
- [ ] Tab strip when flat: tabs fill the strip's height, no rounded tops, hairline between tabs and under the strip; the tab in use is `p.list` with a 2 px `p.accent` line on top.
- [ ] Selected file row when flat: `p.selected` fill, 1 px `p.accent` inside outline, text `p.on_selected`.
- [ ] `draw_folder` is already filled; confirm the flat schemes use it (no outline icon pack forced) and leave icon packs alone.
- [ ] Take pictures: `WAYPOINT_SCHEME="Carbon Dark" cargo run -- --screenshot shots/carbon-dark.png` and light; compare to the mockups. Ledger picture unchanged against one taken before the task. Commit.

### Task 3: Window buttons in the tab row

**Files:** Create `src/ui/chrome.rs`. Modify `src/main.rs`, `src/ui/mod.rs`, `src/ui/bars.rs`, `src/ui/sidebar.rs`, `src/theme.rs`.

**Interfaces — produces:**
- `theme::own_title_bar() -> bool`: true on Windows, and under `WAYPOINT_WIN_LOOK` in debug builds elsewhere.
- `chrome::BUTTON_W: f32 = 46.0`; `chrome::buttons_width() -> f32` (3 × 46 when `own_title_bar()`, else 0).
- `chrome::window_buttons(ui: &mut Ui, p: &Palette, strip: Rect)`: draws and handles minimise, maximise/restore, close at the strip's right end.
- `chrome::resize_bands(ui: &Ui)`: 5 px bands on edges, 9 px corners, sending `ViewportCommand::BeginResize(direction)` on press and setting the resize cursor; nothing when maximised or fullscreen.
- `window_drag_area` acts when `mac_window() || own_title_bar()`.

- [ ] `main.rs`: `#[cfg(windows)]` viewport `.with_decorations(false)`.
- [ ] `tab_strip`: when `own_title_bar()` and the panel's rect touches the window's top-right corner, take `chrome::buttons_width()` off `room` and call `window_buttons`. Double-click on bare strip maximises instead of opening a tab.
- [ ] Sidebar corner strip: `tab_bar_h` tall in every look when `mac_window() || own_title_bar()`; on Windows it holds the main menu button (left) and sidebar toggle (right); on the Mac the toggle only, right of the three buttons. The rest of it drags the window.
- [ ] `ui::draw` calls `chrome::resize_bands` last when `own_title_bar()`. Close turns `#C42B1C` with white glyph under the pointer.
- [ ] Check: `WAYPOINT_WIN_LOOK=1 cargo run -- --screenshot shots/carbon-win.png` shows the buttons; `cargo check --target x86_64-pc-windows-gnu` passes. Commit.

### Task 4: Storage bars on shares

**Files:** Modify `src/fsextra.rs`, `src/app.rs`, `src/ui/sidebar.rs`, `src/ui/mod.rs`.

**Interfaces — produces:**
- `fsextra::space_of(path: &Path) -> Option<DriveInfo>`: free and total for any mounted path (`GetDiskFreeSpaceExW` + `GetVolumeInformationW` on Windows, `statfs` on Unix); `None` when it can't be read or total is 0.
- `Shared.share_space: HashMap<String, DriveInfo>` keyed like `mounted`.
- `ui::storage_tip(ui: &mut Ui, p: &Palette, name: &str, address: &str, info: &DriveInfo)`: the hover card.

- [ ] Test: `space_of(temp_dir)` is `Some` with `free <= total` and `total > 0`; `space_of("/no/such/place")` is `None`; `DriveInfo { total: 0, .. }.percent_full() == 0`.
- [ ] The volume scan thread sends `(Vec<Volume>, HashMap<String, DriveInfo>)`, reading `space_of` for a clone of `mounted`.
- [ ] Network section: a connected share with an entry gets the same bar drives get, under its row; hover shows `storage_tip`. Drives use `storage_tip` too.
- [ ] `meter` when flat: track `p.border`, 3 px tall, square. Commit.

### Task 5: Motion

**Files:** Create `src/motion.rs`. Modify `src/main.rs`, `src/settings.rs`, `src/theme.rs`, `src/ui/settings_page.rs`, `src/ui/sidebar.rs`, `src/ui/bars.rs`, `src/ui/mod.rs`, `src/ui/files.rs`, `src/system.rs`.

**Interfaces — produces:**
- `settings::Motion { Off, Reduced, Fast, Lively }` (serde, default `Fast`); `Settings.motion: Option<Motion>`; `Settings::motion_level() -> Motion` falls back to the old `animations`/`lively_motion` pair (false → Off, lively → Lively, else Fast).
- `motion::set(level: Motion)`, `motion::fade() -> f32` (0 Off, 0.09 Reduced/Fast, 0.14 Lively), `motion::slide() -> f32` (0 Off/Reduced, 0.12 Fast, 0.22 Lively), `motion::moves() -> bool`.
- `motion::toward(ctx: &Context, id: Id, target: f32) -> f32`: eases a value to `target` over `slide()` with `theme::ease`; returns `target` at once when `!moves()`.
- `system::prefers_reduced_motion() -> bool` (macOS `NSWorkspace.accessibilityDisplayShouldReduceMotion`, Windows `SPI_GETCLIENTAREAANIMATION` off, else false).

- [ ] Tests: `motion_level()` for the three old pairs and for an explicit `Some(Reduced)`; durations per level as above; none over 0.15 for Fast.
- [ ] `apply_settings` calls `motion::set`, sets `style.animation_time = motion::fade()`, scroll animation off for Off and Reduced. Fresh settings (no saved file) start on Reduced when `prefers_reduced_motion()`.
- [ ] Settings page: Motion choice with Off, "Reduced: fades only", "Fast", "Lively, a little springy".
- [ ] Sidebar sections: body height eases open and closed with `toward` (clip to the eased height).
- [ ] Sidebar show/hide: the panel's width eases with `toward` (egui's `show_animated`-style, using `slide()`).
- [ ] Tabs: each tab's width eases from 0 when new; a closing tab eases to 0 before `Request::CloseTab` is sent (skip when `!moves()`); neighbours follow since positions are summed widths.
- [ ] Storage bars: fraction eases from 0 with `toward`, keyed by the share or drive.
- [ ] Selection highlight: fill alpha fades in over `fade()` on the newly selected row.
- [ ] Existing uses of `ui.style().animation_time * k` for movement switch to `motion::slide()`. Commit.

### Task 6: Whole-thing check

- [ ] `cargo test`, `cargo clippy -- -D warnings` if the project is clean under it today, `cargo check --target x86_64-pc-windows-gnu`.
- [ ] Pictures: Carbon dark and light, sidebar shown and hidden, `WAYPOINT_WIN_LOOK`; Ledger dark for comparison.
- [ ] `.superpowers/` added to `.gitignore`.
- [ ] Write the Windows try-list for the owner: move, resize from each edge, maximise/restore by button and double-click, Win+arrows, drag to edge, second monitor with other scaling, close.
