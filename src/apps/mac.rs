//! Mac apps: bundles in the Applications folders, told apart by their bundle identifier, which
//! is also the name they give their files in the Library. Compiled everywhere, so it's tested
//! everywhere, though only a Mac uses it.

use std::path::Path;

use super::{propose, App, Certainty, Leftover, Removal};

/// What an Info.plist says, read with the Mac's own `plutil` (which reads every kind), or as XML.
fn plist_values(file: &Path) -> Option<serde_json::Value> {
    if cfg!(target_os = "macos") {
        let out = std::process::Command::new("plutil").args(["-convert", "json", "-o", "-"]).arg(file).output().ok()?;
        if out.status.success() {
            return serde_json::from_slice(&out.stdout).ok();
        }
    }
    let text = std::fs::read_to_string(file).ok()?;
    let mut map = serde_json::Map::new();
    // Only top-level <key>…</key><string>…</string> pairs, which is all that's needed.
    let mut rest = text.as_str();
    while let Some(start) = rest.find("<key>") {
        rest = &rest[start + 5..];
        let end = rest.find("</key>")?;
        let key = rest[..end].trim().to_owned();
        rest = &rest[end + 6..];
        let next = rest.trim_start();
        if let Some(value) = next.strip_prefix("<string>") {
            let close = value.find("</string>")?;
            map.insert(key, serde_json::Value::String(crate::remote::listing::unescape(&value[..close])));
        }
    }
    Some(serde_json::Value::Object(map))
}

fn app_from_bundle(bundle: &Path, protected_place: bool) -> Option<App> {
    let info = plist_values(&bundle.join("Contents").join("Info.plist"))?;
    let text = |key: &str| info.get(key).and_then(|value| value.as_str()).unwrap_or_default().to_owned();
    let id = text("CFBundleIdentifier");
    let name = [text("CFBundleDisplayName"), text("CFBundleName")].into_iter().find(|name| !name.is_empty()).unwrap_or_else(|| bundle.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    let removal = if protected_place || id.starts_with("com.apple.") {
        Removal::Protected("It's part of macOS, so it can't be removed here.".into())
    } else {
        Removal::Trash(bundle.to_path_buf())
    };
    Some(App { name, version: text("CFBundleShortVersionString"), publisher: String::new(), id, location: Some(bundle.to_path_buf()), size: None, removal })
}

/// The `.app` bundles directly in a folder (and one level into folders that hold apps).
pub(super) fn bundles_in(dir: &Path, protected_place: bool) -> Vec<App> {
    let mut apps = Vec::new();
    let Ok(read) = std::fs::read_dir(dir) else { return apps };
    for item in read.flatten() {
        let path = item.path();
        let is_app = path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("app"));
        if is_app {
            apps.extend(app_from_bundle(&path, protected_place));
        } else if item.file_type().is_ok_and(|kind| kind.is_dir()) {
            // "Utilities", or a vendor's folder of apps.
            if let Ok(inner) = std::fs::read_dir(&path) {
                for inner in inner.flatten().map(|item| item.path()).filter(|path| path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("app"))) {
                    apps.extend(app_from_bundle(&inner, protected_place));
                }
            }
        }
    }
    apps
}

pub(super) fn installed() -> Vec<App> {
    let mut apps = bundles_in(Path::new("/Applications"), false);
    if let Some(home) = dirs::home_dir() {
        apps.extend(bundles_in(&home.join("Applications"), false));
    }
    apps.extend(bundles_in(Path::new("/System/Applications"), true));
    apps
}

/// Where apps keep their files under the Library, each with how a file there is named after an
/// app's identifier.
const BY_ID: &[(&str, &str)] = &[
    ("Application Support", ""),
    ("Caches", ""),
    ("Containers", ""),
    ("Logs", ""),
    ("HTTPStorages", ""),
    ("HTTPStorages", ".binarycookies"),
    ("WebKit", ""),
    ("Cookies", ".binarycookies"),
    ("Application Scripts", ""),
    ("Preferences", ".plist"),
    ("Saved Application State", ".savedState"),
    ("LaunchAgents", ".plist"),
];

pub(super) fn leftovers(app: &App, home: &Path) -> Vec<Leftover> {
    let library = home.join("Library");
    let mut found = Vec::new();
    if app.is_protected() {
        return found;
    }
    if let Removal::Trash(bundle) = &app.removal {
        propose(&mut found, bundle.clone(), Certainty::Certain, "The app itself", false);
    }
    // The identifier comes from the app itself, so only one shaped like an identifier is used to
    // name places: "." or "../../Documents" would point at something else entirely.
    let id = app.id.trim();
    if id.contains('.') && !id.starts_with('.') && !id.contains(char::is_whitespace) && !id.contains(['/', '\\']) && !id.contains("..") {
        for (folder, ending) in BY_ID {
            propose(&mut found, library.join(folder).join(format!("{id}{ending}")), Certainty::Certain, &format!("Named by the app's identifier ({id}), in {folder}"), false);
        }
        // Per-computer preferences, and shared containers named "TEAM.identifier".
        for (folder, matches) in [("Preferences/ByHost", format!("{id}.")), ("Group Containers", format!(".{id}"))] {
            if let Ok(read) = std::fs::read_dir(library.join(folder)) {
                for item in read.flatten() {
                    let name = item.file_name().to_string_lossy().into_owned();
                    // Per-computer preferences are "identifier.<computer id>.plist"; anything else after
                    // the identifier may be another app's (a helper with a longer identifier).
                    let hit = if folder == "Group Containers" {
                        name.ends_with(&matches)
                    } else {
                        name.strip_prefix(&matches).and_then(|rest| rest.strip_suffix(".plist")).is_some_and(|host| !host.is_empty() && host.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
                    };
                    if hit {
                        let certainty = if folder == "Group Containers" { Certainty::Likely } else { Certainty::Certain };
                        propose(&mut found, item.path(), certainty, &format!("Named by the app's identifier, in {folder}"), folder == "Group Containers");
                    }
                }
            }
        }
    }
    // Some apps name their folders after themselves rather than their identifier.
    let name = app.name.trim();
    if !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', '\0']) {
        for folder in ["Application Support", "Caches", "Logs"] {
            propose(&mut found, library.join(folder).join(name), Certainty::Likely, &format!("Named like the app, in {folder}"), false);
        }
    }
    found
}

/// Whether a name looks like an app identifier ("com.example.App").
fn looks_like_id(name: &str) -> bool {
    name.matches('.').count() >= 2 && !name.contains(char::is_whitespace) && !name.starts_with('.')
}

pub(super) fn orphans(apps: &[App], home: &Path) -> Vec<Leftover> {
    let library = home.join("Library");
    let known: Vec<String> = apps.iter().map(|app| app.id.to_lowercase()).filter(|id| !id.is_empty()).collect();
    let mut found = Vec::new();
    for folder in ["Application Support", "Caches", "Containers", "Preferences", "Saved Application State", "HTTPStorages"] {
        let Ok(read) = std::fs::read_dir(library.join(folder)) else { continue };
        for item in read.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let id = name.trim_end_matches(".plist").trim_end_matches(".savedState").trim_end_matches(".binarycookies").to_lowercase();
            if !looks_like_id(&id) || id.starts_with("com.apple.") {
                continue;
            }
            // Helpers and extensions are named after their app with more after it.
            if known.iter().any(|known| id == *known || id.starts_with(&format!("{known}.")) || known.starts_with(&format!("{id}."))) {
                continue;
            }
            propose(&mut found, item.path(), Certainty::Likely, &format!("No installed app uses this name ({id})"), false);
            if found.len() >= 300 {
                return found;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoint-apps-mac-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_app(apps: &Path, name: &str, id: &str) -> PathBuf {
        let bundle = apps.join(format!("{name}.app"));
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        let plist = format!("<?xml version=\"1.0\"?><plist><dict><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleName</key><string>{name}</string><key>CFBundleShortVersionString</key><string>2.1</string></dict></plist>");
        std::fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
        bundle
    }

    /// An app's own files are found by its identifier and ticked; files only named like it are
    /// found but left for the person; Apple's apps are protected; and files of apps that are gone
    /// are found as orphans.
    #[test]
    fn an_apps_files_are_found_by_its_identifier() {
        let root = sandbox("library");
        let (apps_dir, home) = (root.join("Applications"), root.join("home"));
        let bundle = make_app(&apps_dir, "Sketchpad", "com.example.sketchpad");
        make_app(&apps_dir, "Notes", "com.apple.Notes");
        let library = home.join("Library");
        for path in ["Application Support/com.example.sketchpad/state.db", "Caches/com.example.sketchpad/blob", "Application Support/Sketchpad/old.db", "Application Support/com.gone.oldapp/data", "Application Support/Shared Thing/x"] {
            let file = library.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x").unwrap();
        }
        std::fs::create_dir_all(library.join("Preferences")).unwrap();
        std::fs::write(library.join("Preferences/com.example.sketchpad.plist"), "x").unwrap();
        std::fs::create_dir_all(library.join("Group Containers/ABCDE12345.com.example.sketchpad")).unwrap();

        let apps = bundles_in(&apps_dir, false);
        assert_eq!(apps.len(), 2);
        let sketchpad = apps.iter().find(|app| app.name == "Sketchpad").unwrap();
        assert_eq!((sketchpad.id.as_str(), sketchpad.version.as_str()), ("com.example.sketchpad", "2.1"));
        assert!(apps.iter().find(|app| app.name == "Notes").unwrap().is_protected());

        let found = leftovers(sketchpad, &home);
        let has = |part: &str| found.iter().find(|item| item.path.to_string_lossy().replace('\\', "/").ends_with(part));
        assert!(has("Sketchpad.app").unwrap().ticked_at_first(), "the app itself");
        assert!(has("Application Support/com.example.sketchpad").unwrap().ticked_at_first());
        assert!(has("Preferences/com.example.sketchpad.plist").unwrap().ticked_at_first());
        assert!(has("Caches/com.example.sketchpad").is_some());
        let by_name = has("Application Support/Sketchpad").unwrap();
        assert!(!by_name.ticked_at_first(), "a name alone is never ticked");
        assert!(!has("ABCDE12345.com.example.sketchpad").unwrap().ticked_at_first(), "a shared container isn't ticked");
        assert!(has("Shared Thing").is_none(), "unrelated things aren't proposed");
        assert!(leftovers(apps.iter().find(|app| app.name == "Notes").unwrap(), &home).is_empty());
        let _ = bundle;

        let orphans = orphans(&apps, &home);
        assert_eq!(orphans.len(), 1, "{orphans:?}");
        assert!(orphans[0].path.ends_with("com.gone.oldapp") && !orphans[0].ticked_at_first());
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    /// An identifier that isn't shaped like one ("." or "../../Documents") never names a place,
    /// and a helper's per-computer preferences aren't taken for its app's.
    #[test]
    fn odd_identifiers_name_nothing() {
        let home = std::env::temp_dir().join(format!("waypoint-apps-mac-odd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("Library/Application Support/inside")).unwrap();
        std::fs::create_dir_all(home.join("Library/Preferences/ByHost")).unwrap();
        std::fs::write(home.join("Library/Preferences/ByHost/com.foo.helper.plist"), "x").unwrap();
        std::fs::write(home.join("Library/Preferences/ByHost/com.foo.0A1B-2C3D.plist"), "x").unwrap();
        for id in [".", "..", "../../Documents", "com/../x"] {
            let app = App { name: String::new(), version: String::new(), publisher: String::new(), id: id.into(), location: None, size: None, removal: Removal::Protected(String::new()) };
            let app = App { removal: Removal::PackageManager(String::new()), ..app };
            assert!(leftovers(&app, &home).is_empty(), "{id}");
        }
        let app = App { name: String::new(), version: String::new(), publisher: String::new(), id: "com.foo".into(), location: None, size: None, removal: Removal::PackageManager(String::new()) };
        let found = leftovers(&app, &home);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].path.ends_with("com.foo.0A1B-2C3D.plist"));
        let _ = std::fs::remove_dir_all(&home);
    }
}
