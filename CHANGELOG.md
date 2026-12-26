# Changelog

## Unreleased
- **Sapu AI, better and more honest.** On a held-out test set of items the rules don't cover
  it is right 88.4% of the time (was 80.0%) and finds 54% of what can go (was 43%), with the
  same 1 wrong "Keep" item flagged. Run `cargo run --release -p sapu-core --example ml_eval`
  to reproduce.
  - Spots data left behind by apps you removed (`~/Library/Application Support/Evernote`
    with no Evernote installed). Always shown as Review, never ticked for you.
  - "85% sure" now means it: confidence is calibrated on held-out data.
  - The training report's accuracy holds out whole folders, and also shows accuracy on
    hand-labelled items only, the part that matters.
  - Learns more app data that must stay (databases, cookies, profiles, IndexedDB).
  - Only your latest choice per item counts, and accepting an AI guess counts less than a
    choice you made yourself. `feedback.tsv` is tidied once it's mostly repeats.
  - New signals: the folder an item sits in, and how many files a folder holds.
  - Inside a git project (worktrees included), an AI guess is only ever Review, never Safe.
    Before, a folder of your own work called `modules` could pass for `node_modules`.
  - 48 more hand-labelled examples, from checking it against a real Mac: your own work that
    shares a word with junk, app add-ons, agent worktrees, and caches and logs in more places.
- **iCloud no longer holds up a scan.** Sapu shows everything else first and adds iCloud when
  it's done; what you've ticked and where you're browsing stay put. Prefer to wait for it?
  Choose "with everything else" in the iCloud tab. In the terminal, `--no-icloud` leaves it out.
- **Analytics report** (Recommendations tab, or `sapu report`): where the scan spent its time,
  how Sapu AI did on your files, and which items would teach it the most. Next to it is
  `training.tsv`, with personal names replaced, to label and score with
  `cargo run --release -p sapu-core --example ml_eval -- training.tsv`. Both stay on your Mac.
- **Sapu AI's reasoning.** Open it under any AI guess in Recommendations, or hover its badge in
  Browse: the chance of each answer, and the clues for and against.
- A macOS guide, [`macos/README.md`](macos/README.md): install and first launch, Full Disk
  Access, data locations, iCloud, building Sapu.app (including universal builds), test
  options and how releases are made.
- `Sapu.command` and `scripts/bundle-macos.sh` are now executable after a fresh clone.
- Optional Developer ID signing and notarization. The release workflow signs, notarizes
  and staples Sapu.app (and signs and notarizes `sapu`) once the signing secrets are set,
  so a signed release opens with a normal double-click. `SIGN_IDENTITY=…
  ./scripts/bundle-macos.sh` signs a local build. Without secrets nothing changes.
- **SwiftUI shell (preview)**, `SapuShell.app`: a native window over `sapu-core` through the
  new `sapu-ffi` crate (UniFFI). It covers Browse, Recommendations, Largest files, Safety
  (protected list, History, Undo, data) and Logs. It cleans with exactly the same rules as
  Sapu.app:
  - Move to Trash for recommendations and single items;
  - Remove Download, Download Now, and Delete from iCloud with per-item consent;
  - Protect and Mark as Keep.
  Releases include it (universal, and signed and notarized when the secrets are set). Build
  it yourself with `./macos/build-shell.sh`. CI builds it on every pull request.
- The release workflow no longer fails with "Permission denied" on the bundle step.
- SapuShell uses Liquid Glass on macOS 26, throughout the controls layer:
  - floating glass path bar, filter chips, action bar and status pills that morph in and out
    (`GlassEffectContainer`, `glassEffectID`);
  - tinted, interactive glass for chips and pills; glass buttons; soft scroll edges;
  - a glass detail card for the selected item, and a glass scanning card with live counters.
  Lists stay plain for readability. Reduce Transparency gets solid panels, older macOS gets a
  material, and `SAPU_NO_GLASS=1` turns glass off.
- **SapuShell has the treemap** beside the list in Browse, laid out by the same code as Sapu.app.
  Click a tile to select it, double-click to open it, right-click for actions.
- SapuShell scans a folder given on the command line, like Sapu.app.
- `scripts/perf-macos.sh` and a Performance workflow measure both apps (scan speed, launch to
  scan done, memory, idle CPU, glass on or off, sizes); see `docs/performance.md`.
- CI uploads Sapu.app and SapuShell.app (Apple Silicon) as downloadable artifacts on every run.

## 0.10.0
- **Instant start:** the last scan is cached (`~/Library/Caches/sapu/scans/`) and shown
  immediately while a fresh scan runs in the background. Nothing can be cleaned until the
  fresh scan is done. ⌘R now refreshes in the background too.
- **Clear data layout** following macOS conventions: `Application Support/sapu/ai/` and
  `safety/`, `Caches/sapu/`, `Logs/sapu/` (rotated at 10 MB). Old files move automatically.
- "Data on this Mac" in the Safety tab, and `sapu data [--clear-cache]`.
- Bundle ID is now `io.github.neccrr.sapu`.
- **UI cleanup:**
  - one type scale, with no text below 11.5 pt;
  - the same Open Folder / Rescan / Logs buttons on every tab;
  - Browse has its own path row;
  - click the column headers to sort (this replaces the Sort menu);
  - "Keep" badges no longer clutter the file list;
  - recommendation cards drop the repeated verdict badge;
  - sizes and buttons line up in Recommendations and iCloud;
  - Delete… in iCloud is quieter;
  - a tidier Safety tab, with a table for "Data on this Mac" and clearer Undo;
  - status bar hints change with the tab;
  - emoji icons that rendered as odd glyphs are gone.

## 0.9.0
- **iCloud delete with consent.** Items in iCloud can now be deleted, but only after an
  explicit "I understand" in a dedicated dialog (or typing `delete` in the terminal).
  The core refuses iCloud deletes without consent, never deletes whole iCloud containers,
  and automatic cleaning never touches iCloud.
- GitHub-ready: README with screenshots, MIT license, CI (fmt, clippy, tests on macOS),
  release workflow that builds a universal Sapu.app, issue templates.

## 0.8.1
- Fix: window opened blank on macOS (the blur layer was drawn over the content).
  The blur is now placed behind the content and is opt-in (`SAPU_GLASS=1`).
- Fewer, better AI guesses: confidence ≥ 85%, at most 40 per list.

## 0.8.0
- Logging everywhere, and a 📜 Logs window (⌘L) with filters, search, copy.
- Crashes are logged with file and line.

## 0.7.0
- Claude-inspired look: warm palette, serif headings, glass cards, smooth motion,
  follows Light/Dark.
- iCloud tab: downloaded vs cloud-only, "Remove download" (keeps it in iCloud), "Download".

## 0.6.0
- Failsafes: write-ahead journal + Undo, re-check before deleting, your protected list,
  warnings for folders containing git repos or Photos libraries, background cleaning
  with Stop, extra confirmation for risky batches.

## 0.5.0
- Sapu AI: an on-device classifier (logistic regression over path features) trained
  from rules, a labelled seed set and your feedback.

## 0.4.0
- Judgement system (Safe / Likely / Review / Keep) and cleanup recommendations.

## 0.3.0
- Window app (egui) with a list and a squarified treemap.

## 0.2.0
- Parallel tree scanner, terminal explorer, structured logging.

## 0.1.0
- First skeleton: scanner, cleanup rules, CLI.
