# Ideas for what's next

Everything here is chosen to keep Waypoint fast: nothing runs unless it's asked for, or it runs on a
background thread and only touches what's on screen. Roughly in the order they'd be most useful.

## Quick to add

- **Finder tags and colours (Mac):** show and set tags, and sort or filter by them. Read only for rows on screen.
- **Folder colours:** a colour per folder, stored in settings, so nothing extra is read from disk.
- **Open recent from the Dock (Mac):** recent folders in the Dock menu.

## Done lately

- Safe copies with no half-copied files left behind, pause and resume, retry, and a Transfers window.
- Comparing folders by contents, and Compare and sync with a preview, one-way or both ways, and conflicts.
- Checksums (SHA-256), a duplicate finder, and a map of what's using space.
- Putting things back from the Mac Trash directly.
- GitHub branches.
- Self-checks and builds on Windows, macOS and Linux for every change.
- Links can't cause loops or double counting; sync checks every change against its comparison; finished copies never
  replace anything; unfinished copies can be cleaned up; duplicates report only what really went.
- Browsing, previewing and extracting ZIP and TAR archives, and making ZIPs everywhere.
- Sync catches same-size, same-time edits; extraction refuses bombs, crowds and too-big archives; a full disk or a
  vanished drive ends a job at once, leaving the rest to retry.
- An optional search index of chosen folders and drives: names (and, if asked, the words in small text files) kept
  compactly in memory and saved compressed, built gently in the background, kept up to date by a folder watcher and
  by re-reading only changed folders at start, with filters for type, ending, size, date, folder and contents, five
  orders, and drives that are away keeping their items. A million names search in well under a tenth of a second.
- An operation history inside Transfers, kept between runs: search and filters, retry of what's still there, undo
  that refuses if anything changed since or something new is in the way, and jobs cut off by a crash shown as
  interrupted with what looks done and a link to clean up unfinished copies.
- Pinned tabs, saved searches, smart collections that follow the index, and workspaces that keep each tab's view;
  select by pattern, copy a path as text, a link or Markdown, and sort by extension.
- Organizing files by rules: name, extension, kind, size, date and folder conditions, move, copy or rename with
  templates such as `{year}/{month}` or `{kind}`, ready-made rules, a preview showing every file's destination, taken
  names and rules that overlap, and Apply sending ordinary jobs to Transfers, where they can be undone.
- Searching the words inside Word, Excel, PowerPoint and OpenDocument files, and sorting index results by a clicked
  column. A retried delete keeps how each item looked before the job began and what the disk calls it, so nothing
  changed or replaced since is ever deleted; a turned-off index never saves again.
- Richer previews in the inspector: coloured code in twenty languages with find, JSON trees with copying and exact
  error places, sortable CSV and TSV tables, PDFs page by page, sound with tags, cover art and playback, and video
  frames and details. Every reader is bounded and tested against damaged and cut-off files.
- A reliability pass (checked by three independent reviews and run on Linux as well as Windows):
  - Copies, moves, syncs, undos and extractions that fail or are stopped remove only what they made.
  - Renames that change only letter case, and batch renames, never replace another file.
  - Read-only files move between drives.
  - Undo and sync copies are flushed to disk before anything is removed.
  - Never-replace renames are done by the system on Linux and Macs.
  - Crash recovery checks a copy against its original.
  - Linux's reused file numbers can't fool a retried delete.
  - Pipes and devices are refused instead of hanging a copy.
  - A failed job or reader is reported instead of leaving things waiting for ever.
  - Archives: old TAR dates, duplicate and case-clashing names, Stop inside big files, and names such as "C:".
  - The search index reads every folder on its full checks, so files edited while it wasn't watching are caught,
    and it remakes lost watches.
  - Sync treats names differing only in case as conflicts.
  - Speed: big folders sort, filter and group faster, with no per-frame work for big selections or the pattern
    dialog. Picture memory is budgeted, and pictures decode on more threads.
- Remote storage (SFTP, FTP/FTPS, WebDAV, S3) browsed like folders and copied through Transfers, a richer Transfers
  window with checked copies, taken-name choices, a speed limit and queue order, and Remove apps. Also: binning on a
  drive without a Recycle Bin is asked as a permanent delete; several Waypoints don't take each other's copies in
  progress for leftovers; a queued delete leaves alone what changed after it was asked; Windows paths longer than 260
  characters copy and move; folders reached through a link (a Mac's /tmp and /var) follow changes.
- Drawing through the systems' modern graphics (Metal, DirectX 12, Vulkan), with OpenGL as the fallback where they
  can't start, and a Show timings panel for frame and thumbnail times. Not yet tried by hand: a Windows or Linux
  window, Wayland, a machine with no modern graphics driver, and the Glass style's look by eye on a Mac.
- Pictures: faster thumbnails, kept between runs under a size limit with Trim now and Remove all; HEIC, AVIF, TIFF
  and RAW read by the system on a Mac and Windows; sharp zoom; animated GIF and WebP; and batch resize several at a
  time. Figures are in `test-reports/pictures-2026-12.md`. Not yet tried: real camera photos, any RAW file, Windows
  (checked by the compiler only, never built into an app or run), Linux (not compiled on this branch), Show in
  Finder, zooming and dragging by hand, pausing an animation with a real click, an animation when another app takes
  over, a zoomed GIF on screen, and pausing a resize or filling the disk during one.

## Worth some thought

- **Previews, what's left:** sound plays inside Waypoint only on Windows and Macs (Linux opens the system's
  player), there's no seeking on a Mac, and video always opens in the system's player: playing it in the window
  would need a decoder library, and the ones that exist compile C code. A pure-Rust sound library (rodio) was
  considered and left out, because its Linux sound backend builds against the system's C sound library and it brings
  a large set of decoders. Only the first page of a PDF shows on a Mac, as PDFKit isn't linked. Video details come
  from Waypoint's own reading for MP4 and MOV, and from the system for everything else, so on Linux an MKV or AVI
  shows no length. Colours come from a small tokenizer per language, not a full parser, so unusual code (heredocs,
  nested template strings, Markdown emphasis) can be coloured slightly wrong; HTML's scripts and styles stay plain.
  Find works in text and JSON trees, not tables (the filter box does that). Playback in the window hasn't been heard
  on this build machine, which has no sound output; Windows's error is shown when that's so.
- **Operation history, what's left:** Ctrl/Cmd+Z only reaches this run's jobs (older ones are undone from Transfers);
  there's no redo; deleting for good and emptying the trash can't be undone, and restoring from the trash isn't kept
  for retrying after a restart; an interrupted duplicate, link, resize or extraction can't tell how far it got, so it's
  offered again whole; an interrupted copy counts an item as done only if what's in the destination matches it by size and item count,
  so a copy cut off on its way to "name - Copy" (because the name was taken) is offered again unless what already
  had the name matches the original; a permanent delete takes its
  notes of how each item looked when it starts, not when it was asked for, so one queued behind a long job deletes
  what's there by then (retries are checked against the first notes);
  undo after a copy of more than 200 files checks the rest by size and time only, and jobs of more than 20,000 items
  are listed without what's needed to retry or undo them after a restart; a second Waypoint window lists its own jobs
  only until it closes.
- **Search index, what's left:** words inside PDFs (plain text, code and office documents are read; a PDF's text
  needs its fonts' character maps to come out right, which is more than a small reader can promise);
  low priority on Mac and Linux (only Windows lowers the thread's priority, elsewhere it's paced with short rests);
  a full check at start and when a drive comes back reads every folder (after the watcher loses track,
  only folders whose date changed are read, as that can happen often), which on a
  big Mac or Linux tree costs one look per file in the background; a folder renamed or moved is read again rather than moved inside the index; when more than 20,000 match,
  a clicked column sorts the ones kept, which the index picks by the nearest order it has (name, newest or biggest;
  for smallest-first and other columns, the best matches are sorted); on Linux, very large trees can run out of the
  system's folder watches, in which case changes are picked up at the next start.

- **7z archives:** need a 7z library, which would add weight, so they're left out for now.
- **Making TAR archives:** only ZIPs are made at the moment.
- **Remote storage, what's left:** an internal place inside Waypoint rather than a system mount (drives in Finder or
  Explorer would need FUSE, macFUSE or WinFsp, large platform-specific additions); no previews, thumbnails, folder
  sizes or search index on servers, and opening a file fetches a copy that isn't sent back by itself; SFTP opens a
  connection per step, so folders of many small files go slowly, and its uploads show progress only when each file is
  done; copies between two servers go through a temporary local copy; S3 uploads are limited to 5 GB (multipart isn't
  done) and S3 "renames" are copies then deletes; SFTP renames by making a second name and removing the first, which
  the server refuses if the name is taken, but FTP can only check just before renaming, so a name taken at that
  moment could be replaced on some servers; a move within one server is a rename there, but between servers it's a
  copy and then a delete; the speed limit doesn't apply to servers; FTPS
  hasn't been tried against a real FTPS server here (the test server has no TLS); passwords are kept only until
  Waypoint closes on Linux; there's no browsing of the network for servers, and no OAuth providers (Google Drive,
  Dropbox, OneDrive).
- **Transfers, still to do:** one job runs at a time (running several at once on one disk is usually slower, and
  keeps the order easy to follow); folders are never merged when a name is taken (they're kept both); the
  taken-name choice is a setting rather than asked per item; a job's checked-copies and speed choices come from the
  settings when it runs, so a retry uses today's. Checking a copy reads it back through the system's cache, so it catches
  a copy that went wrong but not a disk that fails later. A drive made with `subst` reports a Recycle Bin it may not
  have.
- **Remove apps, what's left:** Windows names with letters outside the system's code page may show garbled, as they
  come through `reg`; apps installed by Linux packages are only pointed to the package manager; what removed apps
  left behind is only looked for on a Mac; nothing looks inside the registry or in Windows' Start menu for leftovers.
- **Transfers, what's left:** a move to another drive flushes each file to the disk before its original goes,
  which makes moving thousands of small files about three times slower than a plain copy; batching the flushes would
  need the copy to give each file its final name before it's known to be on the disk, so safety was kept. Trash on a
  network share or a drive with no Recycle Bin may delete for good, as Windows decides. Two Waypoint windows don't
  know each other's unfinished copies, so one's clean-up could list the other's work in progress.
- **Known gaps in testing:** a full disk and a network drive dropping out mid-copy can't be made to happen in the
  self-checks; both go through the same error path that's tested (an unreadable file, a destination that isn't a
  folder), but haven't been seen for real. On Windows, hard links in the space map and folder sizes are counted once
  per name, since telling them apart would mean opening every file. The self-checks run on Windows and on Linux (in a container);
  Macs are covered by the linter and the builds in GitHub Actions, and by hand with the Mac test bundle.
- **Organizing, what's left:** rules only run when asked, never by watching a folder; dates come from the file's
  own times, not from picture details (EXIF) or a name; the folders a run makes stay if its moves are undone; a
  file that appears where a planned name was, between the preview and Apply, still gets a copy name rather than
  the one shown; a run looks at up to 50,000 files.
- **File details:** show and edit picture details (EXIF), dates and permissions.
- **Workspaces and searches, what's left:** a workspace keeps panels, tabs, pins and views, not settings such as the
  colour scheme or the sidebar's sections, nor a tab's back and forward history, filter or hidden types; dragging a
  tab within its panel isn't possible yet (Move tab left and right are, and stay among pinned or unpinned tabs);
  a saved search remembers its folder by path, so it says so once that folder has moved; collections only exist
  for the index, and search again two seconds after the index settles, not as each file arrives.
- **Custom commands:** run a chosen program or script on the selection, with output in the transfer list.
- **Batch rename presets:** save patterns and reuse them, with find and replace.
- **Live folder sizes in the status bar:** the selection's total, updating as folder sizes arrive.

## Bigger

- **Sending between Waypoints:** secure transfers between two copies of Waypoint on the local network, paired with a
  code shown on both screens.
- **Browse the network:** list computers on the network, not only shares you type in.
- **More of GitHub:** commits, pull requests, and thumbnails of pictures in a repository. It's read only for now.
- **Trash on other Mac drives:** put back from a USB drive's own trash as well as the home one.
- **Pictures for every kind of file:** the inspector already asks the system's thumbnails for videos; the list's
  icon views could do the same for videos and documents.
- **Plugins:** let people add commands to the menu and the command list.
- **Drag files out to other apps:** needs the system's own drag support, which the window library doesn't offer yet.
- **Real window translucency (Mac):** the sidebar showing the desktop through it, as Finder's does.
