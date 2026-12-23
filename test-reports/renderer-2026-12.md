# The move to wgpu: what it cost, and what's still to try

Measured on 23 December 2026 on an Apple M1 Pro, macOS 27.3, release builds unless it says otherwise.
"Before" is `main` at 516e82f; "after" is the `renderer-move` branch. The branch can be run on either
renderer, so it's shown both ways.

| | Before (OpenGL) | After, wgpu (Metal) | After, OpenGL (`WAYPOINT_RENDERER=gl`) |
|---|---|---|---|
| Size of the app file, this Mac's processor only | 16,345,376 bytes | 20,826,304 bytes (+4.5 MB, +27%) | same file |
| Launch to first frame, five starts | 442, 565, 620, 639, 700 ms | 443, 533, 559, 571, 613 ms | 280, 444, 543, 586, 676 ms |
| Memory after 30 seconds idle, one folder open (`top`) | 61 MB | 26 MB | 61 MB |
| The same, resident size (`ps`) | 85.6 MB | 75.1 MB | 85.9 MB |
| Processor use at idle | 0.0% | 0.1% | 0.1% |

What these say:

- **Size** grew by 4.5 MB, as expected from carrying both renderers. Nothing has been trimmed from wgpu yet.
- **Start** is no slower. The starts vary more from one to the next than the builds differ.
- **Memory** at idle is lower on wgpu by `top`'s count. Graphics memory is counted differently for Metal and
  OpenGL, so the two figures aren't measuring quite the same thing.
- A whole picture run (`--screenshot`, about 123 frames, then closing) took about 3.5 seconds on wgpu against
  about 2.9 on OpenGL. Since launch to first frame is the same, the difference is in how frames are paced or in
  closing, and it hasn't been tracked down.

## Frame time

From the Show timings panel, in the large icon view of a folder of 2,000 JPEGs (640 × 480), on a development
build, while the thumbnails came in:

| | wgpu (Metal) | OpenGL |
|---|---|---|
| Frame, average | 1.2 ms | 1.2 ms |
| Frame, worst | 7.1 ms | 7.8 ms |
| Last thumbnail decoded in | 7.3 ms | 6.7 ms |

This is the time Waypoint spends building a frame, as the window library reports it. It doesn't include the
graphics card's own work or the wait for the screen, and it was taken while the view stood still: **scrolling
by hand through the folder wasn't measured**, because nothing here can scroll a release build without a person.

## Looks the same

Pictures of the same window taken on each renderer (the large icon view with thumbnails, the Phosphor icons and
a picture open in the inspector) differ by at most 3 in 255 in any colour of any pixel.

## The fallback

Forcing wgpu to find no graphics system (`WGPU_BACKEND=dx12` on a Mac) printed the reason and opened the window
on OpenGL in the same process, and a picture run that way ended normally.

## Not tried yet

Try these before a release:

- **The Glass style by eye on a Mac.** The window and its Metal layer are both see-through and the system's blur
  went in first time, but taking a picture of the screen isn't allowed here, so nobody has looked at it.
- **A real window on Windows and on Linux** with wgpu (DirectX 12 and Vulkan), and Wayland.
- **The fallback on a machine with no modern graphics driver** (an old PC, a virtual machine). The second start
  in one process is known to work only on a Mac.
- **PDF pages and the Ledger style's lifted tiles** on wgpu; they go through the same drawing calls as everything
  that was compared, but weren't pictured.
- **The builds and self-checks on GitHub** for Windows, macOS and Linux: the branch hasn't been pushed.
