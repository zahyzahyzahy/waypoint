# Testing Waypoint on a Mac (for Claude on the Mac)

These are instructions for Claude Code running on the person's Mac. The goal is to run Waypoint's
self-checks, the linter and the Mac build on real macOS, try the app briefly, and push a report back
to GitHub so the work on Windows can fix whatever turned up. Report; don't fix, unless asked.

## Ground rules

- Work only in the clone and in the system temporary folder. Never point Waypoint, a test or a
  script at the person's own files (Home, Documents, Desktop, Downloads, iCloud).
- Push only to the branch `mac-test-results`, never to `main`.
- Don't change source files. If a fix is obvious, describe it in the report with the file and line.
- Don't install anything beyond Apple's command line tools and the Rust tools (rustup). Ask first if
  either is missing.
- Commands that run longer than a couple of minutes (the first build takes several) are fine; let
  them finish.

## 1. Get the code

```sh
git clone https://github.com/zahyzahyzahy/waypoint.git ~/waypoint-test
cd ~/waypoint-test
```

The repository is private, so this needs the person's GitHub sign-in (`gh auth login`, or their
SSH key). If it's already cloned, `git fetch && git checkout main && git pull` instead.
Write down the commit being tested: `git log --oneline -1`.

## 2. Check the tools

```sh
xcode-select -p          # Apple's command line tools
cargo --version          # Rust; if missing: ask, then install from https://rustup.rs
sw_vers; uname -m        # macOS version and chip, for the report
```

## 3. The latest GitHub Actions run

The build on GitHub has failed on macOS before, and nobody on the Windows side could see why. If `gh`
works here:

```sh
gh run list --limit 5
gh run view <id of the latest run> --log-failed | tail -200
```

Put what failed (job, step, error lines) in the report.

## 4. Self-checks

```sh
cargo test --release 2>&1 | tee /tmp/waypoint-test.txt
```

Every test makes its own folders under the system temporary folder and removes them. Expect about
315 to pass and about 10 to be ignored. For each failure, copy its name and the panic message
(`grep -A15 "panicked" /tmp/waypoint-test.txt`). Then run each failing test on its own, twice, to
tell a steady failure from a flaky one:

```sh
cargo test --release <test name> -- --nocapture
```

Two ignored tests are worth running here, because they exercise Mac-only code (FSEvents, and the
speed of big folders):

```sh
cargo test --release -- --ignored --nocapture the_watcher_names_the_listed_folder speed_on_a_huge_folder index_speed
```

The speed tests print timings; copy them into the report. (Windows, for comparison: 100,000 items
read and sorted in about 0.2 s, re-sorted by size in about 0.06 s, grouped by date in about 0.09 s;
a million names indexed in about 0.7 s, searches 5 to 65 ms.)

## 5. Linter and build

```sh
cargo clippy --all-targets --release 2>&1 | grep -E "^(warning|error)" -A8
sh build-macos.sh 2>&1 | tail -30
```

The build makes `Waypoint.app` (for both Apple Silicon and Intel) in the clone. Note any warning or
error.

## 6. A short look at the app

Make a scratch folder with harmless files and open Waypoint on that, never on the person's folders:

```sh
mkdir -p /tmp/waypoint-scratch/Photos /tmp/waypoint-scratch/Docs
for n in 1 2 3; do echo "note $n" > "/tmp/waypoint-scratch/Docs/note $n.txt"; done
echo '{"a": [1, 2, 3]}' > /tmp/waypoint-scratch/Docs/data.json
./Waypoint.app/Contents/MacOS/waypoint /tmp/waypoint-scratch &
sleep 8
screencapture -x /tmp/waypoint-shot.png     # may ask for Screen Recording permission; skip if refused
kill %1
```

Look at the picture (if there is one) and say whether the window drew properly: the sidebar, the
list of the scratch folder, sharp text. If the person is there, also ask them to go through
`Mac test list.md` by hand, and note what they report.

## 7. Write the report and push it

Write `test-reports/mac-<date>.md` with:

1. The commit tested, macOS version, chip, Rust version.
2. GitHub Actions: what the latest run says for macOS (or that `gh` wasn't available).
3. Self-checks: passed, failed, ignored counts; each failure with its message, whether it repeats,
   and your best guess at the cause (file and line), especially anything that behaves differently
   on a Mac: names that differ only in case (APFS ignores case), `/var` being a link to
   `/private/var`, file times, FSEvents timing, permissions, the Trash.
4. Speed numbers from the ignored tests.
5. Linter output, and whether `build-macos.sh` worked.
6. What the app looked like, and anything the person found by hand.

Then:

```sh
git checkout -b mac-test-results 2>/dev/null || git checkout mac-test-results
mkdir -p test-reports
git add test-reports/
git commit -m "Mac test report, $(date +%Y-%m-%d)"
git push -u origin mac-test-results
```

Commit only the report: not `Waypoint.app`, `target/` or anything from `/tmp`. Finish by telling the
person the branch was pushed and summarising the failures in a few lines.
