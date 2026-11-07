//! Remote storage against real servers. These need test servers running on this computer, so
//! they're run by hand: start them as `docs/remote-test-servers.md` says, then
//! `cargo test --release remote::tests -- --ignored --test-threads=1`.
//! Every server is a throwaway one with test-only sign-ins; nothing real is touched.

use std::fs;
use std::path::{Path, PathBuf};

use super::*;

fn servers() -> Vec<(Profile, &'static str)> {
    // ssh asks the built app for passwords; this test program can't answer it.
    let app = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join(if cfg!(windows) { "waypoint.exe" } else { "waypoint" });
    unsafe { std::env::set_var("WAYPOINT_ASKPASS_PROGRAM", app) };
    let mut sftp = Profile::new(Kind::Sftp);
    sftp.name = "test-sftp".into();
    sftp.host = "127.0.0.1".into();
    sftp.port = 2222;
    sftp.user = "tester".into();
    sftp.start = "/upload".into();
    let mut ftp = Profile::new(Kind::Ftp);
    ftp.name = "test-ftp".into();
    ftp.host = "127.0.0.1".into();
    ftp.port = 2121;
    ftp.user = "tester".into();
    // The test server has no TLS: plain FTP, chosen on purpose here.
    ftp.secure = false;
    let mut webdav = Profile::new(Kind::WebDav);
    webdav.name = "test-webdav".into();
    webdav.host = "127.0.0.1".into();
    webdav.port = 8088;
    webdav.user = "tester".into();
    webdav.secure = false;
    let mut s3 = Profile::new(Kind::S3);
    s3.name = "test-s3".into();
    s3.host = "127.0.0.1".into();
    s3.port = 8333;
    s3.user = "tester".into();
    s3.start = "waypoint-test".into();
    s3.secure = false;
    vec![(sftp, "testpass"), (ftp, "testpass"), (webdav, "testpass"), (s3, "testpass123")]
}

fn local_sandbox(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("waypoint-remote-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn names(provider: &dyn Provider, dir: &str) -> Vec<String> {
    let mut names: Vec<String> = provider.list(dir).unwrap().into_iter().map(|item| item.name).collect();
    names.sort();
    names
}

/// Each kind of server: folders, uploads that never replace, downloads, renames, removal.
#[test]
#[ignore = "needs the test servers"]
fn every_kind_of_server_does_the_basics_safely() {
    for (profile, secret) in servers() {
        let kind = profile.summary();
        let provider = provider_for(&profile, Some(secret.into()));
        let base = server_path(&profile, &format!("/waypoint-check-{}", std::process::id()));
        let local = local_sandbox(&profile.name);
        let file = local.join("hello world.txt");
        fs::write(&file, "hello from waypoint").unwrap();

        provider.make_folder(&base).unwrap_or_else(|e| panic!("{kind}: make folder: {e}"));
        let target = join(&base, "hello world.txt");
        provider.upload(&file, &target, &mut |_| true).unwrap_or_else(|e| panic!("{kind}: upload: {e}"));
        assert_eq!(names(provider.as_ref(), &base), ["hello world.txt"], "{kind}: listed, with no temporary file left");
        let listed = provider.list(&base).unwrap().remove(0);
        assert_eq!(listed.size, 19, "{kind}");
        assert!(!listed.is_dir, "{kind}");

        fs::write(&file, "something else").unwrap();
        assert!(provider.upload(&file, &target, &mut |_| true).is_err(), "{kind}: an upload never replaces");

        let back = local.join("back.txt");
        provider.download(&target, &back, 19, &mut |_| true).unwrap_or_else(|e| panic!("{kind}: download: {e}"));
        assert_eq!(fs::read_to_string(&back).unwrap(), "hello from waypoint", "{kind}: the first upload is what's there");

        let renamed = join(&base, "renamed.txt");
        provider.rename(&target, &renamed).unwrap_or_else(|e| panic!("{kind}: rename: {e}"));
        assert_eq!(names(provider.as_ref(), &base), ["renamed.txt"], "{kind}");
        assert!(provider.stat(&renamed).unwrap().is_some(), "{kind}: found by stat");
        assert!(provider.stat(&target).unwrap().is_none(), "{kind}: the old name is gone");

        transfer_round_trip(&profile, secret, &local);

        provider.remove(&renamed, false).unwrap_or_else(|e| panic!("{kind}: remove file: {e}"));
        transfer::delete(&place_of(&profile.name, &base[server_path(&profile, "/").trim_end_matches('/').len()..])).unwrap_or_else(|e| panic!("{kind}: remove folder: {e}"));
        let top = server_path(&profile, "/");
        assert!(!names(provider.as_ref(), &top).contains(&format!("waypoint-check-{}", std::process::id())), "{kind}: cleaned up");
        let _ = fs::remove_dir_all(&local);
    }
}

/// A folder up to the server and back through the transfer layer, keeping names free.
fn transfer_round_trip(profile: &Profile, secret: &str, local: &Path) {
    set_profiles(&servers().into_iter().map(|(profile, _)| profile).collect::<Vec<_>>());
    set_secret(&Profile { remember: false, ..profile.clone() }, secret).unwrap();
    let kind = profile.summary();
    let folder = local.join("album");
    fs::create_dir_all(folder.join("inner")).unwrap();
    fs::write(folder.join("one.txt"), "1").unwrap();
    fs::write(folder.join("inner").join("two.txt"), "22").unwrap();
    let dest = place_of(&profile.name, &format!("/waypoint-check-{}", std::process::id()));
    let mut bytes = 0;
    let up = transfer::copy(&folder, &dest, None, false, &mut |more, _| {
        bytes += more;
        true
    })
    .unwrap_or_else(|e| panic!("{kind}: folder up: {e}"));
    assert_eq!(title(&up), "album", "{kind}");
    assert!(bytes >= 3, "{kind}: progress was told ({bytes})");
    let again = transfer::copy(&folder, &dest, None, false, &mut |_, _| true).unwrap();
    assert_ne!(again, up, "{kind}: a second copy gets a copy name");
    assert!(transfer::measure(&up) >= 3, "{kind}");

    let down_to = local.join("down");
    fs::create_dir_all(&down_to).unwrap();
    let down = transfer::copy(&up, &down_to, None, true, &mut |_, _| true).unwrap_or_else(|e| panic!("{kind}: folder down: {e}"));
    assert_eq!(fs::read_to_string(down.join("inner").join("two.txt")).unwrap(), "22", "{kind}");
    assert!(crate::fsops::find_leftovers(&down_to).is_empty(), "{kind}: no partial files left");

    let made = make_folder(&dest, "new folder").unwrap_or_else(|e| panic!("{kind}: new folder: {e}"));
    assert!(make_folder(&dest, "new folder").is_err(), "{kind}: never twice");
    let moved = rename(&made, "renamed folder").unwrap_or_else(|e| panic!("{kind}: rename folder: {e}"));
    assert_eq!(title(&moved), "renamed folder", "{kind}");
    for place in [&up, &again, &moved] {
        transfer::delete(place).unwrap_or_else(|e| panic!("{kind}: delete {}: {e}", place.display()));
    }
}

/// A wrong password is said plainly, for every kind.
#[test]
#[ignore = "needs the test servers"]
fn a_wrong_password_is_said_plainly() {
    for (profile, _) in servers() {
        let error = test(&profile, Some("not the password".into())).unwrap_err();
        assert!(error.contains("refused the sign-in") || error.contains("secret key") || error.contains("access key"), "{}: {error}", profile.summary());
    }
}

/// Names and places that could reach somewhere other than what's shown are refused, and
/// connection details that could be taken as something else are too.
#[test]
fn odd_names_hosts_and_places_are_refused() {
    for bad in ["", ".", "..", "a/b", r"a\b", "x\0y", "line\nbreak"] {
        assert!(!plain_name(bad), "{bad:?}");
    }
    assert!(plain_name("report (final).pdf"));
    assert_eq!(split(Path::new("remote:Work/a/../b")), None);
    assert_eq!(split(Path::new("remote:Work/a/./b")), Some(("Work".into(), "/a/b".into())));
    let mut profile = Profile::new(Kind::Sftp);
    profile.name = "Work".into();
    for host in ["-oProxyCommand=calc", "evil.com/x", "a@b.com", "host name", "https://x"] {
        profile.host = host.into();
        assert!(profile.problem().is_some(), "{host}");
    }
    for host in ["files.example.com", "192.168.1.20", "[::1]", "nas_box"] {
        profile.host = host.into();
        assert!(profile.problem().is_none(), "{host}");
    }
    profile.user = "-x".into();
    assert!(profile.problem().is_some());
    assert_eq!(curl::quoted("a\nb\r\"c\\"), r#"a\nb\r\"c\\"#);
}

/// A folder can't be moved or copied into itself on a server.
#[test]
fn a_remote_folder_never_goes_inside_itself() {
    let source = Path::new("remote:Work/photos");
    let inside = Path::new("remote:Work/photos/2026");
    let mut ticks = |_, _: &str| true;
    assert!(transfer::copy(source, inside, None, false, &mut ticks).unwrap_err().contains("inside itself"));
    assert!(transfer::move_within(source, inside, None).unwrap().unwrap_err().contains("inside itself"));
    assert!(transfer::move_within(source, Path::new("remote:Other/x"), None).is_none(), "another connection is copied, not renamed");
    assert!(transfer::delete(Path::new("remote:Work")).unwrap_err().contains("top of a connection"));
}
