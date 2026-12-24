# Testing Waypoint on your Mac

## Start it

1. Copy `Waypoint-for-Mac.tar.gz` to your Mac and double-click it. A `Waypoint-for-Mac` folder appears.
2. Open that folder, then double-click `Test on Mac.command`.
   If your Mac says it can't be opened, right-click it, choose Open, then Open again.
3. Follow what the window says. The first run takes a few minutes. It may ask you to install
   Apple's command line tools, and then you'll need to double-click the file again.
4. Waypoint opens by itself when it's ready.

## Try these

Write down anything that looks wrong, along with what you did just before it.

**The basics**
- [ ] The window opens and the text looks sharp
- [ ] Your Home, Documents and Downloads folders open (the Mac may ask permission for each; allow it)
- [ ] Scrolling is smooth in a big folder
- [ ] Cmd+T opens a tab, Cmd+W closes it, and Cmd+Shift+S splits the window

**New this time**
- [ ] Settings › Appearance says "Drawing: Metal" under Drawing
- [ ] The Glass style (Settings › Appearance) still frosts the desktop behind the window, and nothing looks tinted or washed out
- [ ] All commands (Cmd+Shift+P) › Show timings puts a small panel at the bottom right; choosing it again takes it away
- [ ] Scrolling a big folder of pictures in the icon views is as smooth as before
- [ ] Space on a file opens the Mac's Quick Look window; Space closes it again
- [ ] With it open, the arrow keys move to the next file and the preview follows
- [ ] Esc also closes it
- [ ] Settings: Cmd+, or the gear at the bottom right opens it, and every page shows
- [ ] Interface zoom: Cmd+= and Cmd+- change the size, and Cmd+0 puts it back
- [ ] Zoom in the list: pinch on the trackpad, and try the slider at the bottom right
- [ ] Pick another Interface font in Settings; the text changes and the app keeps working
- [ ] Pick an Accent colour in Settings
- [ ] The menu bar at the top of the screen has File, Edit, View, Go, Window and Help, and its items work
- [ ] Cmd+Q quits, and your tabs are back when you reopen it
- [ ] The three window buttons at the top left work, and dragging the empty top of the sidebar moves the window
- [ ] Hide the sidebar (Cmd+B): the tabs move over so the buttons don't cover them
- [ ] Rename a file, then press Cmd+Z: the old name comes back
- [ ] Move a file to another folder, then press Cmd+Z: it comes back

**Right-click menu**
- [ ] Right-click a file's name: the menu appears with a filter box at the top
- [ ] Control and click does the same
- [ ] Right-click the empty part of a row: you get the folder's menu instead
- [ ] Type a few letters: the list narrows and the matching letters are coloured
- [ ] Press Esc once to clear the letters, and again to close the menu
- [ ] Click View, then pick Large icons
- [ ] Open with: a window asks which app, and the file opens in it
- [ ] Quick Look: the Mac's preview appears
- [ ] Get Info: Finder's information window appears (the Mac may ask permission; allow it)
- [ ] Compress: a zip appears beside the file
- [ ] Make alias: a shortcut appears beside the file
- [ ] Click the star on a command, then open the menu again: it's now at the top

**Files**
- [ ] Copy (Cmd+C) and paste (Cmd+V) a file into another folder
- [ ] Rename a file with F2
- [ ] Move a file to the Trash, then find it in Trash in the sidebar and restore it

**Shared folders** (needs a computer or drive sharing folders on your network)
- [ ] Press Cmd+K, or click "Connect to a shared folder" in the sidebar
- [ ] Type the address, such as `nas/photos`, and click Connect, leaving name and password blank
- [ ] The Mac asks for your name and password if it needs them, then the folder opens
- [ ] It's now listed under Network in the sidebar, and its files open
- [ ] Right-click it there and choose Disconnect: it disconnects
- [ ] Click it again: it reconnects
- [ ] Type just the computer's name, such as `nas`: its shared folders are listed. If that fails, type your name and password and try again, or click "Let the Mac ask"
- [ ] Click "Add all to Network": every folder appears under Network, and clicking one connects to it
- [ ] Right-click a folder under Network and choose "Add all folders on…"

**Typing and hints**
- [ ] Click Downloads under Places, then Documents, then Downloads again: each click works, even once they're in Recent
- [ ] Start typing in a folder: a text cursor appears in the filter box
- [ ] Press Backspace more times than there are letters: you stay in the same folder
- [ ] Press Esc, then Backspace: you go up a folder
- [ ] Type a few letters and press Shift+Return: the filter stays and the cursor leaves the box, and Backspace now goes up a folder
- [ ] Rest the pointer on a file for about 3/4 of a second: its details appear, with the keys for opening it in a tab
- [ ] Rest the pointer on a button or the filter box: it shows the keys, such as Cmd+F, and they're shown the Mac way
- [ ] Click the zoom percentage at the bottom right, type 50 and press Return

**PDFs and GitHub**
- [ ] A folder of PDFs shows their first pages in a big icon view, and in the inspector
- [ ] Click My repositories under GitHub: your repositories are listed (needs the `gh` tool signed in, or a token under Settings, GitHub)
- [ ] Open a repository and a folder inside it, then open a file: a copy opens in its usual app
- [ ] Press Backspace to go back up, and try deleting something: it says GitHub is read only

**New buttons and tools**
- [ ] A folder with an .svg file shows a picture of it in a big icon view
- [ ] Right-click a picture, choose Resize pictures, then a size: a copy appears beside it and the original stays
- [ ] Change the sizes under Settings, Resizing pictures: the right-click menu changes to match
- [ ] Press Cmd+Shift+F2, type something to find and something to replace it with: the preview updates, Return renames, and Cmd+Z undoes it
- [ ] Plug in a USB drive or open a disk image: an eject button shows beside it in the sidebar, and clicking it ejects it
- [ ] With a folder open on that drive, eject it: the window moves to Computer and the drive goes
- [ ] Click the folder count at the bottom left: folders hide. Click it again: they come back
- [ ] Click the button beside the counts three times: folders first, files first, then mixed
- [ ] Change a folder's view and click the save button in the path bar: it lights up. Click again: the default view. Again: the saved view
- [ ] Click the star in the path bar: the folder is bookmarked in the sidebar
- [ ] In tree view, the arrows and checkboxes no longer crowd each other. The space is under Settings, Files and folders, Tree arrow spacing

**More of Finder**
- [ ] Apps in /Applications show their own icons, and files show the icons Finder gives them. If not, tell me which
- [ ] Right-click a file, open Open with: its apps are listed with icons and the default marked, and choosing one opens the file in it. Other… asks for an app
- [ ] Right-click, Share…: the Mac's share menu appears near the pointer, and sending with one of its choices works
- [ ] Right-click, Tags, Red: the tag shows in Finder. Doing it again takes it off
- [ ] If you've installed Quick Actions, they're under Quick Actions in the menu, and one runs on the selection
- [ ] Select two files, right-click, New folder with selection: they move into a new folder, ready to be named
- [ ] Cmd+I shows Get Info, Cmd+Shift+G goes to a folder, Cmd+Shift+H, D, O and A go to Home, Desktop, Documents and Applications
- [ ] iCloud Drive is under Places, if you use it
- [ ] Make a Finder alias to a folder and open it: it opens in Waypoint, not Finder
- [ ] Turn on Return renames under Settings, Mouse and keyboard: Return starts renaming, Cmd+Down opens
- [ ] Change the accent colour in System Settings and restart: selections use it
- [ ] Open a folder the Mac blocks, such as ~/Library/Mail: the message says how to allow it, and Help, Privacy Settings opens the right page

**Right-click menu and sizes**
- [ ] Highlight a menu command and click the eye beside it: it goes. It comes back under Settings, Right-click menu
- [ ] The same page has separate lists for files and for inside folders
- [ ] On a network or hard drive, click a folder's size or count (--): it shows … then the size, for that folder only
- [ ] The star is just after Refresh, and the folder order button is at the bottom right, in words
- [ ] Settings, Files, Thumbnails has Never, Local disks only and Always, and each does what it says
- [ ] With sizes showing, add a file to a small folder from Finder: its size changes by itself
- [ ] Type in the search box, click the button at its end, choose Whole drives: Macintosh HD is ticked, and a name you know is found, with where it is in full
- [ ] Tick a USB stick in the same menu: it's searched as well, and nothing on it shows up twice
- [ ] The pin at the end of the search box keeps what's typed when you open another folder; click it again and it's cleared

**Archives and safety**
- [ ] Double-click a .zip: it opens like a folder; a picture inside previews; Extract from the right-click menu puts the contents beside it
- [ ] Open a .tar.gz the same way
- [ ] Make a folder alias or link that points to its own parent, then look at folder sizes and What's using space: they finish, and nothing is counted twice
- [ ] Compare two folders, edit one file in Finder, then Sync: that file is refused with "changed since the comparison"

**Copies, sync and tools**
- [ ] Copy a big file to a USB stick, press Pause in the status bar, then Resume: it carries on. Stop it: nothing is left on the stick
- [ ] Cmd+Shift+J shows Transfers with what was done; Retry on a stopped copy finishes it
- [ ] Split the window, open two folders, Cmd+Shift+Y: differences are listed; Sync copies the new ones across
- [ ] Select a file, choose Checksums from the menu: the SHA-256 matches `shasum -a 256` in Terminal
- [ ] Find duplicates in a folder with copies: they're listed, and moving one to the Trash leaves the other
- [ ] What's using space shows boxes for the biggest items; clicking a folder's box goes inside it
- [ ] Move a file to the Trash from Finder, then in Waypoint's Trash choose Restore: it goes back where it was

**Movement**
- [ ] The sidebar and inspector slide in and out, the right-click menu fades in, and folders fade in as they open
- [ ] Nothing feels slow or late. If it does, say which part. Settings can turn animations off

**Pictures**
- [ ] Open a folder of pictures, quit Waypoint, open it again: the pictures are there at once
- [ ] The first time thumbnails are kept, a note at the bottom says so and where to look; it doesn't come back
- [ ] Settings › Files and folders shows Keep thumbnails between runs, Kept in, Size now and Limit, and the size makes sense
- [ ] Show in Finder there opens the folder
- [ ] Delete a picture you've seen, then click Trim now: it says what it removed
- [ ] Click Remove all: the size goes to nothing, and folders make their thumbnails afresh
- [ ] Turn Keep thumbnails between runs off, then on again: it says what was removed, and folders still show pictures
- [ ] A HEIC photo from a real camera or iPhone shows a thumbnail and a preview, the right way up
- [ ] A RAW photo from a real camera shows a thumbnail and a preview, the right way up
- [ ] Select a camera photo and zoom in to its actual size: it turns sharp; drag it around
- [ ] Select a GIF: it moves in the inspector, a click pauses it and another carries on; zoomed in, it still moves
- [ ] In a big icon view, point at a GIF: it moves, and stops when the pointer leaves
- [ ] With a GIF moving, switch to another app and back: nothing looks stuck
- [ ] Right-click a HEIC, choose Resize pictures, then a size: a JPEG copy appears beside it and the original stays
- [ ] Resize many large pictures at once: try Pause and Resume, then Undo

## Send back

- `Mac test report.txt`
- `Mac test picture.png`
- Your notes on anything that went wrong

**Search index, history, previews and workspaces**
- [ ] Settings, Search index: turn it on for your home folder; once it says it's ready, pick "The search index" in the search box's menu and type a name: results appear at once
- [ ] Add a file in Finder, then search the index for it a few seconds later: it's found
- [ ] Copy something, quit Waypoint, open it again: the copy is still listed in Transfers (Cmd+Shift+J); Undo on it moves the copy to the Trash
- [ ] Select a .rs or .py file: the inspector shows coloured code; a .json file shows a tree; a .csv shows a table you can sort by clicking a header
- [ ] Select an .mp3: its title, artist and cover show; Play plays it
- [ ] Select a PDF: only the first page shows on a Mac (expected)
- [ ] Menu, Organize files by rules, pick "Downloads by type" on a test folder: the preview lists where each file goes; Apply moves them; Undo in Transfers puts them back
- [ ] Right-click a tab, Pin: it moves to the front and survives Close other tabs; it's still pinned after restarting
- [ ] Save a workspace, change tabs, switch back with Cmd+Alt+W: the tabs come back
