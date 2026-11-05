# Ideas for what's next

Everything here is chosen to keep Waypoint fast: nothing runs unless it's asked for, or it runs on a
background thread and only touches what's on screen. Roughly in the order they'd be most useful.

## Quick to add

- **Finder tags and colours (Mac):** show and set tags, and sort or filter by them. Read only for rows on screen.
- **Pinned tabs:** tabs that stay at the start and survive "close other tabs".
- **Folder colours:** a colour per folder, stored in settings, so nothing extra is read from disk.
- **Open recent from the Dock (Mac):** recent folders in the Dock menu.
- **Copy as:** copy a path in other forms, such as Markdown link, `file://` or a quoted list.
- **Select by pattern:** type `*.jpg` to select matching items, using the list already in memory.
- **Sort by extension, then name:** one more sort key, with no extra reading.

## Done lately

- Safe copies with no half-copied files left behind, pause and resume, retry, and a Transfers window.
- Comparing folders by contents, and Compare and sync with a preview, one-way or both ways, and conflicts.
- Checksums (SHA-256), a duplicate finder, and a map of what's using space.
- Putting things back from the Mac Trash directly.
- GitHub branches.
- Self-checks and builds on Windows, macOS and Linux for every change.

## Worth some thought

- **Look inside archives:** open ZIP, TAR and 7z files like folders, reading only their table of contents, with
  extraction through the transfer list. ZIP and TAR can be read without new libraries; 7z needs one.
- **Instant search:** an optional index of the chosen drives, kept up to date by the folder watcher, with filters for
  type, date, size and contents. Needs care so it never slows the computer down.
- **Operation history:** keep the transfer list and its undo steps between runs, with undo for each.
- **Rules for tidying:** move or rename files that match a pattern, previewed first, then carried out as a job.
- **Previews:** video and audio playback, syntax colours for code, and tables for JSON and CSV in the inspector.
- **File details:** show and edit picture details (EXIF), dates and permissions.
- **Pinned tabs, saved searches and smart collections:** a filter and its search kept as a sidebar item.
- **Workspace profiles:** named sets of layout and settings, building on saved layouts.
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
- **Pictures for every kind of file (Windows):** ask Windows's own thumbnail store, so videos and documents get pictures too.
- **Plugins:** let people add commands to the menu and the command list.
- **Drag files out to other apps:** needs the system's own drag support, which the window library doesn't offer yet.
- **Real window translucency (Mac):** the sidebar showing the desktop through it, as Finder's does.
