//! Linux apps: the ones in the app menu, from their desktop entries. Flatpaks are removed with
//! Flatpak; apps from the system's packages have to be removed with its package manager, which
//! needs the administrator, so Waypoint says how rather than doing it.

use std::path::{Path, PathBuf};

use super::{propose, App, Certainty, Leftover, Removal};

/// What a desktop entry says that matters here.
pub(super) fn read_entry(text: &str) -> Option<(String, String, bool)> {
    let mut name = None;
    let mut exec = String::new();
    let mut hidden = false;
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(value) = line.strip_prefix("Name=") {
            name.get_or_insert_with(|| value.to_owned());
        } else if let Some(value) = line.strip_prefix("Exec=") {
            exec = value.to_owned();
        } else if line == "NoDisplay=true" || line == "Hidden=true" || line == "Type=Link" {
            hidden = true;
        }
    }
    Some((name?, exec, hidden))
}

fn entries_in(dir: &Path, flatpak: Option<bool>, apps: &mut Vec<App>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for item in read.flatten() {
        let path = item.path();
        if path.extension().is_none_or(|ending| ending != "desktop") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Some((name, exec, hidden)) = read_entry(&text) else { continue };
        if hidden {
            continue;
        }
        let id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let removal = match flatpak {
            Some(user) => Removal::Flatpak { id: id.clone(), user },
            None if path.starts_with(dirs::home_dir().unwrap_or_default()) => Removal::Trash(path.clone()),
            None => Removal::PackageManager(format!("{name} came with your system's packages. Remove it with your software centre, or a command such as \"sudo apt remove\" or \"sudo dnf remove\" with its package name.")),
        };
        // The program it runs isn't a fair name to look for: launchers such as flatpak, steam or
        // env start many apps, and their folders hold all of them.
        let _ = exec;
        apps.push(App { name, version: String::new(), publisher: String::new(), id, location: Some(path), size: None, removal });
    }
}

pub(super) fn installed() -> Vec<App> {
    let mut apps = Vec::new();
    let home = dirs::home_dir().unwrap_or_default();
    entries_in(&home.join(".local/share/flatpak/exports/share/applications"), Some(true), &mut apps);
    entries_in(Path::new("/var/lib/flatpak/exports/share/applications"), Some(false), &mut apps);
    entries_in(&home.join(".local/share/applications"), None, &mut apps);
    entries_in(Path::new("/usr/share/applications"), None, &mut apps);
    entries_in(Path::new("/usr/local/share/applications"), None, &mut apps);
    apps
}

pub(super) fn uninstall_flatpak(id: &str, user: bool) -> Result<(), String> {
    let out = std::process::Command::new("flatpak")
        .args(["uninstall", "--noninteractive", if user { "--user" } else { "--system" }, id])
        .output()
        .map_err(|_| "The flatpak program wasn't found.".to_owned())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("Flatpak couldn't remove it.").to_owned())
    }
}

pub(super) fn leftovers(app: &App, home: &Path) -> Vec<Leftover> {
    let mut found = Vec::new();
    if let Removal::Flatpak { id, .. } = &app.removal {
        // A Flatpak keeps everything of its own in one folder named by its id.
        propose(&mut found, home.join(".var/app").join(id), Certainty::Certain, "The app's own data, named by its Flatpak id", false);
    }
    if let Removal::Trash(entry) = &app.removal {
        propose(&mut found, entry.clone(), Certainty::Certain, "Its entry in your app menu", false);
    }
    let mut names: Vec<String> = vec![app.id.clone(), app.name.clone(), app.name.to_lowercase()];
    names.retain(|name| !matches!(name.as_str(), "" | "." | "..") && !name.contains(['/', '\\']));
    names.dedup();
    let places: Vec<PathBuf> = [".config", ".cache", ".local/share", ".local/state"].iter().map(|place| home.join(place)).collect();
    for place in &places {
        for name in &names {
            propose(&mut found, place.join(name), Certainty::Likely, "Named like the app, in a folder apps keep their files in", false);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entries_and_leftovers() {
        let text = "[Desktop Entry]\nName=Image Viewer\nName[de]=Bildbetrachter\nExec=/usr/bin/viewer %F\n[Desktop Action New]\nName=New Window\n";
        assert_eq!(read_entry(text), Some(("Image Viewer".into(), "/usr/bin/viewer %F".into(), false)));
        assert!(read_entry("[Desktop Entry]\nName=Hidden\nNoDisplay=true\n").unwrap().2);

        let home = std::env::temp_dir().join(format!("waypoint-apps-linux-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".var/app/org.example.Viewer/config")).unwrap();
        std::fs::create_dir_all(home.join(".config/viewer")).unwrap();
        std::fs::create_dir_all(home.join(".config/unrelated")).unwrap();
        let app = App { name: "Viewer".into(), version: String::new(), publisher: String::new(), id: "org.example.Viewer".into(), location: None, size: None, removal: Removal::Flatpak { id: "org.example.Viewer".into(), user: true } };
        let found = leftovers(&app, &home);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().any(|item| item.path.ends_with("org.example.Viewer") && item.ticked_at_first()));
        assert!(found.iter().any(|item| item.path.to_string_lossy().to_lowercase().ends_with("viewer") && !item.ticked_at_first()));
        let _ = std::fs::remove_dir_all(&home);
    }
}
