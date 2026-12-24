# Waypoint

A fast, keyboard-friendly file manager, written in Rust with egui.

## Download

Ready-made apps for Windows, macOS and Linux are on the
[releases page](https://github.com/zahyzahyzahy/waypoint/releases/latest). The site in `site/` goes to
GitHub Pages and links to the same downloads.

When Waypoint starts it asks GitHub whether a newer release is out and, if so, says so in the status bar.
Click the note to download the new version, and click it again (Restart to update) to swap it in and reopen
Waypoint. Nothing is downloaded and nothing restarts without a click, and it won't restart while something
is being copied, moved or transferred. If any step fails, the version you had is put back and keeps working.
Other Waypoint windows keep the old version until you reopen them.

The download comes only from this repository's releases and has to match the SHA-256 checksum GitHub lists for
it. That shows it's the file that was published, not who built it: the apps aren't signed by a known developer.

Where Waypoint can't replace itself (a folder you can't write to, a Mac app opened from the disk image, or a
build run from `target`), clicking the note opens the download page instead. Nothing about you or your files is
sent, and Settings has a switch for all of this (Check for updates).

Versions up to 0.3.0 only open the download page, so the first version that updates itself has to be
downloaded by hand.

## Publish a release

1. Set the new version in `Cargo.toml`, build once so `Cargo.lock` follows, and commit.
2. Tag that commit with the same version and push the tag:

       git tag v0.2.0
       git push origin v0.2.0

GitHub then builds the three downloads and publishes them as a release (`.github/workflows/release.yml`).
The tag has to match the version in `Cargo.toml`, or the build stops and says so.

## Build

    cargo build --release

The app is then at `target/release/waypoint` (`waypoint.exe` on Windows).

## Test it on a Mac

Copy `Waypoint-for-Mac.tar.gz` to the Mac, double-click it, then double-click `Test on Mac.command`
in the folder that appears. `Mac test list.md` says what to try and what to send back.

## Ready-made Mac app

Each push to GitHub builds the Mac app and runs its self-checks. The app is attached to the run,
under the repository's Actions tab.

## Make the Mac app

On a Mac, run `sh build-macos.sh`. It produces `Waypoint.app`, which works on both
Apple Silicon and Intel Macs. The first time you open it, right-click it and choose Open,
because it's signed for your own use rather than through an Apple developer account.

## What it does

- **Panels and tabs:** split the window right or below as often as you like; each panel has its own
  tabs. Drag tabs between panels, reopen closed tabs, search tabs, and save whole layouts.
- **Pinned tabs:** right-click a tab and choose Pin tab (or use Pin or unpin this tab). A pinned tab shows a pin,
  stays before the others, and is left open by Close other tabs, Close tabs to the left or right and Close panel;
  closing it by itself asks first. Pins are kept with the session and with workspaces.
- **Workspaces:** Save this workspace keeps the window size, panels, tabs, pins and each tab's view (its mode,
  sort and columns) under a name. Switch workspace (Ctrl+Alt+W, Cmd+Alt+W on a Mac, or the menu) lists them with
  the one in use marked, and the window's title names it. The workspace you leave keeps how you left it, and so
  does the one in use when Waypoint closes, unless Keep changes when switching away is unticked in the switcher.
  Waypoint starts in the last workspace with the last session. Layouts saved by older versions are workspaces too.
- **Saved searches and smart collections:** once you've typed a search, the button at the end of the search box
  offers Save this search, which keeps its text, where it looked (this folder, its subfolders, whole drives or the
  index) and the file types hidden, under Saved searches in the sidebar. Click one to run it again; right-click to
  rename or remove it. When searching the index, Make a smart collection keeps an index query such as
  `type:image modified:<30d` under Collections: it opens as a tab named after it, and searches again by itself
  whenever the index changes, keeping what's listed and selected until the new results are in. With the index
  turned off, collections say so and point to its settings.
- **Select by pattern:** Alt+S, or the right-click menu, selects what's listed whose name fits `*.jpg; IMG_????.*`
  (`*` is any run of characters, `?` one), on its own or added to what's selected.
- **Copy path as:** in the right-click menu and the command list: plain text, in quotes, a `file://` link, a
  Markdown link, or with forward slashes.
- **Styles:** Waypoint starts in Ledger. Settings › Appearance offers Mist, Dusk, Sage, Glass and Ledger, each
  with a light and a dark side that follows the system, plus the classic look. Ledger floats each panel on a plain ground, with small capital
  labels, drives as cards and bars drawn as rows of cells. It brings its own typefaces, Geist and Geist Mono,
  unless you've chosen fonts of your own in Settings. Tiles in the icon views lift toward the pointer on a soft shadow.
  On a Mac, Glass frosts the desktop behind the window with the system's own blur. Motion can be off, gentle
  or lively (a little springy).
- **Drawing:** the window is drawn with the system's modern graphics (Metal on a Mac, DirectX 12 or Vulkan on
  Windows, Vulkan on Linux). Where those can't start, Waypoint starts with OpenGL instead, by itself. Settings › Appearance says
  which is in use, and starting Waypoint with `WAYPOINT_RENDERER=gl` set chooses OpenGL. The Show timings command
  puts a small panel in the corner with how long frames and thumbnails are taking; it's off at every start and
  measures nothing while off.
- **Icon packs:** the built-in icons, or the open-source Lucide, Phosphor (light, regular, bold, duotone, fill),
  Tabler, Remix or MingCute. Licenses are in `assets/ICON-PACKS-LICENSES.md`.
- **Drives come and go:** a USB stick, SD card or disk image shows up in the sidebar within a couple of seconds
  of being connected, and leaves when it's ejected or unplugged.
- **Six views:** details, tree, compact list and three icon sizes, with thumbnails.
- **Columns:** dates, type, size, folder and file counts, and share-of-folder bars. Add, move and resize them.
- **Sorting and groups:** by name, date, size, type, extension or item count; folders first, last or mixed.
- **Filtering:** type to filter, include all subfolders, hide file types, keep a filter between folders. Once you
  start typing, Backspace only edits the text and the arrows move through the matches. Enter opens the highlighted
  one, Shift+Enter keeps the filter and leaves the box, and Esc undoes the typing, after which Backspace goes up a folder.
- **Hints:** rest the pointer on a file or folder for three quarters of a second to see its details. Buttons and
  other controls say what they do and which keys do the same.
- **Folder sizes:** worked out in the background and usable for sorting.
- **Inspector:** details and previews of pictures (zoom and pan, sharp up close, and animated ones move), text (line numbers, wrap, filter) and folders, plus:
  - **Code** in Rust, C and C++, JavaScript and TypeScript, Python, Go, Java, C#, shell and PowerShell, HTML and XML,
    CSS, JSON, YAML, TOML, settings files, SQL and Markdown is coloured. The find button (Alt+Shift+F) marks every
    match; Enter and Shift+Enter, or the arrows, step through them. Only the first 512 KB of a file is read, and it
    says so.
  - **JSON** opens as a tree: click the arrows to open and close objects and lists, or open or close everything from
    the toolbar. Find searches names and values and opens whatever holds a match. Right-click a value to copy it (a
    string's text, anything else as the file writes it), its path such as `$.users[2].name`, or its name. JSON that
    doesn't parse says what's wrong and where (line and column), and is shown as coloured text with that line marked.
    Files up to 16 MB become trees; bigger ones are shown as text. The tree button switches between tree and text.
  - **CSV and TSV** open as a table. The delimiter is worked out (comma, semicolon, tab or bar), quoted fields can
    hold commas, doubled quotes and line breaks, and rows with too many or too few fields are kept and counted.
    Click a heading to sort, and again to reverse; columns that are all numbers (with `$`, `%` or `1,234` allowed)
    sort as numbers. The filter box keeps matching rows. Right-click to copy a cell or a row. The first 10,000 rows
    (or 32 MB) are read, and it says when there's more.
  - **PDFs** page by page, with the arrows above the page or Alt+PageDown and Alt+PageUp, and zoom with the scroll
    wheel. Pages are drawn in the background, sharper once zoomed in, and the next page is drawn ahead. On a Mac
    only the first page can be shown, since the system's thumbnail maker draws nothing else.
  - **Sound:** length, format, sample rate, channels, bit depth and bit rate, and the title, artist, album, year,
    track, genre and cover art inside MP3 (ID3v1 and ID3v2.2 to 2.4), FLAC, Ogg Vorbis and Opus, WAV and M4A files,
    all read by Waypoint itself. Play, pause and stop in the inspector: on Windows through the system's Media Control
    Interface (click the bar to move through it), on a Mac with the system's `afplay` (no moving through it there).
    Choosing something else stops it. On Linux the Play button opens the system's player.
  - **Video:** a frame from the system's thumbnails (Windows Explorer's, or Quick Look's on a Mac), and the length,
    picture size, frame rate and codecs, read from MP4 and MOV files directly and from the system's file properties
    for others such as MKV and AVI. Videos don't play inside Waypoint: Play opens the system's player.
  - Everything is read in the background with limits on size and depth, and files are only read, never run. Damaged
    or truncated files show what could be read.
- **Thumbnails:** pictures, SVG drawings and the first page of PDFs, using the system's own PDF reader.
- **Picture formats:** JPEG, PNG, GIF, WebP, BMP and the other common ones everywhere, and on a Mac and Windows
  HEIC, AVIF, TIFF and camera RAW files too, read by the system itself. On Windows, HEIC, AVIF and RAW need
  Microsoft's extensions for them from the Store; none of this has been tried on Windows yet. No RAW file has been
  tried on a Mac either. Linux gains no new formats.
- **Thumbnails kept between runs:** once made, a thumbnail is kept on your computer, so the folder opens with its
  pictures at once next time. Settings › Files and folders shows the folder they're in and how much room they take,
  with a limit (500 MB unless you change it), Trim now (removes those of pictures that have changed or been
  deleted) and Remove all. Nothing is kept for pictures inside archives, on GitHub or on a remote server. Turning
  the setting off removes what was kept.
  Trim now leaves the thumbnails of pictures whose whole folder is gone or whose drive isn't connected, as it can't
  tell the two apart; Remove all clears everything.
- **Sharp zoom:** zoom into a picture in the inspector past what the preview holds and the whole picture is loaded,
  up to 8,192 pixels a side.
- **Animated pictures:** GIFs and animated WebPs move in the inspector, where a click pauses them, and under the
  pointer in the icon views. They repeat as often as the file says; one that plays once holds its last frame, and a
  click plays it again. Long ones are shown smaller so they play in full (very long ones are cut short), and ones
  larger than 3840 × 2160 (about 8.4 million pixels) show as a still. Settings › Files and folders, Play animated
  pictures, turns this off.
- **Resizing pictures:** right-click pictures and choose a size to make resized copies. Up to four are resized at
  once, fewer when they're very large (about 100 million pixels together). JPEG, PNG, WebP and BMP keep their
  format; on a Mac and Windows HEIC, AVIF, TIFF and RAW pictures are copied as JPEG, with see-through parts laid on
  white. The sizes, how pictures fit and the JPEG quality are under Settings, Resizing pictures.
- **Find and replace in names:** with a live preview, regular expressions, letter case, numbering and dates.
  Works on what's selected, or everything listed if nothing is. Cmd/Ctrl+Shift+F2, and it can be undone.
- **Status bar buttons:** click the folder count to hide folders and show only files, or the file count to do the
  opposite. The button at the bottom right changes the order: folders first, files first or mixed.
- **Folder views:** the save button in the path bar saves this folder's view, then switches between it and the
  default view. Right-click it for more. The star just after Refresh bookmarks the folder.
- **Folder sizes:** where sizes aren't worked out by themselves, such as network and hard drives, click a folder's
  size or count to work out that folder. A size that took under half a second updates by itself when its folder
  changes. Hover a folder to see how long it took.
- **Search whole drives:** once you start typing in the search box, the button at its end chooses where to look: this
  folder, its subfolders too, or whole drives (Ctrl+Alt+F, Cmd+Alt+F on a Mac). Tick the drives to search there. Every
  SSD is searched unless you choose others. On whole drives every word typed has to be in the name, and your home folder is looked through first.
- **Search index (optional, off at first):** turn it on under Settings, Search index, and choose the folders and drives
  to index (your home folder to begin with) and what to leave out (folder names or paths, and file endings). It reads
  them gently in the background, at low priority on Windows, never follows links, and skips folders it can't read.
  Then choose "The search index" from the button at the end of the search box (or the Search the index command), and
  results across millions of names appear as you type, best match first. Every word has to be in the name or a folder
  above it, and filters narrow things down: `ext:pdf`, `type:image` (or video, audio, document, code, archive, app,
  folder, file), `size:>10mb`, `size:1mb..5mb`, `modified:<7d`, `modified:2024-03`, `in:C:\Work` or `in:photos`,
  `-word` to leave something out, and `sort:name`, `date`, `size` or `location`; the same orders are in the button's
  menu, and clicking a column header sorts the results by that column instead. The words inside small text and code
  files, and inside Word, Excel, PowerPoint and OpenDocument files, can be indexed too, for `content:word` (only the
  text inside a document is unpacked, never its pictures or macros). Changes are followed as
  they happen; at start and when a drive comes back, every folder is read through in the background, so files edited while Waypoint wasn't watching are caught. A drive that isn't connected keeps its
  items, marked as not connected; folders that can't be watched yet are tried again every few seconds. The index is saved, compressed, in Waypoint's own data folder,
  replaced whole each time; a damaged one is noticed and built again. Pause, resume and rebuild are on the same page.
- **Right-click menu:** choose what it shows under Settings, Right-click menu, separately for files and for inside
  folders, including commands other programs add. The eye beside a command hides it from the menu itself.
- **Eject:** an eject button beside removable drives in the sidebar, or right-click the drive.
- **Files:** copy, cut and paste through the system clipboard, duplicate, shortcuts, new file or folder,
  rename, rename many at once with a pattern, send to the next panel, drag and drop.
- **Copy names:** a copy that can't keep its name is called "report - Copy.txt", then "report - Copy (1).txt" on
  Windows, and "report copy.txt", then "report copy 2.txt" on a Mac. Shortcuts on Windows are real shortcuts,
  "report.txt - Shortcut.lnk", and need no special rights.
- **Safe copies:** each file is written under a hidden temporary name and only takes its real name once it's whole,
  so a stop, a crash or a full disk never leaves a half-copied file. A copy or a move between drives that fails or is
  stopped takes its unfinished copy away again (only what it made itself, never something another program put
  there meanwhile), and a move removes the original only once the copy is on the disk. Read-only files move like any
  other. Renames never replace another file, including a change of letter case alone and renaming many at once; a
  batch rename cut off by a crash leaves names that Clean up unfinished copies can put back. Pipes and devices inside
  a folder are refused rather than copied.
- **Unfinished copies:** if a copy was cut off (a crash, a pulled drive), the folder says so in the status bar, and
  Clean up unfinished copies moves the pieces to the trash or keeps them named "(unfinished)". A copy still running is
  never touched.
- **Archives:** open a .zip, .tar, .tar.gz or .tgz to browse it like a folder. Open or preview files inside, copy
  things out, or use Extract in the right-click menu. Names that would land outside the destination are refused.
  Archives that would unpack to over 1,000 times their size, hold over 200,000 items or need more room than is free are
  refused before anything is written. A name the archive holds twice is written by the later entry, and names a disk
  can't keep apart go under a free name. Stop works inside a big file.
  Compress makes ZIPs on every system. Archives are read only; 7z isn't supported.
- **Transfers and history:** every copy, move, rename, delete, extraction and sync is listed in Transfers
  (Cmd/Ctrl+Shift+J, or click the progress in the status bar), with progress and speed. Pause, resume or stop the
  running one, stop waiting ones, and retry what failed or wasn't reached. The list is kept between runs (the last 500
  jobs, for 90 days) and can be searched by name or folder and filtered by result and kind. Each entry can be retried,
  leaving out anything that's no longer there (deleting or binning again asks first; a retried delete also leaves
  alone anything that has changed since, or been replaced by another file, and says so; a delete waiting its turn
  leaves alone anything changed after you asked), or undone. An undo first checks
  that everything the job made or moved is still there and unchanged, down to a fingerprint of the bytes, and that
  nothing new is where an item would go back to; if anything has changed it refuses and says what, and nothing is
  ever replaced. If Waypoint closes while a job is running, the next start shows it as interrupted, with which items
  look done on the disk, offers the rest to retry and links to Clean up unfinished copies. Nothing is ever run again
  by itself. The history is saved as compressed JSON in Waypoint's data folder (names, places, times and messages,
  never file contents); a file that can't be read is put aside and a new one started. Clear history forgets it all,
  after asking, without touching any files.
- **Transfer details and control:** while a job runs, Transfers shows where it's from and going, the file now (with its
  own bar for big files), how many files are done of how many, what's left, anything skipped and problems so far, the
  speed, the time left and a graph of the last minute's speed. Waiting jobs can be moved earlier or later, or run next.
  Transfers opens by itself only for jobs that take more than a couple of seconds. Under Settings, Copying and moving:
  what to do when a name is taken (keep both, which is the default; skip; or replace only an older file, which goes to
  the trash, never deleted; folders are never merged), checking each copy against its original byte for byte before it
  takes its name, and a speed limit.
- **Remote storage:** SFTP, FTP and FTPS, WebDAV (Nextcloud, ownCloud, many NAS boxes) and S3-compatible storage
  (Amazon S3, Backblaze B2, Wasabi, Cloudflare R2, MinIO and others) open like folders, in tabs, with their own path bar,
  Up, Back and bookmarks. Add connections under Remote in the sidebar or Remote storage in the Go menu; Test checks one
  before saving it. Copy, cut and paste, send to the other panel, duplicate, rename, new folder and delete work on them,
  and copies to, from and between servers go through Transfers with progress, Stop and retry. An upload goes under a
  temporary name and is only renamed once whole, and never replaces anything; a download only takes its name once whole.
  Opening a file on a server fetches a temporary copy. Secure connections are the default; plain FTP and plain HTTP
  are warned against. Waypoint uses the system's own `curl` (FTP, WebDAV, S3) and OpenSSH `sftp` (with your keys, agent
  and known servers), so it adds no network library. A server is trusted the first time it's met, and one whose
  identity has changed is refused. Passwords are kept in Windows Credential Manager or the Mac's Keychain if you ask,
  and otherwise only until Waypoint closes (always so on Linux); they reach `curl` and `ssh` through a pipe or a
  one-time local hand-over, never on a command line. Servers have no trash: deleting there asks first.
- **Remove apps:** in the command list. Pick an installed app (Mac bundles, Windows programs, Linux apps and Flatpaks)
  to see everything it keeps on this computer, each with why it's thought to belong to it and its size. What's named by
  the app's own identifier or inside its install folder is ticked; anything matched by name alone is marked "probably"
  and never ticked by itself, and a folder shared with other apps is marked shared. Documents, Desktop, Downloads, your
  home folder and system folders are never proposed, and system apps can't be removed. Windows programs are removed by
  their own uninstaller, Flatpaks by Flatpak, and apps from Linux packages by your package manager (Waypoint says how);
  then what's chosen goes to the trash through Transfers, after a confirmation that says how many are only thought to
  belong. On a Mac it also lists what apps removed earlier left in the Library.
- **Several Waypoints at once:** each tells the others which folders it's copying into, so one never lists another's
  copy in progress as unfinished.
- **Compare and sync:** "Select what differs from the next panel" compares the contents of files, not just names and
  sizes. Compare and sync (Cmd/Ctrl+Shift+Y) lists every difference between two panels' folders and what it will do:
  left to right, right to left or both ways, optionally moving what's only on the other side to the trash. Nothing
  newer is replaced unless you choose it, conflicts wait for you, and replaced files go to the trash. Just before each
  change, both sides are checked against the comparison: anything edited, removed or added since is left alone. Each
  file's contents are fingerprinted too, so even an edit that keeps the same size and time is caught.
- **Links and loops:** folder sizes, the space map, duplicates, comparison and search never follow links, so a folder
  that links back to itself can't trap them, and a file with several names (a hard link) counts once.
- **Organize files by rules:** Organize files by rules (in the menu and the command list) tidies the open folder, or
  the one folder selected, with rules you write. A rule picks files by name pattern (`*.jpg; IMG_*`), extension,
  kind, size range, modified or created dates (`2026-01-31`, or `30d` for 30 days ago) and the folder they're in;
  every condition filled in must hold. It then moves or copies them to a folder, or renames them where they are. Folders
  and names can use `{name}`, `{ext}`, `{kind}`, `{year}`, `{month}`, `{day}`, `{parent}` and dates such as
  `{date:yyyy-MM-dd}` or `{created:MMMM yyyy}`, so `Pictures/{year}/{month}` sorts pictures by month; folders that
  don't exist are made if the rule says so. Rules are checked in order and the first that matches a file decides;
  ready-made ones (pictures by month, downloads by type, screenshots, old installers, dates in picture names) are a
  start. The preview lists exactly where every file would go, which names are taken (they get a copy name, and
  nothing is ever replaced), which files match more than one rule, and which are left alone and why. Nothing happens
  until you press Apply (or Enter); then the work goes to Transfers as ordinary moves and copies, which can be stopped,
  retried and undone, with renamed files going back under their old names. Esc closes it. The rules are kept in the
  settings. Nothing runs by itself: there's no watching folders in the background.
- **Checksums:** SHA-256 of the chosen files, compared with one you paste, saved as a `.sha256` file, or checked
  against a `.sha256` file you choose.
- **Find duplicates:** files with the same contents below a folder, biggest savings first. Tick copies by hand or all
  but the oldest or newest, then move them to the trash; one of each is always kept.
- **What's using space:** a map of everything in a folder by size; click a folder to look inside. Totals by file type
  below it.
- **Trash:** list it, restore items, remove them for good, or empty it. On a Mac, items go back where Finder noted
  they came from, and anything without a note is left for Finder's Put Back.
- **Drives:** see free space, file system and how full each drive is.
- **Right-click menu:** a filter box above one list. Groups open in place, and typing searches inside them.
  Pin any command to the top with its star. On Windows the list holds the system's own commands, with their
  pictures. On a Mac it adds Open with, Quick Look, Compress, Make alias and Get Info.
- **Shared folders:** connect to SMB shares by address, keep them in the sidebar and disconnect from them.
  Passwords are never saved. A Mac asks for them itself and can keep them in the Keychain. Type just a computer's
  name to list its shared folders, then add them all to the sidebar with one click.
- **GitHub:** browse your repositories like folders, or type `github:owner/repo` or paste a GitHub link in the path
  bar. Read only. Opening a file fetches a copy and opens it. The Branch button in the path bar switches branch; a
  link to a branch opens on it. It uses the sign-in of GitHub's `gh` tool, or a token saved under Settings, GitHub,
  which goes in the system's password store.
- **Remembered:** bookmarks, recent paths, a saved view per folder, and your last session.
- **Settings:** colour schemes and accent colours, every colour changeable, interface zoom, fonts, sidebar sections,
  and how clicks and typing behave. Open it with the gear at the bottom right, or Cmd/Ctrl+,.
- **Zoom:** a slider in the status bar whose value can be clicked and typed, pinching, or Cmd/Ctrl with the scroll wheel, from details up to extra large icons.
- **Undo:** take back the last rename, move or copy, with the same checks as Undo in Transfers.
- **On a Mac:** the space bar opens Quick Look, there's a proper menu bar, and the look follows the system's light or
  dark and its accent colour. Apps and files show the system's icons. The right-click menu has Open with and its apps,
  Share, Tags and Quick Actions, as in Finder. Finder's keys work, such as Cmd+I, Cmd+Shift+G, Cmd+Shift+H and
  Cmd+Shift+A, and iCloud Drive is under Places. Finder aliases to folders open in place.
- **Keys:** every command is in the palette, and any key can be reassigned there.

## Options

    waypoint [folder]                  open a folder
    waypoint --screenshot picture.png  draw about 120 frames, save a picture and exit

## Main shortcuts

Cmd on a Mac, Ctrl elsewhere. Press Cmd/Ctrl+Shift+P to see and change every key.

| Keys | What it does |
| --- | --- |
| Type anything | Filter the current folder |
| Cmd/Ctrl+P | Go to a folder (Tab fills in paths) |
| Cmd/Ctrl+Shift+F | Include all subfolders |
| Cmd/Ctrl+T, W | New tab, close tab (Shift+T reopens) |
| Cmd/Ctrl+Shift+S, Cmd/Ctrl+S | Split right, split below |
| Tab | Next panel |
| Cmd/Ctrl+Shift+1 to 6 | Change view |
| Space | Quick Look on a Mac, the inspector elsewhere |
| Alt+Shift+F | Find in the inspector's preview |
| F2 | Rename (Tab carries on to the next item) |
| Shift+F2 | Rename many at once |
| Cmd/Ctrl+C, X, V, D | Copy, cut, paste, duplicate |
| Delete, or Cmd+Backspace on a Mac | Move to the trash |
| Shift+Delete, or Cmd+Alt+Backspace on a Mac | Delete permanently, after asking |
| Cmd/Ctrl+Shift+N | New folder |
| Cmd/Ctrl+L | Type a path |
| Cmd/Ctrl+, | Settings |
| Cmd/Ctrl+Z | Undo the last rename, move or copy |
| Cmd/Ctrl+K | Connect to a shared folder |
| Shift+F10 | Right-click menu |
| Alt+S | Select by pattern, such as `*.jpg` |
| Cmd/Ctrl+Alt+W | Switch workspace |

## Licence

Waypoint is under the [MIT licence](LICENSE). The bundled icon packs and fonts keep their own licences,
listed in [assets/ICON-PACKS-LICENSES.md](assets/ICON-PACKS-LICENSES.md).
