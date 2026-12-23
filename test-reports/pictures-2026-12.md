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
