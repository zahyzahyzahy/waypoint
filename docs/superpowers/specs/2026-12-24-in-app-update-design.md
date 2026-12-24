# In-app update: download, check and install a newer Waypoint from the status bar

## Why

Waypoint already asks GitHub at start whether a newer release is out and says so in the status bar,
but clicking the note only opens the download page. The owner and their testers then download the
file, drag it to Applications (or replace the `.exe`) and, on a Mac, go through "Open Anyway" again.
The owner wants Waypoint to fetch and install its own new version. (The reason is the builder's
reading, which the owner did not correct.)

## Goals

- Clicking the status-bar note downloads the new version, checks it and, after a second click,
  swaps it in and reopens Waypoint.
- Works on macOS (replaces `Waypoint.app` where it sits), Windows and Linux (replaces the program file).
- A failed or interrupted update leaves the version that was running in place and working.

## Non-goals

- No update on its own: nothing downloads and nothing restarts without a click.
- No signing key of Waypoint's own. The check proves the file is the one GitHub lists for the
  release, not who built it. The owner was told and accepted this.
- No notarisation, no installer, no delta updates, no choosing a version, no going back to an older one.
- No new setting. "Check for updates" stays the one switch; with it off there is no note and so no update.

## Anti-goals

- Leaving the user with no runnable Waypoint.
- Installing a file whose SHA-256 does not match, or one fetched from an address outside GitHub.
- Restarting while a copy, move or transfer is running.
- A new network library. Waypoint talks to the network through the system's `curl` (`src/remote/curl.rs`)
  and has its own SHA-256 (`src/hashing.rs`); the update uses both.

## How it works today

- `src/update.rs`: `check` asks `crate::github::latest_release(REPO)` once per start, on a thread;
  `available()` gives the newer version; `open_downloads()` opens the releases page.
- `src/ui/bars.rs` (the status bar): draws "Waypoint X is out" when `available()` is set and
  `settings.check_updates` is on.
- `.github/workflows/release.yml` publishes three files per release, with fixed names:
  `Waypoint-macos.dmg`, `Waypoint-windows-x64.exe`, `Waypoint-linux-x64.tar.gz`. GitHub's API lists a
  `digest` (`sha256:<hex>`) and a `browser_download_url` for each.
- `build-macos.sh` makes a universal `Waypoint.app`, signed ad hoc, inside the disk image.

## Approaches

1. **In-process swap with the system's tools (picked).** Waypoint downloads with `curl`, checks the
   SHA-256, unpacks with what the system has (`hdiutil` on a Mac, Waypoint's own archive code or `tar`
   on Linux, nothing on Windows), moves the running version aside, moves the new one in, starts it
   and quits. No new dependency, fits how the app already works, and every step can be undone.
2. **A helper script or second program that swaps after Waypoint quits.** The usual answer when a
   running program can't be replaced. Not needed: a running `.exe` on Windows can be renamed, and on
   macOS and Linux a running program's files can be moved. More moving parts for nothing.
3. **An updater library (Sparkle, `self_update`).** Brings a network stack and, for Sparkle, a signing
   and appcast setup the project does not have. Works against "no network library".

The owner approved approach 1 as part of the design.

## The design

### What the user sees (status bar)

| State | The note | Click |
|---|---|---|
| Newer version found | `Waypoint 0.4.0 is out. Update` | starts the download |
| Downloading | `Updating to 0.4.0… 42%` | nothing (or stops it, builder's call) |
| Ready | `Restart to update` | swaps and reopens |
| Failed | what went wrong, in plain words | tries again |
| Can't update here | `Waypoint 0.4.0 is out` | opens the download page, as today |

Hover text explains each state. The wording above is the builder's and may be tightened to match
the rest of the app.

### Rules

- **Which file:** the release asset with this platform's fixed name. Its address must start with
  `https://github.com/zahyzahyzahy/waypoint/releases/download/`; anything else is refused.
  The version and digest come from the same API answer as the check.
- **Check:** the downloaded file's SHA-256 must equal the asset's `digest`. No digest, or a mismatch:
  stop, delete the file, say so. On a Mac, also run `codesign --verify --deep` on the new app before
  the swap.
- **Where it downloads:** a folder of Waypoint's own in the system's cache or temp place, cleaned
  when the update finishes or fails, and on the next start.
- **Can it update here?** Decided before offering "Update": the running program's folder must be
  writable, and on a Mac the program must be inside a `.app` that is not on a read-only volume and
  not translocated (a path under `/AppTranslocation/`). A build run from `target/` counts as
  "can't update here". If not, the note behaves as today.
- **The swap:**
  - macOS: mount the disk image without showing it (`hdiutil attach -nobrowse -readonly`), copy
    `Waypoint.app` next to the installed one under a temporary name (`ditto`), detach, rename the
    installed app aside, rename the new one in.
  - Windows: rename the running `.exe` aside (`waypoint.exe.old`), move the new one to its name.
  - Linux: take `Waypoint/waypoint` out of the archive, rename over the running program after
    moving the old one aside; keep it executable.
  - If any step fails, put the old one back and report it.
- **Restart:** start the new version (on a Mac with `open -n` on the app), then quit. The new
  version is told, by an argument, which old copy to remove; it removes it once it is running. If the
  new version cannot be started, the old one is renamed back and keeps running.
- **Blocked while busy:** "Restart to update" does nothing but say why while a copy, move or
  transfer is in progress.
- **Other Waypoint windows** (`src/instances.rs`): the builder reads how instances work and makes
  sure a second running copy is not broken by the swap; at least, say in the hover text that other
  windows keep the old version until reopened.

### Testing

- Unit tests, written first, for everything that can be decided without a network or a real
  install: picking the asset by platform, refusing addresses outside GitHub, reading the digest,
  the can-update-here decision, the state changes, and the swap-and-put-back steps on a temporary
  folder with stand-in files.
- A real swap is tried on the platform at hand using a local stand-in for the release (a file and
  a digest), not by publishing anything.
- What cannot be tried is written down as not verified.

## Left to the builder

- The module layout (extending `src/update.rs` or splitting it), names, and exact wording.
- Whether a click during the download stops it.
- How the old copy is named and removed.
- README: the "Download" section says the download is left to you; it should say what is true after this.
