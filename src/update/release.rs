//! Which file of a release is this computer's, and whether it may be fetched.

use crate::github::Release;

/// Every download starts with this. Anything else is refused.
pub const FROM: &str = "https://github.com/zahyzahyzahy/waypoint/releases/download/";

/// What to fetch, and what it must turn out to be.
#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub version: String,
    pub address: String,
    pub sha256: String,
    pub size: u64,
}

/// The release file made for a system, by the fixed names `release.yml` gives them. Nothing where
/// no ready-made Waypoint is published.
pub fn file_for(system: &str, processor: &str) -> Option<&'static str> {
    match (system, processor) {
        ("windows", "x86_64") => Some("Waypoint-windows-x64.exe"),
        ("macos", _) => Some("Waypoint-macos.dmg"),
        ("linux", "x86_64") => Some("Waypoint-linux-x64.tar.gz"),
        _ => None,
    }
}

/// The SHA-256 in `sha256:<64 hex digits>`, in small letters.
fn sha256_in(digest: &str) -> Option<String> {
    let hash = digest.strip_prefix("sha256:")?;
    (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
}

/// Finds the file called `name` in a release, refusing one that isn't exactly where Waypoint's
/// releases are kept (`from`, then the release's tag) or that has no checksum to hold it to.
pub fn choose(release: &Release, name: &str, from: &str) -> Result<Download, String> {
    let version = release.tag.trim_start_matches(['v', 'V']);
    let file = release.files.iter().find(|file| file.name == name).ok_or_else(|| format!("Waypoint {version} has no download for this system yet."))?;
    // The whole address is known beforehand, so it's compared whole.
    if file.address != format!("{from}{}/{name}", release.tag) {
        return Err("The download isn't on Waypoint's releases page, so it wasn't fetched.".to_owned());
    }
    let sha256 = file.digest.as_deref().and_then(sha256_in).ok_or("GitHub lists no checksum for the download, so it wasn't fetched.")?;
    Ok(Download { version: version.to_owned(), address: file.address.clone(), sha256, size: file.size })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::ReleaseFile;

    const HASH: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    const NAME: &str = "Waypoint-windows-x64.exe";

    fn release(address: &str, digest: Option<&str>) -> Release {
        let file = |name: &str, address: &str| ReleaseFile { name: name.into(), address: address.into(), digest: digest.map(str::to_owned), size: 7 };
        Release { tag: "v0.4.0".into(), files: vec![file("Waypoint-macos.dmg", "https://example.com/other"), file(NAME, address)] }
    }

    #[test]
    fn each_system_has_its_own_file() {
        assert_eq!(file_for("windows", "x86_64"), Some("Waypoint-windows-x64.exe"));
        assert_eq!(file_for("linux", "x86_64"), Some("Waypoint-linux-x64.tar.gz"));
        // The Mac app runs on both kinds of Mac.
        assert_eq!(file_for("macos", "aarch64"), Some("Waypoint-macos.dmg"));
        assert_eq!(file_for("macos", "x86_64"), Some("Waypoint-macos.dmg"));
    }

    #[test]
    fn systems_nothing_is_published_for_have_none() {
        assert_eq!(file_for("linux", "aarch64"), None);
        assert_eq!(file_for("windows", "aarch64"), None);
        assert_eq!(file_for("freebsd", "x86_64"), None);
    }

    #[test]
    fn the_file_comes_with_its_version_address_and_checksum() {
        let address = format!("{FROM}v0.4.0/{NAME}");
        let chosen = choose(&release(&address, Some(&format!("sha256:{HASH}"))), NAME, FROM).unwrap();
        assert_eq!(chosen, Download { version: "0.4.0".into(), address, sha256: HASH.into(), size: 7 });
    }

    #[test]
    fn addresses_anywhere_else_are_refused() {
        let digest = format!("sha256:{HASH}");
        for address in [
            format!("https://example.com/v0.4.0/{NAME}"),
            format!("http://github.com/zahyzahyzahy/waypoint/releases/download/v0.4.0/{NAME}"),
            format!("https://github.com.example.com/zahyzahyzahy/waypoint/releases/download/v0.4.0/{NAME}"),
            format!("https://github.com/someone/waypoint/releases/download/v0.4.0/{NAME}"),
            format!("{FROM}../../../../someone/else/releases/download/v0.4.0/{NAME}"),
            format!("{FROM}v0.4.0/{NAME}?x=1"),
            format!("{FROM}v0.3.0/{NAME}"),
            String::new(),
        ] {
            let refused = choose(&release(&address, Some(&digest)), NAME, FROM);
            assert!(refused.as_ref().is_err_and(|why| why.contains("isn't on Waypoint's releases page")), "{address}: {refused:?}");
        }
    }

    #[test]
    fn a_file_without_a_checksum_that_can_be_read_is_refused() {
        let address = format!("{FROM}v0.4.0/{NAME}");
        for digest in [None, Some(""), Some("sha512:abcd"), Some("sha256:abcd"), Some(HASH), Some(&*format!("sha256:{}", "z".repeat(64)))] {
            let refused = choose(&release(&address, digest), NAME, FROM);
            assert!(refused.as_ref().is_err_and(|why| why.contains("checksum")), "{digest:?}: {refused:?}");
        }
        assert_eq!(sha256_in(&format!("sha256:{}", HASH.to_uppercase())), Some(HASH.to_owned()));
    }

    #[test]
    fn a_release_without_this_systems_file_says_so() {
        let refused = choose(&Release { tag: "v0.4.0".into(), files: Vec::new() }, NAME, FROM);
        assert!(refused.is_err_and(|why| why.contains("no download for this system")));
    }
}
