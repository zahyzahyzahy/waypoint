# Picture pipeline: design

Project 2 of six. Project 1 (the renderer move and the Show timings overlay) is merged.

## Intent

A folder of thousands of camera photos should feel instant: thumbnails appear quickly the first time
and at once every time after, the formats cameras and phones actually produce can be seen, zooming in
shows the picture's real detail, and animated pictures move.

## How it works today

- Every thumbnail decodes the whole file with the `image` crate and then shrinks it to 192 pixels
  (`preview::load_image`). A 24-megapixel photo is decoded in full for each thumbnail.
- Nothing is kept between runs. Textures live in memory under a budget (`TEXTURE_BYTES`).
- The inspector loads a copy no larger than 1,400 pixels (`PREVIEW_SIZE`) and zooming enlarges that
  copy, so anything past 1,400 pixels is blurry.
- `fsops::kind_of` calls `heic` and `tif`/`tiff` pictures, but nothing can decode them. AVIF and camera
  RAW are not recognised.
- GIF and WebP show their first frame only.
- Batch resize (`resize.rs`) decodes, scales with Lanczos3 and saves one picture at a time, for JPEG,
  PNG, WebP and the other formats `format_of` lists.
- Videos on a Mac are pictured by running `qlmanage` per file; on Windows by the shell's thumbnail
  store. PDFs and SVGs have their own paths.

## Goals

1. **Faster first thumbnails.** Decode straight to a small size and use the thumbnail a camera embeds,
   through the system's decoders: ImageIO on a Mac, the Windows Imaging Component on Windows.
2. **Instant thumbnails afterwards.** Keep them on disk between runs, in a place the user is shown and
   can trim, cap, empty or switch off.
3. **More formats.** HEIC/HEIF, AVIF, TIFF and camera RAW get thumbnails and previews wherever the
   system can decode them.
4. **Sharp zoom.** Zooming the inspector past the preview's pixels loads the picture at full size.
5. **Animated pictures.** GIF and animated WebP play in the inspector, and on hover in the icon views.
6. **Quicker batch resize** that also accepts the new formats as input.
7. **Numbers.** Measure before and after with the Show timings overlay and report them.

## Non-goals

- Scaling thumbnails or resizing on the graphics card. Measured structure says decoding and saving
  dominate; the shrink is the small part. The graphics card's part here is hardware decoding inside the
  system decoders and holding full-size pictures for zoom.
- New formats on Linux. Linux has no system decoder to use and Waypoint does not bundle C libraries.
  Linux gets the thumbnail store, sharp zoom and animation, with today's formats.
- Tiled viewing of pictures larger than the graphics card's largest texture. They are shown at that
  limit.
- Thumbnails in the icon views for videos or for new kinds of document (PDFs keep theirs), video playback, gallery view, compare, similar
  pictures, EXIF editing. Those are other projects.
- Writing HEIC, AVIF or RAW.

## Anti-goals

- A thumbnail that shows a stale or wrong picture, or one turned the wrong way.
- The store growing past its limit, or anything written to it while it is switched off.
- A picture anywhere on disk that the user was not told about.
- Any thumbnail or preview that worked before this project and no longer does.
- The window stalling while pictures decode, are stored or are trimmed.

## Constraints

- No dependency that compiles C code. System frameworks reached through `objc2-*` and `windows` are fine.
- Windows, macOS and Linux all build and pass `cargo test --release` and
  `cargo clippy --all-targets --release` with no warnings.
- Today's decoder stays as the fallback on every system: if the system decoder is missing, refuses a
  file or fails, the `image` crate path runs as it does now.
- Existing limits stay: files over `MAX_IMAGE_FILE` are not decoded, decodes are bounded in memory, and
  thumbnails follow `thumbnails_allowed` (never GitHub; network drives only when that setting is on).
- All decoding, storing and trimming happens off the window's thread.
- Plain words in everything the user reads, as elsewhere in Waypoint.

## Approaches

1. **The system's decoders, inside Waypoint (chosen).** One path gives small decodes for thumbnails,
   full-size decodes for zoom and resize, embedded camera thumbnails, and HEIC, AVIF and RAW. Costs
   separate Mac and Windows code, and Linux gains no formats.
2. **Ask the system's thumbnail service for everything.** Least code and it pictures documents and
   videos too, but it only makes thumbnails, so zoom and resize would need a second path, and on a Mac
   it is slow per file today.
3. **Our own decoders on all three systems.** Identical everywhere, but no HEIC and weak RAW without
   bundled C libraries, and no hardware decoding.

Chosen by the user: approach 1.

## Design

### Decoding

One function, used by thumbnails, previews, zoom and resize:

    decode(path, longest_side: Option<u32>) -> Option<Picture>   // RGBA, upright, sRGB

- `longest_side: Some(n)` asks for a picture at least `n` pixels on its longest side, or the picture's
  own size if it is smaller. The result is then shrunk to exactly fit `n` as today. `None` asks for
  the full picture.
- The result is always upright (the file's orientation applied). Where the system decoder ran it is
  also converted to sRGB, so wide-gamut phone photos keep their colours. The `image` crate path does
  no colour conversion, as today; adding that is not part of this project.
- `decode` also reports the picture's real pixel size. The inspector's details take their dimensions
  from it when the `image` crate cannot read them (HEIC, AVIF, RAW), so "actual size" and sharp zoom
  work for those formats.
- An embedded thumbnail is used only when it is at least the size asked for; otherwise the decoder
  decodes at reduced size from the picture itself.
- Mac: ImageIO (`CGImageSource`, thumbnail creation with the transform applied). Windows: the Windows
  Imaging Component, with COM started on each worker thread. Linux: the `image` crate.
- On any failure the `image` crate path is tried, so nothing that works today stops working.
- Videos, PDFs, SVGs, sound artwork and system icons keep their present paths.

### Formats

`fsops::kind_of` additionally treats as pictures: `heif`, `avif`, and the RAW endings `dng`, `cr2`,
`cr3`, `nef`, `arw`, `raf`, `orf`, `rw2`, `pef`, `srw`. Where the system cannot decode one (Linux; a
Windows machine without Microsoft's HEIF or RAW extensions) the file keeps its plain icon.

The inspector today shows "Loading…" for ever when a picture can't be decoded (it does so for `.heic`
and `.tif` now). That is fixed here: once decoding has failed it says "This picture can't be shown
here", using the loader's existing `image_failed`.

### The thumbnail store

- **Where:** `dirs::cache_dir()/Waypoint/thumbnails`: `~/Library/Caches/Waypoint/thumbnails` on a Mac,
  `%LOCALAPPDATA%\Waypoint\thumbnails` on Windows, `~/.cache/Waypoint/thumbnails` on Linux.
- **What:** only list thumbnails (the 192-pixel size). Inspector previews and full-size pictures are
  never written. Pictures, PDFs' first pages and SVGs are stored; system icons are not.
- **Key:** the file's full path, size and modified time, hashed. A changed file gets a new key, so a
  stale thumbnail is never shown. File names in the store are hashes, not the pictures' names.
- **Index:** one file in the same folder records, per thumbnail, the original path, its size on disk
  and when it was last used. It exists so the store can be trimmed and measured. "Remove all" deletes
  it with everything else.
- **Limit:** 500 MB by default, a setting. When a write would pass it, the thumbnails unused for
  longest are removed first, in the background.
- **Reading:** a thumbnail found in the store is loaded instead of decoding the file. A damaged or
  unreadable one is deleted and made again.
- **Rules:** nothing is stored for a file where `thumbnails_allowed` is false, nothing is stored for a
  picture inside an archive (it would outlive the archive's temporary copy), and nothing is read or
  written while the store is switched off.
- **Several Waypoints at once** share the store without corrupting it: writes are whole-file and
  atomic, and a lost race costs only a repeated decode.

> **Amended 2026-12-24, to what was built:** switching thumbnails off in one window stops them being written in every
> open window within seconds. The window that switches them off leaves an empty marker file, `switched-off`, in the
> folder; the others look for it every few seconds while they keep thumbnails, and before saving the index. Whatever
> one kept before it noticed is removed when it does. Switching them on again removes the marker; a window that had
> stopped stays stopped until its own switch is turned off and on, or it's restarted.

### Settings › Files, under Thumbnails

Waypoint has no Thumbnails page; the existing Thumbnails choice is on the Files page. Added beneath it:

- **Keep thumbnails between runs** (switch, on by default). Turning it off empties the store.
- **Where they're kept:** the folder's full path, selectable, with a "Show in Finder" / "Show in
  Explorer" / "Show in Files" button.
- **Size now:** for example "212 MB in 18,430 thumbnails", refreshed when the page opens.
- **Limit:** a size the user can change.
- **Trim now:** removes thumbnails whose file is gone or has changed. A file on a drive that is not
  connected is left alone, since the file may still be there.
- **Remove all:** empties the store at once, and says how much was freed.

The first time Waypoint stores a thumbnail it says so once, in its usual message line: that thumbnails
are now kept between runs, and that Settings › Files shows where and can remove them.

### Sharp zoom

- The inspector shows the 1,400-pixel preview as today.
- When the zoom would show more pixels than the preview has, the full picture is decoded in the
  background and swapped in when ready; the preview stays visible meanwhile, so nothing flickers.
- The full picture is limited to the renderer's largest texture side and to 8,192 pixels, whichever is
  smaller. A larger picture is decoded to that limit.
- One full-size picture is held at a time and it is dropped when the selection changes or the
  inspector closes. It has its own allowance (up to 256 MB, one picture) outside `TEXTURE_BYTES`, so
  zooming in never throws away the thumbnails on screen.

### Animated pictures

- In the inspector a GIF or animated WebP plays, looping as the file says. A click pauses and resumes.
- In the icon views it plays while the pointer is over it and shows its first frame otherwise.
- Frames are decoded in the background by the `image` crate. Decoded frames are capped at 64 MB per
  picture; a longer one plays what fits, then loops.
- Waypoint repaints for animation only while one is visibly playing and the window has focus. An idle
  window still costs nothing.
- A setting, "Play animated pictures", on by default, turns both off.

> **Amended 2026-12-24, to what was built:**
> - A long animation has its frames made smaller so that the whole of it fits in 64 MB, though not below 240 pixels
>   on the longest side, and at most 600 frames are kept. It's cut short only past that.
> - The file's loop count is honoured. An animation that has finished holds its last frame, and a click plays it
>   again.
> - An animation whose canvas takes more than 32 MB (about 8.4 million pixels) shows as a still.

### Batch resize

- Formats resize can already read are read exactly as today, so their results do not change (bit
  depth, greyscale and colours stay as they are).
- HEIC, AVIF, TIFF and RAW are read through `decode` where the system can read them, and saved as
  JPEG, since Waypoint cannot write them.
- Several pictures are resized at once: one fewer than the processor's cores, at most four. Progress
  still counts pictures, Stop still stops, and the made files are recorded for undo exactly as now.
- Scaling stays Lanczos3 on the processor.

> **Amended 2026-12-24, to what was built:**
> - At most 4 pictures are resized at once, and at most 100,000,000 pixels are in flight together. A picture larger
>   than that is resized on its own.
> - See-through HEIC, AVIF, TIFF and RAW pictures, which are saved as JPEG, are laid on white.

### Measuring

The Show timings overlay keeps only the last decode, so the first task adds the timing these figures
need: totals for a folder (time until every visible thumbnail is shown, decodes done and their summed
time), time from zooming in to a sharp picture, and a resize job's duration. They are recorded only
while the overlay is on. The baseline is then taken on a build with that timing and nothing else
changed, and again at the end, on a folder of real camera photos (see Open question):

- time until every visible thumbnail is shown, first visit and second visit
- decode time per thumbnail
- time to a sharp picture after zooming in
- time to resize 100 pictures

The figures go in `test-reports/`, with anything not tried listed plainly.

## Open question

- Which folder of real camera photos to measure on. Generated pictures carry no embedded camera
  thumbnail, so they would understate the gain. Waypoint only reads the folder.

## Left to the builder

- The stored thumbnails' file format and the index's format.
- How the store's work is split across threads.
- The exact ImageIO and WIC calls, and which `objc2-*` crates and `windows` features to add.
- Texture filtering when a full-size picture is shown smaller than its pixels.
- Module layout. `preview.rs` is already 820 lines; new work should go in new files.

## Known risks

- A system decoder runs inside Waypoint, so a crash in one would close the window. Finder and Explorer
  carry the same risk with the same decoders; size limits stay in place.
- Windows and Linux cannot be tried by hand from the Mac this is built on. CI builds and self-checks
  them; HEIC and RAW on Windows depend on Microsoft's extensions and are untried.
- macOS may empty `~/Library/Caches` when disk space is short. That costs only repeated decoding.
