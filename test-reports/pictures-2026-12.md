# The picture pipeline: before and after

Measured on 23 December 2026 on an Apple M1 Pro (10 cores, 32 GB), macOS 27.3.

## What was measured

- **Pictures:** 1,000 generated JPEGs of 6000 × 4000, 4.7 to 7.3 MB each (6.0 MB on average), and 50 of
  them converted to HEIC with `sips -s format heic`. They are generated, not photographs, and carry **no
  embedded camera thumbnail**, so what there is to gain on real camera photos is understated.
- **Build:** release, with `--config 'profile.release.package.waypoint.debug-assertions=true'` so that the
  development script can drive the window. Only Waypoint's own crate is affected; the picture libraries and
  the renderer are built as shipped.
- **How:** picture runs (`--screenshot`) with a fresh `HOME`, Show timings on, and `WAYPOINT_SCRIPT` steps.
  `settle` waits until nothing is loading and `record:` prints the overlay's lines. A folder is timed from
  when it is listed to the last thumbnail so far.
- **Disk:** the files had just been written, so they were probably still in the system's file cache. A first
  visit from a cold disk would be slower.
- **Thumbnails counted:** only those the view asks for, which is what is on screen and just past it. A whole
  folder of 1,000 was not scrolled through.

The script for the folder figures, started in an empty folder inside the pictures' folder:

    ShowTimings,ViewLarge,settle,Up,settle,record:first visit,Back,settle,Forward,settle,record:second visit

The larger view adds `zoom:1` after `ShowTimings`, which fits about four times as much in the window.

## Before

Large icons, three runs each, with Waypoint restarted between runs:

| | Normal size | Larger view (`zoom:1`) |
|---|---|---|
| Thumbnails | 29 | 116 |
| First visit | 1.08 s, 0.95 s, 0.95 s | 3.51 s, 3.48 s, 3.46 s |
| Decoding, summed over threads | 6.0 s, 5.2 s, 5.3 s | 20.4 s, 20.2 s, 20.2 s |
| Kept between runs | 0 | 0 |
| Second visit, same run | nothing read again (`Folder: –`) | nothing read again (`Folder: –`) |
| After a restart | the same as a first visit (runs 2 and 3) | the same as a first visit (runs 2 and 3) |

- **Second visit:** the thumbnails were still in memory, so none was made again and there is no time to give.
  Past about 400 pictures the oldest are let go and would be made again; that wasn't measured.
- **HEIC:** no thumbnails at all, only the HEIC type icon (`Folder: –`).
- **Zoom:** at 400% the picture is badly blurred, because the preview is at most 1,400 pixels a side and is
  stretched from that. There is no figure for a sharp picture yet (`Sharp picture: –`).
- **Resize:** 100 pictures to Small (854 × 480): `Resize: 100 pictures in 39.5 s`, then 39.2 s and 39.3 s.

## After

Measured on 24 December 2026 at commit `b0f4c87`, on the same machine, with the same build flags, script, pictures
and folders as "Before", one new scratch `HOME` for each first visit.

One thing differed: the screen. On 23 December it drew at two pixels to a point; on the 24th the machine was on a
4K monitor at one to one, where `zoom:1` changes nothing. The larger view therefore used `zoom:0.5`, which gives the
same layout and the same 116 thumbnails. To see that the two days compare, the old build (`892d1ff`, the baseline)
was run once more for each size on the 24th: 29 thumbnails in 0.83 s and 116 in 2.98 s, a little quicker than on
the 23rd. Those same-day figures are the fair "before", and the table leads with them.

These figures were taken at `b0f4c87`, before the fixes that followed the final review; the fixes don't change how a
thumbnail is read or resized on a Mac, except that thumbnails that came from the kept ones are no longer counted in
the "decoding" figure, so any decoding total after a restart would have been overstated (none is given below: the
decoding figures are all for first visits).

Load: other work was running on the machine while these figures were taken (a review of the whole branch ran at
the same time, and another session had been running Waypoint picture runs around the start), so all of them were
taken under load. The 1-minute load average before each run was between 4.8 and 7.0 (`uptime`); it was read only
before each run, not during it. The 15-minute average was higher, up to about 32.

### Folders of JPEGs, large icons

| | Normal size, before | Normal size, after | Larger view, before | Larger view, after |
|---|---|---|---|---|
| Thumbnails | 29 | 29 | 116 | 116 |
| First visit (before: old build on the 24th, one run each; after: three runs) | 0.83 s | 0.30, 0.28, 0.33 s | 2.98 s | 1.41, 1.13, 1.03 s |
| Before as measured on the 23rd (a different day and screen setting), three runs | 1.08, 0.95, 0.95 s | | 3.51, 3.48, 3.46 s | |
| Decoding, summed over threads (same runs as the first row) | 4.4 s | 1.5, 1.4, 1.5 s | 17.3 s | 8.1, 6.1, 5.7 s |
| Decoding on the 23rd | 6.0, 5.2, 5.3 s | | 20.4, 20.2, 20.2 s | |
| Second visit, same run | nothing read again | nothing read again | nothing read again | nothing read again |
| After a restart | as a first visit | 0.09, 0.07, 0.07 s, all 29 kept | as a first visit | 0.10, 0.09, 0.05 s, all 116 kept |

"After a restart" is a second start of Waypoint with the same `HOME`. The pictures themselves were still likely in
the system's file cache.

### HEIC (50 pictures)

Before there were no thumbnails. After: all 50 shown. Normal size, 29 thumbnails in 1.77 s (decoding 10.1 s summed);
larger view, 50 in 2.83 s (16.2 s summed); after a restart, 50 in 0.09 s, all kept. One run each. HEIC takes much
longer to make than JPEG the first time.

### Zoom at 400%

`Sharp picture:` 143 ms, 132 ms, 162 ms (three runs, one 6000 × 4000 JPEG). The picture is sharp: its grain and
hard edges show, where the old build, run the same day, showed a smear and gave no figure.

**Memory cost of the sharp picture** (`/usr/bin/time -l`, the whole app): peak memory footprint **450, 450 and
463 MB**, against **162 MB** for the old build; largest resident size 491, 490 and 495 MB against 186 MB. Zooming in
this far took nearly three times the memory. The old-build figure is a single run.

### Resizing 100 pictures to Small

Old and new builds run alternately, each on a freshly copied folder; 100 copies made every time.

| Run | Before (`892d1ff`) | load | After (`b0f4c87`) | load |
|---|---|---|---|---|
| 1 | 31.2 s | 4.8 | 19.7 s | 5.5 |
| 2 | 43.8 s | 5.3 | 18.5 s | 5.5 |
| 3 | 48.2 s | 7.0 (see below) | 18.6 s | 5.3 |

- The measuring waited before a run while the 1-minute load was above 6, up to five half-minute waits. Before the
  old build's third run it was still above 6 after them, so it was measured anyway, at 7.0.
- Pair by pair the new build was about 1.6 to 2.6 times as fast (1.6, 2.4 and 2.6). Against the steadier old-build
  figure from the 23rd (39.3 s; its runs were 39.2 to 39.5 s) it is about 2.1 times.
- The old build does one picture at a time, and its times on the 24th varied widely, from 31.2 to 48.2 s. Other work
  on the machine is the likely cause; that wasn't shown.
- **Memory** (`/usr/bin/time -l`, the whole app): peak memory footprint before 225, 211, 223 MB, after 623, 617,
  619 MB; largest resident size before 254, 248, 253 MB, after 653, 647, 657 MB. Four at once costs about 400 MB more.
- **Processor time** went up: 32 to 50 s of user time before, 68 to 72 s after, for the shorter wait.

### What the kept thumbnails take

The view was stepped down through all of `photos` (moving the highlight 100 at a time, eleven times): 1,000
thumbnails were kept, 15,645,129 bytes in all (about 16 KB each), with a 202 KB index; 17.4 MB on disk. The limit is
500 MB unless changed. No time was taken for this run. Real photographs may come out at a different size.

## Not tried

- **Real camera photographs.** The generated pictures have no embedded camera thumbnail, so the gain on real photos
  is understated. No **RAW** file was ever tried.
- **Windows:** the system decoder (WIC) has only been type-checked, never linked or run; nor have its HEIC and RAW
  extensions, or where the thumbnails are kept there. To try there:
  - **Portrait HEIC and AVIF:** that they come out the right way up, and with their real width and height. They would
    probably have been turned twice; the fix for that is unverified.
  - **RAW on a PC without Microsoft's Raw extension:** that it keeps its plain icon and says it can't be shown.
  - **A very large PNG:** how much memory making it smaller through Windows' own scaler takes.
  - **Known gap:** thumbnails for RAW and HEIC are made by reading the whole picture (the camera's small embedded
    picture isn't used yet), so they are slower there.
- **Linux:** not compiled on this branch; CI will.
- A **network drive**, and **Trim now with a drive unplugged**.
- **Show in Finder** was never clicked.
- Zoom and pan by hand; a real click and drag on an animation; real focus loss; a zoomed GIF on screen.
- **Pause** during a resize, and a **full disk** during a resize.
- A first visit from a cold disk, and the time for a whole folder of 1,000.

