# Carbon: a flat, dense look, window buttons in the tab row, storage bars on shares, fast motion

## Why

The default look (Ledger) is roomy and soft: rounded panels floating on a ground, small-capital
labels, a standard title bar above the tabs on Windows. The owner wants the opposite, shown in a
reference screenshot of another file manager: dark, flat, dense, with the window's own buttons in the
tab row and a small bar under each network share showing how full it is. Things should also move
when they change, quickly, with a way to turn the movement down.

Mockups the owner saw: `.superpowers/brainstorm/75247-1798095238/content/new-look.html` (Windows) and
`mac-look.html` (macOS). The name "Carbon" is the builder's call.

## Goals

- A new look, Carbon, with a dark and a light scheme, that is the default.
- On Windows, no title bar: minimise, maximise and close sit at the right of the tab row.
- On macOS, the three window buttons sit at the top-left on the same row as the tabs.
- Every connected network share shows a storage bar like local drives do.
- Fast animations for things that open, close, move and appear, and a Motion setting that can reduce
  them or turn them off.

## Non-goals

- The other looks (Ledger, Mist, Dusk, Sage, Glass, Classic) are not redesigned. They stay in Settings.
- Linux keeps its standard title bar.
- No storage bars for Remote connections (SFTP, FTP, WebDAV, S3) or disconnected shares.

## Anti-goals

- A Windows window that can't be moved, resized, snapped with Win+arrows or dragged to a screen edge.
- Animation that makes anything wait: input is never blocked while something moves.
- Someone who chose a look themself being moved off it.

## Approaches

1. **A new look beside the others, made the default (picked).** Carbon is one more entry in the list of
   looks, drawn by a `flat` flag on the palette the way Ledger has `ledger`. Existing choices survive.
2. **Restyle Ledger in place.** Less code, but removes a look people may have chosen and that the Mac
   build was tuned for.
3. **Only new colours on the Classic look.** Cheapest, but Classic's rows, tabs and headings aren't dense
   or square enough; it would not match the mockup.

The owner saw the design with (1) and went on to refine it, on both systems.

## The look

- Colours (dark): list `#17191A`, sidebar and bars `#1D1F20`/`#232627`, text boxes `#151617`, hairlines
  `#2E3233`, text `#DCDEE0`, secondary `#8B9096`, faint `#5F6468`, accent `#2F9FE0`, selection `#12384F`,
  hover `#272B2C`, folders `#E8B93F`, warnings `#E5645F`. A light scheme with the same structure is the
  builder's to derive.
- Square corners everywhere (radius 0 to 2). Panels meet at one-pixel hairlines, edge to edge; no
  ground showing between them, no shadows, no lift.
- Section headings in plain sentence case in the normal font, with the arrow at the right.
- Folders are filled yellow, not outlined.
- Rows: 25 px in the sidebar and in the Details view at default zoom. Tab row 34 px, navigation bar 36 px,
  status bar 26 px.
- The tab in use is the list's colour with a 2 px accent line along its top; other tabs are the
  strip's colour, separated by hairlines.
- The selected file row is the selection colour with a one-pixel accent outline.

## Window buttons

- **Windows:** the window is made without the system's decorations. The tab row of the top-right panel
  ends with minimise, maximise/restore and close, each 46 px wide and the row's height; close turns
  red under the pointer. Bare tab-row space moves the window; a double-click on it maximises or
  restores (this replaces "double-click for a new tab" on Windows, as it already does on the Mac). A
  thin band along each edge and corner resizes. When maximised there is no resize band. The sidebar's
  top corner, level with the tabs, holds the main menu and the sidebar toggle.
- **macOS:** as today, content runs behind the hidden title bar. The sidebar's top corner is the tab
  row's height so the three buttons sit level with the tabs; with the sidebar hidden they sit at the
  start of the tabs, as now.
- This applies in every look, not only Carbon.
- Known loss on Windows 11: the snap-layouts flyout on hovering maximise. Edge snapping and Win+arrows
  must keep working.

## Storage bars

- Each connected share in the Network section gets a bar under its row, the same bar local drives
  get. Free and total space are read for the share's mounted path off the UI thread, refreshed with the
  drive list, and never block drawing; a share that doesn't answer shows no bar.
- The bar is the accent colour, and the warning colour from 90% full. This holds for drives too.
- Hovering a share or drive shows a card: name and address, file system, free space, size.

## Motion

- Motion setting, replacing today's Off / Gentle / Lively: **Off**, **Reduced**, **Fast** (default),
  **Lively**. Someone on Gentle moves to Fast; Off and Lively stay.
- Fast: fades and colour changes 90 ms, movement 120 ms, never longer than 150 ms.
- Reduced: fades only, 90 ms. Nothing slides, grows or changes size.
- On first run, if the system asks for reduced motion (macOS "Reduce motion", Windows "Animation
  effects" off), Waypoint starts on Reduced.
- What moves in Fast and Lively, in addition to what eases today (hover, tabs' colours, folder
  arriving, tiles lifting, menus appearing):
  - sidebar sections slide open and closed;
  - the sidebar slides in and out when shown or hidden;
  - a new tab grows in from zero width, a closed one shrinks away, and the others slide over;
  - storage bars grow from empty to their value when they first appear, and ease to a new value;
  - the selection highlight fades in on the row it lands on.

## Left to the builder

- The light Carbon scheme's exact colours.
- How the resize bands and button hit areas are done under eframe 0.37 on Windows, including keeping
  the window's shadow if the system allows it.
- Whether Carbon's row heights come from the palette or from the existing density settings.
- Moving stock defaults to Carbon follows the existing `defaults_version` pattern in `settings.rs`.

## Checking it

- macOS: run and take pictures with `--screenshot` in Carbon dark and light, sidebar shown and hidden.
- Windows: it must compile for `x86_64-pc-windows-gnu` from the Mac. Window behaviour (move, resize,
  maximise, snap, multiple monitors, different display scaling) can only be checked on the owner's PC;
  a list of things to try goes in the report.
