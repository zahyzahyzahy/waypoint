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
  offered again whole; an interrupted copy counts an item as done if something of that name is in the destination;
  undo after a copy of more than 200 files checks the rest by size and time only, and jobs of more than 20,000 items
  are listed without what's needed to retry or undo them after a restart; a second Waypoint window lists its own jobs
  only until it closes.
- **Search index, what's left:** words inside PDFs (plain text, code and office documents are read; a PDF's text
  needs its fonts' character maps to come out right, which is more than a small reader can promise);
  low priority on Mac and Linux (only Windows lowers the thread's priority, elsewhere it's paced with short rests);
  at start, a file edited in place in a folder whose own date didn't change is only caught once the watcher sees it
  again; a folder renamed or moved is read again rather than moved inside the index; when more than 20,000 match,
  a clicked column sorts the ones kept, which the index picks by the nearest order it has (name, newest or biggest;
  for smallest-first and other columns, the best matches are sorted); on Linux, very large trees can run out of the
  system's folder watches, in which case changes are picked up at the next start.

- **7z archives:** need a 7z library, which would add weight, so they're left out for now.
- **Making TAR archives:** only ZIPs are made at the moment.
- **Known gaps in testing:** a full disk and a network drive dropping out mid-copy can't be made to happen in the
  self-checks; both go through the same error path that's tested (an unreadable file, a destination that isn't a
  folder), but haven't been seen for real. On Windows, hard links in the space map and folder sizes are counted once
  per name, since telling them apart would mean opening every file.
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

- **Remote storage:** SFTP, WebDAV and S3-compatible storage behind one interface, so they browse like folders and
  copy through the transfer list. Each needs a library or a careful protocol implementation, and passwords kept in
  the system's password store.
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
