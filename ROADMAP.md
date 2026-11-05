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

## Worth some thought

- **Look inside zips:** open an archive like a folder, reading only its table of contents.
- **Sync two panels:** build on "Select what differs" with copy buttons and a preview before anything changes.
- **Find duplicates:** compare sizes first, then hashes only for files that could match, in the background.
- **What's using my disk:** a chart from the folder sizes already worked out, so it costs almost nothing.
- **Undo for the trash:** bring items back from the trash, once restoring works directly on a Mac.
- **Batch rename presets:** save patterns and reuse them, with find and replace.
- **Folder actions:** run a chosen command on the selection, with results in the status bar.
- **Saved searches:** keep a filter and its subfolder search as a sidebar item.
- **Live folder sizes in the status bar:** the selection's total, updating as folder sizes arrive.

## Bigger

- **Browse the network:** list computers on the network, not only shares you type in.
- **SFTP and cloud drives:** remote folders through the same views, loaded in the background.
- **More of GitHub:** branches, pull requests, and thumbnails of pictures in a repository. It's read only for now.
- **Pictures for every kind of file (Windows):** ask Windows's own thumbnail store, so videos and documents get pictures too.
- **Plugins:** let people add commands to the menu and the command list.
- **Drag files out to other apps:** needs the system's own drag support, which the window library doesn't offer yet.
- **Real window translucency (Mac):** the sidebar showing the desktop through it, as Finder's does.
