# Modern renderer with fallback, and a timing overlay

Project 1 of 6 in the GPU and speed work. The later projects (picture pipeline, picture tools, video in
the window, zoomable space map and 3D previews, speed outside the GPU) each get their own design.

## Why

Waypoint draws through OpenGL, which Apple has deprecated on Macs and which later GPU work (scaling
pictures on the GPU, video frames, 3D previews) can't build on well. Moving to the systems' current
graphics APIs (Metal, DirectX 12, Vulkan) is the groundwork for all of it. The timing overlay gives
numbers so later projects are judged by measurement rather than feel.

## Goals

- Waypoint draws through wgpu by default on Windows, macOS and Linux.
- If wgpu can't start, Waypoint starts on OpenGL as it does today, without the user doing anything.
- A hidden timing overlay shows where time goes, at no cost when it's off.
- Nothing looks or behaves differently to the user.

## Non-goals

- No GPU scaling, decoding or custom shaders yet. That's project 2 onward.
- No setting for choosing a renderer in the Settings page.

## Anti-goals

- Waypoint failing to open on a machine where it opens today.
- A slower start or a noticeably heavier idle (memory, battery) than today without it being measured
  and reported.

## Approaches considered

1. **Switch with fallback (chosen).** wgpu by default, OpenGL if it can't start. Both renderers ship, so
   the download grows by a few MB. Chosen because a file manager that won't open is the worst outcome.
2. **Switch outright.** Simplest and smallest, but Waypoint wouldn't open on machines with no modern
   graphics driver (some virtual machines, old PCs).
3. **Opt-in setting.** No risk, but almost nobody would turn it on and later projects couldn't rely on it.

## Design

### Renderer

- `Cargo.toml`: add eframe's `wgpu` feature beside `glow`. Both stay compiled in.
- `src/main.rs`: build `NativeOptions` with `renderer: Renderer::Wgpu` and call `run_native`. If it
  returns an error before the app was created, build the options again with `Renderer::Glow` and call
  `run_native` a second time. eframe keeps its event loop in a thread-local and reuses it
  (`eframe/src/native/run.rs`, `with_event_loop`), so a second call in the same process is expected to
  work; the builder confirms this on all three systems. If it doesn't on one of them, the fallback
  there is to start Waypoint again as a new process with the OpenGL choice passed on the command line.
- An error after the app was created (a real run that ended badly) is not retried.
- A way to force OpenGL for testing and support: the environment variable `WAYPOINT_RENDERER=gl`.
  With it set, wgpu isn't tried.
- The renderer in use is remembered for the run and shown in the timing overlay and in Settings › Appearance,
  under Drawing (one line, such as "Drawing: Metal" or "Drawing: OpenGL (fallback)"). Waypoint has no About page.
- No drawing code changes: nothing in `src/` calls OpenGL directly; pictures, icons and thumbnails all
  go through egui's texture calls (`ctx.load_texture`).

### What must still work

- The Glass style's see-through window and system blur on a Mac (`src/macblur.rs`, the transparent
  viewport in `src/main.rs`). wgpu needs the surface to be created with an alpha mode that allows this;
  if it can't be made to work, Glass on a Mac uses the OpenGL renderer and the design is revisited.
- Screenshot mode (`options.screenshot`, used for the site's pictures) produces the same pictures.
- Thumbnails, the inspector's zoom and pan, PDF pages, icon packs and shadows look the same.
- Wayland and X11 on Linux.

### Timing overlay

- A command in the command list, "Show timings", with no default key. Off at start, not saved.
- A small panel in a corner showing: the renderer in use, frame time (latest, average and worst over the
  last two seconds), frames drawn in the last second, the number of thumbnails waiting, and the time
  the last thumbnail took to decode and to hand over to the renderer. (The copy to the graphics card happens
  inside the renderer afterwards, where it can't be timed for one picture.)
- When off, nothing is measured beyond what's already there. The decode and upload times are taken
  only while it's on (a shared flag read by the preview threads in `src/preview.rs`).
- While on, it doesn't force redraws: frame figures describe frames that would have been drawn anyway.

### Checks

- A self-check that the renderer choice honours `WAYPOINT_RENDERER=gl`, and that the fallback decision
  (retry only when the app was never created) is right, tested on the decision function rather than
  on a real window.
- By hand, on each system: start normally, start with `WAYPOINT_RENDERER=gl`, Glass style on a Mac,
  screenshot mode.
- Before and after figures recorded in the pull request: download size, time to first frame, memory
  at idle with one folder open, and frame time scrolling a folder of several thousand pictures.

## Left to the builder

- How the "app was never created" case is detected (a flag set in the creation closure is the obvious
  way).
- Which wgpu backends to allow on each system, and whether to trim wgpu's features to keep the size down.
- Where the overlay's figures are kept and how the panel is laid out.
- Wording of the Drawing line.
