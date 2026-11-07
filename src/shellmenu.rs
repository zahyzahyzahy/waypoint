//! Windows only: asks the system for its right-click menu, so those commands can be listed in our
//! own menu and run when chosen. Everything here has to stay on the thread that draws the window.

use std::path::Path;

use windows::core::{Interface, PCSTR, PCWSTR, PSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IContextMenu, IContextMenu3, IShellFolder, IShellView, SHBindToParent, SHGetDesktopFolder, SHParseDisplayName, CMF_CANRENAME,
    CMF_EXTENDEDVERBS, CMF_ITEMMENU, CMF_NODEFAULT, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, GCS_VERBA, GCS_VERBW, SVGIO_BACKGROUND,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GetCursorPos, GetMenuItemCount, GetMenuItemInfoW, GetMenuStringW, HMENU, MENUITEMINFOW, MENU_ITEM_FLAGS,
    MFS_DISABLED, MFT_SEPARATOR, MF_BYPOSITION, MIIM_BITMAP, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_SUBMENU, SW_SHOWNORMAL, WM_INITMENUPOPUP,
};

/// Numbers the system's commands start from.
const FIRST_ID: u32 = 1;
const LAST_ID: u32 = 0x7FFF;

// These ask Windows to run the command in the background, with Unicode text, at a given point.
const INVOKE_UNICODE: u32 = 0x4000;
const INVOKE_ASYNC: u32 = 0x10_0000;
const INVOKE_AT_POINT: u32 = 0x2000_0000;

pub struct RawItem {
    pub label: String,
    pub verb: String,
    pub id: Option<u32>,
    pub submenu: Option<isize>,
    pub disabled: bool,
    pub starts_group: bool,
    /// Width, height and RGBA with the colours already multiplied by their opacity.
    pub picture: Option<([usize; 2], Vec<u8>)>,
}

pub struct ShellMenu {
    menu: IContextMenu,
    third: Option<IContextMenu3>,
    root: HMENU,
    hwnd: HWND,
    directory: Vec<u16>,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Frees what the system gave us however the function ends.
struct IdList(*mut ITEMIDLIST);

impl Drop for IdList {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
    }
}

fn parse_path(path: &Path) -> Option<IdList> {
    let path = std::path::absolute(path).ok()?;
    let text = wide(&path.to_string_lossy());
    let mut list: *mut ITEMIDLIST = std::ptr::null_mut();
    unsafe { SHParseDisplayName(PCWSTR(text.as_ptr()), None, &mut list, 0, None) }.ok()?;
    Some(IdList(list))
}

fn start_com() {
    // Fails harmlessly when the window system has already started it on this thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

impl ShellMenu {
    /// The menu for items that all sit in one folder.
    pub fn for_items(paths: &[std::path::PathBuf], directory: &Path, extended: bool) -> Option<ShellMenu> {
        start_com();
        let lists: Vec<IdList> = paths.iter().map(|path| parse_path(path)).collect::<Option<_>>()?;
        let mut children: Vec<*const ITEMIDLIST> = Vec::with_capacity(lists.len());
        let mut folder: Option<IShellFolder> = None;
        for list in &lists {
            let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
            let parent: IShellFolder = unsafe { SHBindToParent(list.0, Some(&mut child)) }.ok()?;
            children.push(child);
            folder.get_or_insert(parent);
        }
        let hwnd = unsafe { GetActiveWindow() };
        let menu: IContextMenu = unsafe { folder?.GetUIObjectOf(hwnd, &children, None) }.ok()?;
        let flags = CMF_CANRENAME | CMF_ITEMMENU;
        ShellMenu::finish(menu, hwnd, directory, flags, extended)
    }

    /// The menu for the empty space in a folder.
    pub fn for_background(directory: &Path, extended: bool) -> Option<ShellMenu> {
        start_com();
        let list = parse_path(directory)?;
        let desktop = unsafe { SHGetDesktopFolder() }.ok()?;
        let folder: IShellFolder = unsafe { desktop.BindToObject(list.0, None) }.ok()?;
        let hwnd = unsafe { GetActiveWindow() };
        let view: IShellView = unsafe { folder.CreateViewObject(hwnd) }.ok()?;
        let menu: IContextMenu = unsafe { view.GetItemObject(SVGIO_BACKGROUND) }.ok()?;
        ShellMenu::finish(menu, hwnd, directory, CMF_NODEFAULT, extended)
    }

    fn finish(menu: IContextMenu, hwnd: HWND, directory: &Path, flags: u32, extended: bool) -> Option<ShellMenu> {
        let root = unsafe { CreatePopupMenu() }.ok()?;
        let flags = if extended { flags | CMF_EXTENDEDVERBS } else { flags };
        let third = menu.cast::<IContextMenu3>().ok();
        let shell = ShellMenu { menu, third, root, hwnd, directory: wide(&directory.to_string_lossy()) };
        unsafe { shell.menu.QueryContextMenu(root, 0, FIRST_ID, LAST_ID, flags) }.ok().ok()?;
        Some(shell)
    }

    /// Reads one level of the menu: the top if `submenu` is empty.
    pub fn items(&self, submenu: Option<isize>) -> Vec<RawItem> {
        let menu = submenu.map_or(self.root, |handle| HMENU(handle as *mut _));
        if submenu.is_some() {
            // Some submenus only fill themselves in when told they're about to open.
            if let Some(third) = &self.third {
                let _ = unsafe { third.HandleMenuMsg2(WM_INITMENUPOPUP, WPARAM(menu.0 as usize), LPARAM(0), None) };
            }
        }
        let count = unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32;
        let mut out = Vec::with_capacity(count as usize);
        let mut after_line = false;
        for position in 0..count {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_SUBMENU | MIIM_BITMAP,
                ..Default::default()
            };
            if unsafe { GetMenuItemInfoW(menu, position, true, &mut info) }.is_err() {
                continue;
            }
            if info.fType.contains(MFT_SEPARATOR) {
                after_line = true;
                continue;
            }
            let label = menu_text(menu, position);
            if label.is_empty() {
                continue;
            }
            let is_command = info.hSubMenu.is_invalid() && (FIRST_ID..LAST_ID).contains(&info.wID);
            out.push(RawItem {
                label,
                verb: if (FIRST_ID..LAST_ID).contains(&info.wID) { self.verb_of(info.wID) } else { String::new() },
                id: is_command.then_some(info.wID),
                submenu: (!info.hSubMenu.is_invalid()).then_some(info.hSubMenu.0 as isize),
                disabled: info.fState.contains(MFS_DISABLED),
                starts_group: after_line,
                picture: read_picture(info.hbmpItem),
            });
            after_line = false;
        }
        out
    }

    fn verb_of(&self, id: u32) -> String {
        let mut wide_text = [0u16; 256];
        let offset = (id - FIRST_ID) as usize;
        let read = unsafe { self.menu.GetCommandString(offset, GCS_VERBW, None, PSTR(wide_text.as_mut_ptr().cast()), 256) };
        if read.is_ok() && wide_text[0] != 0 {
            let end = wide_text.iter().position(|c| *c == 0).unwrap_or(wide_text.len());
            return String::from_utf16_lossy(&wide_text[..end]).to_lowercase();
        }
        let mut narrow = [0u8; 256];
        let read = unsafe { self.menu.GetCommandString(offset, GCS_VERBA, None, PSTR(narrow.as_mut_ptr()), 256) };
        if read.is_ok() && narrow[0] != 0 {
            let end = narrow.iter().position(|c| *c == 0).unwrap_or(narrow.len());
            return String::from_utf8_lossy(&narrow[..end]).to_lowercase();
        }
        String::new()
    }

    /// Runs a command, using the pointer's position for anything that opens a window of its own.
    pub fn invoke(&self, id: u32) -> Result<(), String> {
        let mut point = POINT::default();
        let _ = unsafe { GetCursorPos(&mut point) };
        let offset = (id - FIRST_ID) as usize;
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: INVOKE_UNICODE | INVOKE_ASYNC | INVOKE_AT_POINT,
            hwnd: self.hwnd,
            lpVerb: PCSTR(offset as *const u8),
            lpVerbW: PCWSTR(offset as *const u16),
            lpDirectoryW: PCWSTR(self.directory.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: point,
            ..Default::default()
        };
        unsafe { self.menu.InvokeCommand(std::ptr::from_ref(&info).cast::<CMINVOKECOMMANDINFO>()) }.map_err(|error| error.message())
    }

    /// Runs the top-level command with this name, if the system offers it.
    pub fn invoke_verb(&self, verb: &str) -> Result<(), String> {
        let id = self.items(None).into_iter().find(|item| item.verb == verb).and_then(|item| item.id);
        id.map_or_else(|| Err("Windows doesn't offer that for this item".to_owned()), |id| self.invoke(id))
    }
}

impl Drop for ShellMenu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.root) };
    }
}

/// The text of a menu line, without its `&` underlining marker or anything after a tab.
fn menu_text(menu: HMENU, position: u32) -> String {
    let mut buffer = [0u16; 256];
    let length = unsafe { GetMenuStringW(menu, position, Some(&mut buffer), MENU_ITEM_FLAGS(MF_BYPOSITION.0)) };
    let text = String::from_utf16_lossy(&buffer[..length.max(0) as usize]);
    clean_label(&text)
}

fn clean_label(text: &str) -> String {
    let text = text.split('\t').next().unwrap_or_default();
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            // `&&` stands for a real ampersand; a single one only marks a shortcut letter.
            if chars.peek() == Some(&'&') {
                chars.next();
                out.push('&');
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

/// Reads a command's little picture, if it has a full-colour one.
fn read_picture(bitmap: HBITMAP) -> Option<([usize; 2], Vec<u8>)> {
    if bitmap.is_invalid() {
        return None;
    }
    let mut about = BITMAP::default();
    let read = unsafe { GetObjectW(HGDIOBJ(bitmap.0), size_of::<BITMAP>() as i32, Some(std::ptr::from_mut(&mut about).cast())) };
    if read == 0 || about.bmBitsPixel != 32 || about.bmWidth <= 0 || about.bmHeight == 0 || about.bmWidth > 256 || about.bmHeight.abs() > 256 {
        return None;
    }
    let (width, height) = (about.bmWidth, about.bmHeight.abs());
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // Negative asks for the top row first.
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let dc = unsafe { CreateCompatibleDC(None) };
    let lines = unsafe { GetDIBits(dc, bitmap, 0, height as u32, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS) };
    let _ = unsafe { DeleteDC(dc) };
    if lines == 0 {
        return None;
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(([width as usize, height as usize], pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How long reading this computer's real menu takes, level by level. Run by hand.
    #[test]
    #[ignore]
    fn speed_of_reading_every_submenu() {
        let dir = std::env::temp_dir().join(format!("waypoint-menu-speed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("report.txt");
        std::fs::write(&file, "x").unwrap();
        let started = std::time::Instant::now();
        let shell = ShellMenu::for_items(std::slice::from_ref(&file), &dir, false).unwrap();
        eprintln!("menu made in {:?}", started.elapsed());
        let started = std::time::Instant::now();
        let top = shell.items(None);
        eprintln!("top level, {} items, in {:?}", top.len(), started.elapsed());
        let mut waiting: Vec<(String, isize)> = top.iter().filter_map(|item| Some((item.label.clone(), item.submenu?))).collect();
        while let Some((label, handle)) = waiting.pop() {
            let started = std::time::Instant::now();
            let items = shell.items(Some(handle));
            eprintln!("  {label}: {} items in {:?}", items.len(), started.elapsed());
            waiting.extend(items.iter().filter_map(|item| Some((format!("{label} > {}", item.label), item.submenu?))));
        }
        drop(shell);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn labels_lose_their_shortcut_markers() {
        assert_eq!(clean_label("&Open"), "Open");
        assert_eq!(clean_label("Save && Close"), "Save & Close");
        assert_eq!(clean_label("Cu&t\tCtrl+X"), "Cut");
    }
}
