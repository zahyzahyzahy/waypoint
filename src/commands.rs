//! Every command in the app, with its default keys. The palette, menus and shortcuts all use this.

use std::collections::HashMap;

use eframe::egui::{Key, Modifiers};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    Back, Forward, Up, Reload, RefreshStats,
    Open, OpenInTab, OpenInRightSplit, OpenInBottomSplit, OpenInWindow, OpenItsFolder, OpenItsFolderInTab, OpenLinkTarget,
    NewTab, DuplicateTab, TabToWindow, TabLeft, TabRight, CloseTab, CloseOtherTabs, CloseLeftTabs, CloseRightTabs,
    CloseAllTabs, ReopenTab, NextTab, PreviousTab, SelectTab(u8), LastTab, SearchTabs,
    SplitRight, SplitBottom, NextPanel, PreviousPanel, PanelLeft, PanelRight, PanelAbove, PanelBelow, EvenPanels,
    ViewDetails, ViewTree, ViewList, ViewMedium, ViewLarge, ViewHuge, ZoomIn, ZoomOut,
    TreeOpen, TreeClose, TreeOpenAll, TreeCloseAll,
    ToggleInspector, InspectorDetails, InspectorLayout, InspectorBigger, InspectorSmaller, InspectorWrap,
    InspectorLines, InspectorWhitespace, InspectorFilter, InspectorGrid, InspectorScale, InspectorFind, InspectorRaw,
    InspectorNextPage, InspectorPreviousPage, PlayPause,
    ToggleHidden, ToggleSystem, ToggleExtension, ToggleFolders, ToggleFiles, CycleFolderOrder, ToggleHighlightRecents,
    ToggleSortRecents, ToggleTheme, ToggleSidebar, FilterSidebar, TogglePinFilter,
    NewFolder, NewFile, Rename, BatchRename, Copy, Cut, Paste, PasteShortcut, Duplicate, Trash, DeleteForever,
    Restore, RestoreAll, EmptyTrash, OpenTrash, OpenComputer, CopyToNextPanel, CopyToPreviousPanel, MoveToNextPanel,
    MoveToPreviousPanel,
    SelectAll, SelectNone, InvertSelection, ToggleCursorSelection, CenterCursor,
    CopyPath, CopyPathSmart, CopyPathPlain, CopyPathUrl, CopyPathMarkdown, CopyPathForward, Reveal, OpenTerminal,
    ToggleBookmark, ClearBookmarks, ClearRecents, ClearFolderViews, CycleFolderView, SetDefaultView, RestoreView,
    FocusFilter, ToggleSubfolders, SearchDrives, SearchIndex, IndexSettings, ShowTransfers, SyncPanels, Checksums, FindDuplicates, RemoveApps, GitHubBranch, DiskUsage, CleanLeftovers, Extract, FocusPath, GoTo, Commands, QuickCommands, Options, TypesPopup, FolderDropdown,
    SaveLayout, LoadLayout, Minimize, Fullscreen, CloseWindow, FontBigger, FontSmaller, FontReset, SpacingMore, SpacingLess,
    SortName, SortModified, SortCreated, SortAccessed, SortType, SortSize, SortItems, SortDeleted, SortOriginal,
    SortFree, SortFileSystem, SortPercent, SortExtension,
    GroupNone, GroupName, GroupSize, GroupModified, GroupCreated, GroupAccessed, GroupType, GroupItems, GroupDeleted,
    GroupOriginal, GroupFree, GroupFileSystem, GroupPercent, CollapseGroups, ExpandGroups,
    SizeColumnsToFit, RestoreColumns,
    OpenGitHub, OpenOnGitHub, CopyGitHubLink,
    ToggleFolderView, FindReplaceNames, EjectDrive, ResizeCustom, ResizeSettings, MenuSettings,
    ShareFiles, NewFolderWithSelection, OpenPrivacySettings, GoHome, GoDesktop, GoDocuments, GoDownloads, GoApplications,
    Undo, CopyName, SelectSameType, ComparePanels, UiZoomIn, UiZoomOut, UiZoomReset,
    ContextMenu, ConnectShare, RemoteStorage, OpenWith, Properties, QuickLook, Compress, MakeShortcut,
    Organize, SelectPattern, TogglePinTab, SaveSearch, SaveCollection, ShowTimings, TrimThumbnails, RemoveThumbnails,
}

pub struct Command {
    pub action: Action,
    pub group: &'static str,
    pub label: &'static str,
    /// Extra words the palette also searches.
    pub keywords: &'static str,
    /// Works even while typing in a box.
    pub global: bool,
    /// `Mod` is Cmd on a Mac and Ctrl elsewhere.
    pub keys: &'static [&'static str],
}

const fn c(action: Action, group: &'static str, label: &'static str, keywords: &'static str, keys: &'static [&'static str]) -> Command {
    Command { action, group, label, keywords, global: false, keys }
}

const fn g(action: Action, group: &'static str, label: &'static str, keywords: &'static str, keys: &'static [&'static str]) -> Command {
    Command { action, group, label, keywords, global: true, keys }
}

use Action as A;

pub const COMMANDS: &[Command] = &[
    // Going places
    g(A::GoTo, "Go", "Go to a folder", "open places recent bookmark jump address", &["Mod+P", "F4"]),
    g(A::Commands, "Go", "All commands", "palette actions help hotkeys", &["Mod+Shift+P", "F1"]),
    g(A::QuickCommands, "Go", "Quick commands", "favourite pinned commands", &["Mod+Shift+Q"]),
    g(A::Options, "Go", "Settings", "options preferences config customise", &["Mod+Comma"]),
    c(A::Back, "Go", "Back", "previous folder undo", &["Alt+ArrowLeft", "Mod+OpenBracket"]),
    c(A::Forward, "Go", "Forward", "next folder redo", &["Alt+ArrowRight", "Mod+CloseBracket"]),
    c(A::Up, "Go", "Parent folder", "up", &["Alt+ArrowUp", "Mod+ArrowUp"]),
    c(A::Reload, "Go", "Refresh", "reload", &["F5", "Mod+R"]),
    c(A::RefreshStats, "Go", "Refresh folder sizes", "calculate count contents", &["Alt+R"]),
    g(A::FocusPath, "Go", "Type a path", "address bar edit", &["Mod+L", "Alt+D"]),
    c(A::FolderDropdown, "Go", "Show subfolders of this folder", "dropdown list", &["Alt+ArrowDown"]),
    c(A::OpenComputer, "Go", "Show all drives", "computer root this pc storage volumes", &[]),
    g(A::GoHome, "Go", "Go to Home", "user folder", &[]),
    g(A::GoDesktop, "Go", "Go to Desktop", "", &[]),
    g(A::GoDocuments, "Go", "Go to Documents", "", &[]),
    g(A::GoDownloads, "Go", "Go to Downloads", "", &[]),
    g(A::GoApplications, "Go", "Go to Applications", "apps programs", &[]),
    c(A::MenuSettings, "View", "Customize the right-click menu", "context settings hide show", &[]),
    c(A::ShareFiles, "Open", "Share", "airdrop mail messages send", &[]),
    c(A::NewFolderWithSelection, "Files", "New folder with selection", "group move into", &[]),
    c(A::OpenPrivacySettings, "Go", "Open privacy settings", "permission full disk access allow blocked", &[]),
    c(A::OpenTrash, "Go", "Show the trash", "recycle bin deleted", &[]),
    c(A::OpenGitHub, "Go", "Show my GitHub repositories", "git code repo browse", &[]),
    c(A::OpenOnGitHub, "Open", "Open on GitHub's website", "browser git repo", &[]),
    c(A::CopyGitHubLink, "Files", "Copy GitHub link", "url address git repo", &[]),
    c(A::ToggleBookmark, "Go", "Bookmark this folder", "pin favourite save", &["Mod+Shift+D"]),
    c(A::ClearBookmarks, "Go", "Clear all bookmarks", "remove delete", &[]),
    c(A::ClearRecents, "Go", "Clear recent paths", "remove delete history", &[]),
    g(A::ConnectShare, "Go", "Connect to a shared folder", "smb network server share mount nas drive", &["Mod+K"]),
    g(A::RemoteStorage, "Go", "Remote storage", "sftp ftp ftps webdav s3 server cloud bucket ssh connect remote", &[]),
    // Opening
    c(A::Open, "Open", "Open", "activate enter", &["Enter", "Mod+ArrowDown"]),
    c(A::OpenInTab, "Open", "Open in new tab", "", &["Mod+Enter"]),
    c(A::OpenInRightSplit, "Open", "Open in right split", "panel", &["Mod+Shift+Enter"]),
    c(A::OpenInBottomSplit, "Open", "Open in bottom split", "panel", &[]),
    c(A::OpenInWindow, "Open", "Open in new window", "", &[]),
    c(A::OpenItsFolder, "Open", "Open the folder it's in", "relative parent location", &["Mod+Shift+E"]),
    c(A::OpenItsFolderInTab, "Open", "Open the folder it's in, in a new tab", "relative parent location", &[]),
    c(A::OpenLinkTarget, "Open", "Open where a shortcut points", "containing real location symlink", &[]),
    c(A::Reveal, "Open", "Show in system file manager", "explorer finder", &[]),
    c(A::OpenTerminal, "Open", "Open terminal here", "console command prompt", &[]),
    c(A::OpenWith, "Open", "Open with", "application choose program", &[]),
    c(A::ContextMenu, "Open", "Right-click menu", "context system commands", &["Shift+F10"]),
    #[cfg(target_os = "macos")]
    c(A::QuickLook, "Open", "Quick Look", "preview space", &["Space"]),
    // Files
    c(A::NewFolder, "Files", "New folder", "create directory", &["Mod+Shift+N"]),
    c(A::NewFile, "Files", "New file", "create", &["Mod+Alt+N"]),
    c(A::Rename, "Files", "Rename", "", &["F2", "I"]),
    c(A::BatchRename, "Files", "Rename many at once", "batch pattern number multiple", &["Shift+F2"]),
    c(A::FindReplaceNames, "Files", "Find and replace in names", "power rename regex regular expression search batch", &["Mod+Shift+F2"]),
    c(A::ResizeCustom, "Files", "Resize pictures to a custom size", "image photo scale smaller", &[]),
    c(A::ResizeSettings, "Files", "Picture resizing settings", "image photo scale presets sizes", &[]),
    c(A::EjectDrive, "Files", "Eject this drive", "remove unmount safely usb disk", &[]),
    c(A::Duplicate, "Files", "Duplicate", "copy here", &["Mod+D"]),
    c(A::PasteShortcut, "Files", "Paste as shortcut", "link symlink", &["Mod+Shift+V"]),
    c(A::Undo, "Files", "Undo", "revert rename move copy", &["Mod+Z"]),
    c(A::CopyName, "Files", "Copy name", "file name as text", &[]),
    c(A::Copy, "Files", "Copy", "", &["Mod+C", "Mod+Insert", "Y"]),
    c(A::Cut, "Files", "Cut", "move", &["Mod+X"]),
    c(A::Paste, "Files", "Paste", "", &["Mod+V", "Shift+Insert", "P"]),
    c(A::Trash, "Files", "Move to trash", "delete recycle remove", &["Delete"]),
    c(A::DeleteForever, "Files", "Delete permanently", "remove", &["Shift+Delete"]),
    c(A::Restore, "Files", "Restore from trash", "undelete", &[]),
    c(A::RestoreAll, "Files", "Restore everything in the trash", "undelete", &[]),
    c(A::EmptyTrash, "Files", "Empty the trash", "remove all", &[]),
    c(A::CopyToNextPanel, "Files", "Copy to next panel", "", &["Mod+F6"]),
    c(A::CopyToPreviousPanel, "Files", "Copy to previous panel", "", &[]),
    c(A::MoveToNextPanel, "Files", "Move to next panel", "", &["Shift+F6"]),
    c(A::MoveToPreviousPanel, "Files", "Move to previous panel", "", &[]),
    c(A::CopyPath, "Files", "Copy path", "as text", &["Mod+Shift+C"]),
    c(A::GitHubBranch, "Go", "Choose a GitHub branch", "repository git branches switch", &[]),
    g(A::ShowTimings, "View", "Show timings", "performance frame rate speed fps renderer drawing thumbnails overlay", &[]),
    c(A::TrimThumbnails, "View", "Trim kept thumbnails", "pictures tidy clean storage space", &[]),
    c(A::RemoveThumbnails, "View", "Remove all kept thumbnails", "pictures delete clear storage space", &[]),
    c(A::DiskUsage, "View", "What's using space", "disk space usage analyser analyzer treemap storage big files", &[]),
    c(A::Extract, "Files", "Extract", "unzip untar unpack archive zip tar", &[]),
    c(A::CleanLeftovers, "Files", "Clean up unfinished copies", "partial leftover temporary recover stopped", &[]),
    c(A::Checksums, "Files", "Checksums", "sha256 sha-256 hash verify integrity check download", &[]),
    c(A::Organize, "Files", "Organize files by rules", "tidy sort rules move copy rename folders by date month year type kind downloads pictures automate", &[]),
    c(A::FindDuplicates, "Files", "Find duplicates", "same identical copies hash clean up free space", &[]),
    c(A::RemoveApps, "Files", "Remove apps", "uninstall application program leftovers cleaner free space caches", &[]),
    g(A::ShowTransfers, "Files", "Transfers", "copies moves renames jobs progress queue pause retry history undo interrupted log operations", &["Mod+Shift+J"]),
    c(A::CopyPathSmart, "Files", "Copy path, quoted if needed", "smart", &[]),
    c(A::CopyPathPlain, "Files", "Copy path as plain text", "unquoted text", &[]),
    c(A::CopyPathUrl, "Files", "Copy path as a file:// link", "url uri address link", &[]),
    c(A::CopyPathMarkdown, "Files", "Copy path as a Markdown link", "md link notes", &[]),
    c(A::CopyPathForward, "Files", "Copy path with forward slashes", "unix slash posix", &[]),
    c(A::Properties, "Files", "Properties", "get info details", &[]),
    c(A::MakeShortcut, "Files", "Make a shortcut here", "alias link symlink", &[]),
    c(A::Compress, "Files", "Compress", "zip archive", &[]),
    // Selecting
    c(A::SelectAll, "Select", "Select all", "", &["Mod+A"]),
    c(A::SelectNone, "Select", "Select none", "clear", &[]),
    c(A::InvertSelection, "Select", "Invert selection", "", &[]),
    c(A::ToggleCursorSelection, "Select", "Select or unselect the highlighted item", "toggle cursor", &["Mod+Space"]),
    c(A::CenterCursor, "Select", "Scroll the highlighted item to the middle", "center camera", &[]),
    c(A::SelectSameType, "Select", "Select everything of the same type", "extension kind", &[]),
    c(A::SelectPattern, "Select", "Select by pattern", "wildcard mask glob match *.jpg star question", &["Alt+S"]),
    c(A::SyncPanels, "Select", "Compare and sync with the next panel", "synchronize synchronise mirror backup one-way two-way differences", &["Mod+Shift+Y"]),
    c(A::ComparePanels, "Select", "Select what differs from the next panel", "compare folders sync missing", &[]),
    // Filtering
    g(A::FocusFilter, "Filter", "Filter this folder", "search find", &["Mod+F", "F3"]),
    g(A::ToggleSubfolders, "Filter", "Include all subfolders", "search recursive deep flatten expand", &["Mod+Shift+F"]),
    g(A::SearchDrives, "Filter", "Search whole drives", "universal everywhere global all drives computer find", &["Mod+Alt+F"]),
    g(A::SearchIndex, "Filter", "Search the index", "indexed instant fast everything find names files filters", &[]),
    c(A::IndexSettings, "Filter", "Search index settings", "index rebuild pause resume status folders drives exclude contents", &[]),
    c(A::SaveSearch, "Filter", "Save this search", "keep remember name sidebar filter query", &[]),
    c(A::SaveCollection, "Filter", "Make a smart collection from this search", "virtual folder index query saved live sidebar", &[]),
    c(A::TogglePinFilter, "Filter", "Keep the filter when changing folder", "pin retain", &[]),
    c(A::TypesPopup, "Filter", "Show or hide file types", "extension filter dropdown", &["Alt+T"]),
    c(A::ToggleHidden, "Filter", "Show hidden files", "dot", &["Mod+H"]),
    c(A::ToggleSystem, "Filter", "Show system files", "", &[]),
    c(A::ToggleExtension, "Filter", "Show file extensions", "hide", &[]),
    c(A::ToggleFolders, "Filter", "Show folders", "hide directory", &[]),
    c(A::ToggleFiles, "Filter", "Show files", "hide", &[]),
    c(A::ToggleHighlightRecents, "Filter", "Mark recently used items", "highlight", &[]),
    c(A::ToggleSortRecents, "Filter", "Sort recently used items to the top", "", &[]),
    // Views
    g(A::ViewDetails, "View", "Details view", "columns", &["Mod+Shift+1"]),
    g(A::ViewTree, "View", "Tree view", "hierarchy expand", &["Mod+Shift+2"]),
    g(A::ViewList, "View", "Compact list view", "columns", &["Mod+Shift+3"]),
    g(A::ViewMedium, "View", "Medium icons", "grid thumbnails", &["Mod+Shift+4"]),
    g(A::ViewLarge, "View", "Large icons", "grid thumbnails", &["Mod+Shift+5"]),
    g(A::ViewHuge, "View", "Extra large icons", "grid thumbnails", &["Mod+Shift+6"]),
    g(A::ZoomIn, "View", "Bigger icons", "zoom", &["Mod+Alt+Plus", "Mod+Alt+Equals"]),
    g(A::ZoomOut, "View", "Smaller icons", "zoom", &["Mod+Alt+Minus"]),
    c(A::TreeOpen, "View", "Open in tree", "expand", &[]),
    c(A::TreeClose, "View", "Close in tree", "collapse", &[]),
    c(A::TreeOpenAll, "View", "Open everything below in tree", "expand all", &["Shift+ArrowRight"]),
    c(A::TreeCloseAll, "View", "Close everything below in tree", "collapse all", &["Shift+ArrowLeft"]),
    c(A::CycleFolderOrder, "View", "Folders first, files first or mixed", "sort order", &[]),
    c(A::ToggleFolderView, "View", "Switch between this folder's view and the default", "saved settings toggle save", &[]),
    c(A::CycleFolderView, "View", "Remember this view for this folder", "save settings subfolders", &[]),
    c(A::SetDefaultView, "View", "Make this view the default", "", &[]),
    c(A::RestoreView, "View", "Restore the saved view", "revert", &[]),
    c(A::ClearFolderViews, "View", "Forget saved views for all folders", "remove", &[]),
    c(A::SizeColumnsToFit, "View", "Size columns to fit", "resize", &["Mod+Equals"]),
    c(A::RestoreColumns, "View", "Restore default columns", "reset", &[]),
    c(A::ToggleSidebar, "View", "Show sidebar", "quick access", &["Mod+B"]),
    g(A::FilterSidebar, "View", "Filter the sidebar", "quick access", &["Alt+F"]),
    c(A::ToggleTheme, "View", "Switch between dark and light", "colour scheme", &[]),
    // Inspector
    c(A::ToggleInspector, "Inspector", "Show inspector", "preview", &["Space", "Alt+Enter"]),
    c(A::InspectorDetails, "Inspector", "Show extra details", "properties stats metadata", &["Mod+I"]),
    c(A::InspectorLayout, "Inspector", "Switch inspector side", "layout right below", &["Shift+Space"]),
    c(A::InspectorBigger, "Inspector", "Bigger inspector contents", "font zoom", &["Shift+Plus", "Shift+Equals"]),
    c(A::InspectorSmaller, "Inspector", "Smaller inspector contents", "font zoom", &["Shift+Minus"]),
    c(A::InspectorWrap, "Inspector", "Wrap long lines", "word", &[]),
    c(A::InspectorLines, "Inspector", "Show line numbers", "", &[]),
    c(A::InspectorWhitespace, "Inspector", "Show spaces and tabs", "whitespace", &[]),
    c(A::InspectorFilter, "Inspector", "Filter inspector contents", "search lines", &["Shift+F"]),
    c(A::InspectorGrid, "Inspector", "Checkerboard behind pictures", "transparency", &[]),
    c(A::InspectorScale, "Inspector", "Fit picture or show actual size", "zoom", &[]),
    c(A::InspectorFind, "Inspector", "Find in preview", "search text code json next match", &["Alt+Shift+F"]),
    c(A::InspectorRaw, "Inspector", "Show JSON or a table as text", "raw tree csv source", &[]),
    c(A::InspectorNextPage, "Inspector", "Next PDF page", "document forward", &["Alt+PageDown"]),
    c(A::InspectorPreviousPage, "Inspector", "Previous PDF page", "document back", &["Alt+PageUp"]),
    c(A::PlayPause, "Inspector", "Play or pause sound", "audio music media video player", &[]),
    // Tabs
    g(A::NewTab, "Tabs", "New tab", "", &["Mod+T"]),
    g(A::CloseTab, "Tabs", "Close tab", "", &["Mod+W", "Mod+F4"]),
    g(A::ReopenTab, "Tabs", "Reopen closed tab", "undo", &["Mod+Shift+T"]),
    g(A::SearchTabs, "Tabs", "Search tabs", "find open closed", &["Mod+Shift+A"]),
    c(A::DuplicateTab, "Tabs", "Duplicate tab", "", &[]),
    c(A::TogglePinTab, "Tabs", "Pin or unpin this tab", "keep stick favourite lock", &[]),
    c(A::TabToWindow, "Tabs", "Duplicate tab to a new window", "", &["Mod+N"]),
    g(A::TabLeft, "Tabs", "Move tab left", "shift", &["Mod+Shift+PageUp"]),
    g(A::TabRight, "Tabs", "Move tab right", "shift", &["Mod+Shift+PageDown"]),
    c(A::CloseOtherTabs, "Tabs", "Close other tabs", "", &[]),
    c(A::CloseLeftTabs, "Tabs", "Close tabs to the left", "", &[]),
    c(A::CloseRightTabs, "Tabs", "Close tabs to the right", "", &[]),
    g(A::CloseAllTabs, "Tabs", "Close panel and all its tabs", "", &["Mod+Shift+W"]),
    g(A::NextTab, "Tabs", "Next tab", "", &["Ctrl+Tab", "Mod+PageDown"]),
    g(A::PreviousTab, "Tabs", "Previous tab", "", &["Ctrl+Shift+Tab", "Mod+PageUp"]),
    g(A::SelectTab(0), "Tabs", "First tab", "", &["Mod+1"]),
    g(A::SelectTab(1), "Tabs", "Second tab", "", &["Mod+2"]),
    g(A::SelectTab(2), "Tabs", "Third tab", "", &["Mod+3"]),
    g(A::SelectTab(3), "Tabs", "Fourth tab", "", &["Mod+4"]),
    g(A::SelectTab(4), "Tabs", "Fifth tab", "", &["Mod+5"]),
    g(A::SelectTab(5), "Tabs", "Sixth tab", "", &["Mod+6"]),
    g(A::SelectTab(6), "Tabs", "Seventh tab", "", &["Mod+7"]),
    g(A::SelectTab(7), "Tabs", "Eighth tab", "", &["Mod+8"]),
    g(A::LastTab, "Tabs", "Last tab", "", &["Mod+9"]),
    // Panels
    c(A::SplitRight, "Panels", "Split right", "side by side panel window", &["Mod+Shift+S"]),
    c(A::SplitBottom, "Panels", "Split below", "panel window", &["Mod+S"]),
    c(A::NextPanel, "Panels", "Next panel", "switch", &["Tab"]),
    c(A::PreviousPanel, "Panels", "Previous panel", "switch", &["Shift+Tab"]),
    c(A::PanelLeft, "Panels", "Panel to the left", "", &["Mod+Alt+ArrowLeft"]),
    c(A::PanelRight, "Panels", "Panel to the right", "", &["Mod+Alt+ArrowRight"]),
    c(A::PanelAbove, "Panels", "Panel above", "", &["Mod+Alt+ArrowUp"]),
    c(A::PanelBelow, "Panels", "Panel below", "", &["Mod+Alt+ArrowDown"]),
    c(A::EvenPanels, "Panels", "Make all panels equal", "even size", &[]),
    c(A::SaveLayout, "Panels", "Save this workspace", "layout window panels tabs profile save", &[]),
    g(A::LoadLayout, "Panels", "Switch workspace", "layout load window panels tabs profile", &["Mod+Alt+W"]),
    // Sorting
    c(A::SortName, "Sort", "Sort by name", "order", &[]),
    c(A::SortModified, "Sort", "Sort by date modified", "order", &[]),
    c(A::SortCreated, "Sort", "Sort by date created", "order", &[]),
    c(A::SortAccessed, "Sort", "Sort by date accessed", "order", &[]),
    c(A::SortType, "Sort", "Sort by type", "order kind", &[]),
    c(A::SortExtension, "Sort", "Sort by extension", "order ending suffix type kind", &[]),
    c(A::SortSize, "Sort", "Sort by size", "order", &[]),
    c(A::SortItems, "Sort", "Sort by number of items", "order count", &[]),
    c(A::SortDeleted, "Sort", "Sort by date deleted", "order trash", &[]),
    c(A::SortOriginal, "Sort", "Sort by original location", "order trash", &[]),
    c(A::SortFree, "Sort", "Sort by free space", "order drive", &[]),
    c(A::SortFileSystem, "Sort", "Sort by file system", "order drive", &[]),
    c(A::SortPercent, "Sort", "Sort by how full", "order drive percent", &[]),
    // Grouping
    c(A::GroupNone, "Group", "No groups", "clear", &[]),
    c(A::GroupName, "Group", "Group by name", "", &[]),
    c(A::GroupSize, "Group", "Group by size", "", &[]),
    c(A::GroupModified, "Group", "Group by date modified", "", &[]),
    c(A::GroupCreated, "Group", "Group by date created", "", &[]),
    c(A::GroupAccessed, "Group", "Group by date accessed", "", &[]),
    c(A::GroupType, "Group", "Group by type", "kind", &[]),
    c(A::GroupItems, "Group", "Group by number of items", "count", &[]),
    c(A::GroupDeleted, "Group", "Group by date deleted", "trash", &[]),
    c(A::GroupOriginal, "Group", "Group by original location", "trash", &[]),
    c(A::GroupFree, "Group", "Group by free space", "drive", &[]),
    c(A::GroupFileSystem, "Group", "Group by file system", "drive", &[]),
    c(A::GroupPercent, "Group", "Group by how full", "drive", &[]),
    c(A::CollapseGroups, "Group", "Close all groups", "collapse", &[]),
    c(A::ExpandGroups, "Group", "Open all groups", "expand", &[]),
    // Window
    g(A::FontBigger, "Window", "Bigger interface", "font scale zoom", &["Mod+Plus", "Mod+Shift+Equals"]),
    g(A::FontSmaller, "Window", "Smaller interface", "font scale zoom", &["Mod+Minus"]),
    g(A::FontReset, "Window", "Normal interface size", "font scale zoom reset", &["Mod+0"]),
    g(A::UiZoomIn, "Window", "Zoom in", "interface bigger scale", &[]),
    g(A::UiZoomOut, "Window", "Zoom out", "interface smaller scale", &[]),
    g(A::UiZoomReset, "Window", "Actual size", "interface zoom reset 100", &[]),
    c(A::SpacingMore, "Window", "More space between rows", "padding", &[]),
    c(A::SpacingLess, "Window", "Less space between rows", "padding", &[]),
    g(A::Fullscreen, "Window", "Full screen", "maximize", &["F11"]),
    c(A::Minimize, "Window", "Minimize window", "", &["Alt+M"]),
    c(A::CloseWindow, "Window", "Close window", "quit exit", &[]),
];

/// Where a Mac's keys differ from everywhere else's.
fn mac_keys(action: Action) -> Option<&'static [&'static str]> {
    Some(match action {
        A::ToggleHidden => &["Mod+Shift+Period"],
        A::Trash => &["Mod+Backspace"],
        A::DeleteForever => &["Mod+Alt+Backspace"],
        A::Back => &["Mod+OpenBracket"],
        A::Forward => &["Mod+CloseBracket"],
        A::Up => &["Mod+ArrowUp"],
        A::Fullscreen => &["Mod+Ctrl+F"],
        A::Reload => &["Mod+R"],
        A::ToggleInspector => &["Alt+Enter"],
        A::UiZoomIn => &["Mod+Plus", "Mod+Equals"],
        A::UiZoomOut => &["Mod+Minus"],
        A::UiZoomReset => &["Mod+0"],
        A::FontBigger | A::FontSmaller | A::FontReset | A::SizeColumnsToFit => &[],
        A::FocusPath => &["Mod+L"],
        A::FilterSidebar => &["Mod+Shift+L"],
        // The keys Finder uses.
        A::Properties => &["Mod+I"],
        A::QuickLook => &["Space", "Mod+Y"],
        A::GoTo => &["Mod+Shift+G", "Mod+P", "F4"],
        A::MakeShortcut => &["Mod+Ctrl+A"],
        A::ToggleSidebar => &["Mod+Alt+S", "Mod+B"],
        A::OpenComputer => &["Mod+Shift+C"],
        A::ToggleBookmark => &["Mod+Ctrl+T"],
        A::CopyPath => &["Mod+Alt+C"],
        A::InspectorDetails => &["Mod+Alt+I"],
        A::SearchTabs => &["Mod+Alt+A"],
        A::GoHome => &["Mod+Shift+H"],
        A::GoDesktop => &["Mod+Shift+D"],
        A::GoDocuments => &["Mod+Shift+O"],
        A::GoDownloads => &["Mod+Alt+L"],
        A::GoApplications => &["Mod+Shift+A"],
        A::Minimize => &["Mod+M"],
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Binding {
    pub modifiers: Modifiers,
    pub key: Key,
}

impl Binding {
    pub fn parse(text: &str) -> Option<Binding> {
        let mut modifiers = Modifiers::NONE;
        let mut parts = text.split('+').peekable();
        let mut key = None;
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                key = Key::from_name(part);
                break;
            }
            match part {
                "Mod" => modifiers |= Modifiers::COMMAND,
                "Ctrl" => modifiers |= Modifiers::CTRL,
                "Shift" => modifiers |= Modifiers::SHIFT,
                "Alt" => modifiers |= Modifiers::ALT,
                _ => return None,
            }
        }
        Some(Binding { modifiers, key: key? })
    }

    /// The text saved in settings; `parse` reads it back.
    pub fn to_text(self) -> String {
        let mut out = String::new();
        if self.modifiers.command {
            out.push_str("Mod+");
        }
        // Everywhere but a Mac, Mod already is Ctrl.
        if self.modifiers.ctrl && (!self.modifiers.command || cfg!(target_os = "macos")) {
            out.push_str("Ctrl+");
        }
        if self.modifiers.shift {
            out.push_str("Shift+");
        }
        if self.modifiers.alt {
            out.push_str("Alt+");
        }
        out.push_str(self.key.name());
        out
    }

    /// The text shown to people, using the names on the keys in front of them.
    pub fn label(self) -> String {
        let text = self.to_text();
        let text = text.replace("Mod", if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" });
        text.replace("Arrow", "").replace("Num", "").replace("Backslash", "\\").replace("Comma", ",")
    }

    fn weight(&self) -> u8 {
        self.modifiers.shift as u8 + self.modifiers.alt as u8 + self.modifiers.command as u8 + self.modifiers.ctrl as u8
    }
}

pub fn command_of(action: Action) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.action == action)
}

fn default_keys(command: &Command) -> Vec<Binding> {
    let keys = if cfg!(target_os = "macos") { mac_keys(command.action).unwrap_or(command.keys) } else { command.keys };
    keys.iter().filter_map(|text| Binding::parse(text)).collect()
}

/// The keys in force: the defaults, with the person's changes on top.
pub struct Keymap {
    /// Saved by the action's name; only what the person changed. An empty list means no key.
    pub overrides: HashMap<String, Vec<String>>,
    /// Most specific first, because Shift and Alt are ignored by a plain match.
    pub global: Vec<(Binding, Action)>,
    pub local: Vec<(Binding, Action)>,
}

impl Keymap {
    pub fn new(overrides: HashMap<String, Vec<String>>) -> Keymap {
        let mut map = Keymap { overrides, global: Vec::new(), local: Vec::new() };
        map.rebuild();
        map
    }

    pub fn rebuild(&mut self) {
        self.global.clear();
        self.local.clear();
        for command in COMMANDS {
            for binding in self.keys_for(command) {
                let list = if command.global { &mut self.global } else { &mut self.local };
                list.push((binding, command.action));
            }
        }
        self.global.sort_by_key(|(binding, _)| std::cmp::Reverse(binding.weight()));
        self.local.sort_by_key(|(binding, _)| std::cmp::Reverse(binding.weight()));
    }

    pub fn keys_for(&self, command: &Command) -> Vec<Binding> {
        match self.overrides.get(&format!("{:?}", command.action)) {
            Some(list) => list.iter().filter_map(|text| Binding::parse(text)).collect(),
            None => default_keys(command),
        }
    }

    /// Every key for a command, as shown to people.
    pub fn labels_for(&self, action: Action) -> Vec<String> {
        command_of(action).map_or_else(Vec::new, |command| self.keys_for(command).into_iter().map(|binding| binding.label()).collect())
    }

    pub fn label_for(&self, action: Action) -> String {
        command_of(action)
            .and_then(|command| self.keys_for(command).first().map(|binding| binding.label()))
            .unwrap_or_default()
    }

    pub fn assign(&mut self, action: Action, binding: Option<Binding>) {
        let list = binding.map(|b| vec![b.to_text()]).unwrap_or_default();
        self.overrides.insert(format!("{action:?}"), list);
        self.rebuild();
    }

    pub fn restore_defaults(&mut self) {
        self.overrides.clear();
        self.rebuild();
    }

    /// Other commands already using this key.
    pub fn conflicts(&self, binding: Binding, action: Action) -> Vec<&'static str> {
        COMMANDS
            .iter()
            .filter(|command| command.action != action && self.keys_for(command).contains(&binding))
            .map(|command| command.label)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_timings_is_listed_with_no_default_key() {
        let command = COMMANDS.iter().find(|c| c.action == Action::ShowTimings).expect("listed");
        assert_eq!(command.label, "Show timings");
        assert!(command.keys.is_empty());
    }

    #[test]
    fn the_thumbnail_commands_are_listed_with_no_default_key() {
        for (action, label) in [(Action::TrimThumbnails, "Trim kept thumbnails"), (Action::RemoveThumbnails, "Remove all kept thumbnails")] {
            let command = COMMANDS.iter().find(|c| c.action == action).expect("listed");
            assert_eq!((command.label, command.group), (label, "View"));
            assert!(command.keys.is_empty());
        }
    }

    #[test]
    fn every_default_key_can_be_read() {
        for command in COMMANDS {
            for text in command.keys {
                assert!(Binding::parse(text).is_some(), "{} has a bad key: {text}", command.label);
            }
        }
    }

    #[test]
    fn keys_read_back_the_same_after_saving() {
        for text in ["Mod+Shift+N", "F5", "Ctrl+Shift+Tab", "Mod+Alt+ArrowLeft", "Mod+Backslash", "Mod+Plus", "Mod+1", "Mod+Comma"] {
            let binding = Binding::parse(text).unwrap();
            assert_eq!(Binding::parse(&binding.to_text()), Some(binding));
        }
    }

    #[test]
    fn no_two_commands_share_a_default_key() {
        let mut seen: HashMap<String, &str> = HashMap::new();
        for command in COMMANDS {
            for binding in default_keys(command) {
                if let Some(other) = seen.insert(binding.to_text(), command.label) {
                    panic!("{} and {} share {}", command.label, other, binding.to_text());
                }
            }
        }
    }

    #[test]
    fn no_two_commands_share_a_key_on_a_mac_either() {
        let mut seen: HashMap<String, &str> = HashMap::new();
        for command in COMMANDS {
            for text in mac_keys(command.action).unwrap_or(command.keys) {
                let binding = Binding::parse(text).unwrap_or_else(|| panic!("{} has a bad key: {text}", command.label));
                if let Some(other) = seen.insert(format!("{binding:?}"), command.label) {
                    panic!("{} and {other} share {text}", command.label);
                }
            }
        }
    }

    #[test]
    fn a_changed_key_takes_over_and_can_be_restored() {
        let mut map = Keymap::new(HashMap::new());
        let f9 = Binding::parse("F9").unwrap();
        map.assign(Action::Rename, Some(f9));
        assert!(map.local.contains(&(f9, Action::Rename)));
        assert!(!map.local.iter().any(|(b, a)| *a == Action::Rename && b.key == Key::F2));
        assert_eq!(map.conflicts(f9, Action::Duplicate), ["Rename"]);

        map.assign(Action::Rename, None);
        assert!(!map.local.iter().any(|(_, a)| *a == Action::Rename));

        map.restore_defaults();
        assert!(map.local.iter().any(|(b, a)| *a == Action::Rename && b.key == Key::F2));
    }

    #[test]
    fn specific_keys_are_checked_before_plain_ones() {
        let map = Keymap::new(HashMap::new());
        let shift_at = map.local.iter().position(|(_, a)| *a == Action::DeleteForever).unwrap();
        let plain_at = map.local.iter().position(|(_, a)| *a == Action::Trash).unwrap();
        assert!(shift_at < plain_at);
    }
}
