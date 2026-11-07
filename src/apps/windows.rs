//! Windows programs: the ones listed in Settings, Installed apps, which Windows keeps in the
//! registry with their own uninstallers. Waypoint runs that uninstaller (never deletes a
//! program's folder itself), then looks for what it left behind.

use std::path::PathBuf;

use super::{propose, App, Certainty, Leftover, Removal};

const KEYS: [&str; 3] = [
    r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
    r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall",
];

pub(super) fn installed() -> Vec<App> {
    let mut apps = Vec::new();
    for key in KEYS {
        let mut command = std::process::Command::new("reg");
        command.args(["query", key, "/s"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        if let Ok(out) = command.output() {
            apps.extend(parse(&String::from_utf8_lossy(&out.stdout)));
        }
    }
    apps
}

/// The entries in `reg query ... /s` output that are programs a person would see.
pub(super) fn parse(text: &str) -> Vec<App> {
    let mut apps = Vec::new();
    for block in text.split("\nHKEY_").map(|block| block.trim_start_matches("HKEY_")) {
        let mut lines = block.lines();
        let Some(key) = lines.next() else { continue };
        let mut value = std::collections::HashMap::new();
        for line in lines {
            let fields: Vec<&str> = line.trim().splitn(3, "    ").collect();
            if let [name, kind, data] = fields.as_slice() {
                if kind.starts_with("REG_") {
                    value.insert(name.trim().to_owned(), data.trim().to_owned());
                }
            }
        }
        let get = |name: &str| value.get(name).cloned().unwrap_or_default();
        let name = get("DisplayName");
        // Updates, parts of other programs and system components aren't listed by Windows either.
        if name.is_empty() || get("SystemComponent") == "0x1" || !get("ParentKeyName").is_empty() || get("ReleaseType").contains("Update") {
            continue;
        }
        let location = Some(get("InstallLocation").trim_matches('"').to_owned()).filter(|place| !place.is_empty()).map(PathBuf::from);
        let size = u64::from_str_radix(get("EstimatedSize").trim_start_matches("0x"), 16).ok().map(|kb| kb * 1024);
        let uninstall = get("UninstallString");
        let removal = match split_command(&uninstall) {
            Some((program, args)) => Removal::Uninstaller { program, args },
            None => Removal::Protected("Windows doesn't say how to remove this one. Try Settings, Installed apps.".into()),
        };
        apps.push(App { name, version: get("DisplayVersion"), publisher: get("Publisher"), id: key.rsplit('\\').next().unwrap_or(key).to_owned(), location, size, removal });
    }
    apps
}

/// "\"C:\\Program Files\\X\\uninst.exe\" /S" as the program and what follows; also unquoted
/// forms ("MsiExec.exe /X{...}", "C:\\Program Files\\X\\uninst.exe /S").
pub(super) fn split_command(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(rest) = text.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some((rest[..end].to_owned(), rest[end + 1..].trim().to_owned()));
    }
    // ASCII only, which keeps every character's length, so the positions match the original.
    let lower = text.to_ascii_lowercase();
    match lower.find(".exe") {
        Some(at) => Some((text[..at + 4].to_owned(), text[at + 4..].trim().to_owned())),
        None => text.split_once(' ').map(|(program, args)| (program.to_owned(), args.to_owned())).or_else(|| Some((text.to_owned(), String::new()))),
    }
}

pub(super) fn run_uninstaller(program: &str, args: &str) -> Result<(), String> {
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Given exactly as Windows wrote it down; uninstallers read their own command line.
        command.raw_arg(args);
    }
    #[cfg(not(windows))]
    command.args(args.split_whitespace());
    match command.spawn() {
        Ok(_) => Ok(()),
        // 740: it needs an administrator. Windows itself asks for that when it's started the way
        // Explorer starts programs, with the usual prompt.
        #[cfg(windows)]
        Err(error) if error.raw_os_error() == Some(740) => {
            use windows::core::{HSTRING, PCWSTR};
            use windows::Win32::UI::Shell::ShellExecuteW;
            use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
            let started = unsafe { ShellExecuteW(None, &HSTRING::from("runas"), &HSTRING::from(program), &HSTRING::from(args), PCWSTR::null(), SW_SHOWNORMAL) };
            // Above 32 means it started; at or below, it didn't (or the prompt was declined).
            if started.0 as isize > 32 {
                Ok(())
            } else {
                Err("Its uninstaller needs an administrator, and wasn't started (the prompt may have been declined).".into())
            }
        }
        Err(error) => Err(format!("Its uninstaller couldn't be started: {error}")),
    }
}

/// Folders a program keeps outside its install folder, by its name and its publisher's.
pub(super) fn leftovers(app: &App, others: &[App]) -> Vec<Leftover> {
    let mut found = Vec::new();
    if let Some(location) = &app.location {
        // Its own install folder. Never a shared one (`is_off_limits` refuses Program Files, a
        // drive, the Users folder and the like). Ticked only once its uninstaller has gone, as
        // binning a program that's still installed would leave Windows with a broken entry; and
        // never when another program says it's installed there too, or it's Microsoft's.
        let still_installed = matches!(&app.removal, Removal::Uninstaller { program, .. } if std::path::Path::new(program).starts_with(location) && std::path::Path::new(program).exists());
        let near = |a: &std::path::Path, b: &std::path::Path| crate::history::same_place(a, b) || a.starts_with(b) || b.starts_with(a);
        let shared = others.iter().any(|other| other.id != app.id && other.location.as_deref().is_some_and(|theirs| near(theirs, location)));
        let microsoft = app.publisher.to_lowercase().starts_with("microsoft");
        let (certainty, why) = if still_installed {
            (Certainty::Likely, "Where it's installed. Run its uninstaller first; tick this only if something is left after.")
        } else if microsoft {
            (Certainty::Likely, "Where it was installed (it's Microsoft's, which often share folders)")
        } else {
            (Certainty::Certain, "Where it was installed")
        };
        propose(&mut found, location.clone(), certainty, why, shared);
    }
    let roots: Vec<PathBuf> = [dirs::config_dir(), dirs::data_local_dir(), std::env::var_os("ProgramData").map(PathBuf::from)].into_iter().flatten().collect();
    leftovers_in(app, &roots, &mut found);
    found
}

/// The search itself, in the given AppData-like folders, for testing.
pub(super) fn leftovers_in(app: &App, roots: &[PathBuf], found: &mut Vec<Leftover>) {
    let name = clean(&app.name);
    let publisher = clean(&app.publisher);
    for root in roots {
        if !name.is_empty() {
            propose(found, root.join(&name), Certainty::Likely, "Named like the program, in a folder programs keep their files in", false);
            if !publisher.is_empty() {
                propose(found, root.join(&publisher).join(&name), Certainty::Likely, "Named like the program, in its publisher's folder", false);
                // The publisher's folder may hold its other programs' things too.
                // Only when the one thing in it is this program's own folder.
                if let Ok(read) = std::fs::read_dir(root.join(&publisher)) {
                    let inside: Vec<String> = read.flatten().map(|item| item.file_name().to_string_lossy().to_lowercase()).collect();
                    if inside.len() == 1 && inside[0] == name.to_lowercase() {
                        propose(found, root.join(&publisher), Certainty::Likely, "The publisher's folder, which holds nothing else", false);
                    }
                }
            }
            if root.ends_with("Local") || root.to_string_lossy().ends_with("Local") {
                propose(found, root.join("Programs").join(&name), Certainty::Likely, "Named like the program, where programs install for one person", false);
            }
        }
    }
}

/// A name usable as a folder name: what Windows' own names can't hold is left out, and a version
/// number on the end ("App 2.4.1") is taken off, as folders rarely carry it.
fn clean(name: &str) -> String {
    let kept: String = name.chars().filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')).collect();
    let trimmed = kept.trim().trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ' || c == 'v').trim();
    let without_version = if trimmed.len() >= 3 { trimmed } else { kept.trim() };
    // Something like "Program (x64)" keeps its name only.
    without_version.trim_end_matches(" (x64)").trim_end_matches(" (x86)").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const SAMPLE: &str = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\01d4acb0\r\n    DisplayName    REG_SZ    Kimi\r\n    UninstallString    REG_SZ    \"C:\\Users\\Sam\\AppData\\Local\\Programs\\Kimi\\Uninstall Kimi.exe\" /currentuser\r\n    DisplayVersion    REG_SZ    3.2.4\r\n    EstimatedSize    REG_DWORD    0x1153cf\r\n\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\b27d\r\n    DisplayName    REG_SZ    Telematics Tool\r\n    Publisher    REG_SZ    Teltonika\r\n    InstallLocation    REG_SZ    \"C:\\Users\\Sam\\AppData\\Local\\Programs\\Telematics Tool\"\r\n    UninstallString    REG_SZ    C:\\Users\\Sam\\AppData\\Local\\Programs\\Telematics Tool\\uninstall.exe /S\r\n\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\KB123\r\n    DisplayName    REG_SZ    Security Update\r\n    ParentKeyName    REG_SZ    OperatingSystem\r\n\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Driver\r\n    DisplayName    REG_SZ    Some Driver\r\n    SystemComponent    REG_DWORD    0x1\r\n";

    #[test]
    fn programs_are_read_from_the_registry_listing() {
        let apps = parse(SAMPLE);
        assert_eq!(apps.len(), 2, "updates and system components are left out: {apps:?}");
        assert_eq!((apps[0].name.as_str(), apps[0].version.as_str(), apps[0].size), ("Kimi", "3.2.4", Some(0x1153cf * 1024)));
        assert_eq!(apps[0].removal, Removal::Uninstaller { program: r"C:\Users\Sam\AppData\Local\Programs\Kimi\Uninstall Kimi.exe".into(), args: "/currentuser".into() });
        assert_eq!(apps[1].location.as_deref(), Some(Path::new(r"C:\Users\Sam\AppData\Local\Programs\Telematics Tool")));
        assert_eq!(apps[1].removal, Removal::Uninstaller { program: r"C:\Users\Sam\AppData\Local\Programs\Telematics Tool\uninstall.exe".into(), args: "/S".into() });
        assert_eq!(split_command("MsiExec.exe /X{ABC-123}"), Some(("MsiExec.exe".into(), "/X{ABC-123}".into())));
        assert_eq!(split_command("winget uninstall --product-code X"), Some(("winget".into(), "uninstall --product-code X".into())));
        assert_eq!(clean("Telematics Tool 2.4.1"), "Telematics Tool");
        assert_eq!(clean("Studio (x64)"), "Studio");
    }

    #[test]
    fn leftovers_are_named_like_the_program_and_never_ticked() {
        let root = std::env::temp_dir().join(format!("waypoint-apps-win-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Roaming/Telematics Tool")).unwrap();
        std::fs::create_dir_all(root.join("Local/Teltonika/Telematics Tool")).unwrap();
        std::fs::create_dir_all(root.join("Local/Teltonika/Other Program")).unwrap();
        std::fs::create_dir_all(root.join("Roaming/Unrelated")).unwrap();
        let app = App { name: "Telematics Tool".into(), version: String::new(), publisher: "Teltonika".into(), id: "x".into(), location: None, size: None, removal: Removal::Protected(String::new()) };
        let mut found = Vec::new();
        leftovers_in(&app, &[root.join("Roaming"), root.join("Local")], &mut found);
        let paths: Vec<String> = found.iter().map(|item| item.path.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(found.len(), 2, "{paths:?}");
        assert!(paths.iter().any(|path| path.ends_with("Roaming/Telematics Tool")));
        assert!(paths.iter().any(|path| path.ends_with("Local/Teltonika/Telematics Tool")));
        assert!(!paths.iter().any(|path| path.ends_with("Local/Teltonika")), "a publisher's folder with other programs in it is left alone");
        assert!(found.iter().all(|item| !item.ticked_at_first()), "names alone are never ticked");
        let _ = std::fs::remove_dir_all(&root);
    }
}
