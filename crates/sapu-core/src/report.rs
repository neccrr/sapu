//! Analytics report: how the last scan went, how Sapu AI did on it, and
//! training data to make it better.
//!
//! Two files, written only when you ask, and only on this Mac:
//! - `report.html` for you. It shows real file names.
//! - `training.tsv` to share or train with. Names are replaced by stand-ins
//!   ([`Anonymizer`]); app names, common words and file types stay, because
//!   those are what the model learns from.
//!
//! `training.tsv` uses the same columns as `ml/seed.tsv`. Rows with the
//! verdict `?` still need a label; everything that reads the format skips them.

use crate::judge::{human_age, human_size, Action, Category, Judge, Verdict};
use crate::ml::apps::AppStatus;
use crate::ml::features::tokens;
use crate::ml::model::CLASSES;
use crate::ml::{self, Model, Reasoning};
use crate::progress::AreaTime;
use crate::tree::{Node, Tree};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::info;

const MB: u64 = 1_000_000;
/// Rows that need a label, and how many may come from one part of the disk.
const MAX_TO_LABEL: usize = 300;
const MAX_PER_AREA: usize = 25;
/// Rule-labelled rows kept per kind of item.
const MAX_PER_RULE: usize = 60;

pub struct Input<'a> {
    pub tree: &'a Tree,
    pub judge: &'a Judge,
    pub model: Option<&'a Model>,
    /// From [`crate::Progress::area_times`]. Empty if the scan came from the cache.
    pub areas: &'a [AreaTime],
    /// How long the separate iCloud scan took, if there was one.
    pub icloud: Option<Duration>,
}

/// Something the rules don't cover.
struct Gap {
    path: PathBuf,
    kind_dir: bool,
    size: u64,
    files: u64,
    age_days: u64,
    app: Option<AppStatus>,
    /// What Sapu AI showed you, if it was sure enough.
    shown: Option<Verdict>,
    why: Reasoning,
}

struct RuleRow {
    verdict: Verdict,
    path: PathBuf,
    kind_dir: bool,
    size: u64,
    files: u64,
    age_days: u64,
}

#[derive(Default)]
struct RuleSample {
    seen: u64,
    rows: Vec<RuleRow>,
}

#[derive(Default)]
struct Found {
    gaps: Vec<Gap>,
    rules: BTreeMap<&'static str, RuleSample>,
    /// Extension → (files, bytes on disk).
    types: HashMap<String, (u64, u64)>,
}

/// Your choices so far, from `feedback.tsv`.
#[derive(Default)]
struct Choices {
    accepted: usize,
    kept: usize,
    trashed: usize,
}

pub struct Report {
    pub html: String,
    pub training: String,
}

pub fn build(input: &Input) -> Report {
    let feedback = std::fs::read_to_string(ml::feedback_path()).unwrap_or_default();
    build_with(input, &feedback)
}

/// Build the report and save it in its own folder. Returns that folder.
pub fn save(input: &Input) -> std::io::Result<PathBuf> {
    let started = std::time::Instant::now();
    let r = build(input);
    let dir = crate::paths::reports_dir().join(stamp(input.judge.now()));
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("report.html"), &r.html)?;
    std::fs::write(dir.join("training.tsv"), &r.training)?;
    info!(folder = %dir.display(), ms = started.elapsed().as_millis() as u64, "analytics report saved");
    Ok(dir)
}

fn build_with(input: &Input, feedback: &str) -> Report {
    let mut found = Found::default();
    let mut path = input.tree.root_path.clone();
    walk(&input.tree.root, &mut path, input, &mut found);
    count_types(&input.tree.root, &mut found.types);
    let to_label = pick_to_label(&found.gaps, input.judge.home());
    Report {
        training: training_tsv(input.judge.home(), &to_label, &found, feedback),
        html: html(input, &to_label, &found, feedback),
    }
}

fn age_days(judge: &Judge, n: &Node) -> u64 {
    if n.modified == 0 {
        0
    } else {
        judge.now().saturating_sub(n.modified) / 86_400
    }
}

fn walk(node: &Node, path: &mut PathBuf, input: &Input, out: &mut Found) {
    let judge = input.judge;
    for c in &node.children {
        if c.size < MB {
            continue;
        }
        path.push(&*c.name);
        let age_days = age_days(judge, c);
        let descend = match judge.judge(path, c) {
            Some(j) => {
                // An even sample per kind of item, without keeping them all.
                let s = out.rules.entry(j.category.label()).or_default();
                s.seen += 1;
                let slot = if s.rows.len() < MAX_PER_RULE {
                    s.rows.len()
                } else {
                    (s.seen.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize % s.seen as usize
                };
                // iCloud advice is about downloads, not about what's junk.
                if slot < MAX_PER_RULE && j.category != Category::ICloud {
                    let row = RuleRow {
                        verdict: j.verdict,
                        path: path.clone(),
                        kind_dir: c.is_dir(),
                        size: c.size,
                        files: c.files,
                        age_days,
                    };
                    if slot < s.rows.len() {
                        s.rows[slot] = row;
                    } else {
                        s.rows.push(row);
                    }
                }
                j.look_inside || j.action == Action::TrashContents
            }
            None => {
                let shown = input.model.and_then(|m| ml::predict(m, judge, path, c)).map(|j| j.verdict);
                if let Some(m) = input.model {
                    out.gaps.push(Gap {
                        path: path.clone(),
                        kind_dir: c.is_dir(),
                        size: c.size,
                        files: c.files,
                        age_days,
                        app: m.apps.status(path, judge.home()),
                        shown,
                        why: ml::reasoning(m, judge, path, c),
                    });
                }
                shown.is_none()
            }
        };
        if c.is_dir() && descend {
            walk(c, path, input, out);
        }
        path.pop();
    }
}

fn count_types(node: &Node, out: &mut HashMap<String, (u64, u64)>) {
    for c in &node.children {
        if c.is_dir() {
            count_types(c, out);
            continue;
        }
        let ext = Path::new(&*c.name).extension().map(|e| e.to_string_lossy().to_lowercase());
        let ext = ext.filter(|e| e.len() <= 10).unwrap_or_else(|| "(none)".into());
        let e = out.entry(ext).or_default();
        e.0 += 1;
        e.1 += c.size;
    }
}

/// The rows most worth labelling: what the AI showed you, then big items
/// it leaned towards removing without being sure. Spread over the disk, so
/// one big project (or a folder of similar files) doesn't fill the list.
fn pick_to_label<'a>(gaps: &'a [Gap], home: &Path) -> Vec<&'a Gap> {
    let worth = |g: &Gap| -> f32 {
        let keep = g.why.chances.iter().find(|(v, _)| *v == Verdict::Keep).map_or(0.0, |(_, p)| *p);
        (1.0 - keep) * (1.0 + g.size as f32 / MB as f32).ln()
    };
    let mut gaps: Vec<&Gap> = gaps.iter().collect();
    gaps.sort_by(|a, b| b.shown.is_some().cmp(&a.shown.is_some()).then(worth(b).total_cmp(&worth(a))));
    let mut per_area: HashMap<PathBuf, usize> = HashMap::new();
    let mut alike: HashMap<(Option<&Path>, Option<&std::ffi::OsStr>), usize> = HashMap::new();
    gaps.into_iter()
        .filter(|g| {
            let n = alike.entry((g.path.parent(), g.path.extension())).or_default();
            *n += 1;
            g.kind_dir || *n <= 2
        })
        .filter(|g| {
            let rel = g.path.strip_prefix(home).unwrap_or(&g.path);
            let n = per_area.entry(rel.iter().take(2).collect()).or_default();
            *n += 1;
            g.shown.is_some() || *n <= MAX_PER_AREA
        })
        .take(MAX_TO_LABEL)
        .collect()
}

fn choices(feedback: &str) -> Choices {
    let mut c = Choices::default();
    for l in feedback.lines() {
        let cols: Vec<&str> = l.split('\t').collect();
        let ai = cols.get(5).is_some_and(|f| f.split(',').any(|f| f == "ai"));
        match cols[0] {
            "Keep" => c.kept += 1,
            // Things trashed by hand are always recorded as Likely.
            "Likely" if !ai => c.trashed += 1,
            "Safe" | "Likely" | "Review" => c.accepted += 1,
            _ => {}
        }
    }
    c
}

// ── training.tsv ────────────────────────────────────────────────────

/// Replaces names that could be personal with stand-ins like `zzaab`.
/// The same word always gets the same stand-in within one report, so the
/// patterns survive but the words don't.
pub struct Anonymizer {
    known: HashSet<String>,
    /// Your user name, hidden even inside app names.
    owner: Vec<String>,
    stand_ins: HashMap<String, String>,
}

/// Everyday technical words, on top of those in the seed examples.
const COMMON: &str = "node modules src lib libs bin obj dist build builds target out output vendor packages package \
    assets asset static public resources resource images image img media video videos audio fonts icons docs doc \
    content contents data dataset datasets model models weights checkpoints cache caches cached tmp temp log logs \
    test tests spec examples example scripts config configs settings state storage database databases db sql index \
    backup backups archive archives old new copy download downloads upload uploads export exports import installer \
    setup update updates updater release releases debug version versions env venv pycache pytest mypy ruff site \
    python ruby java javascript rust cargo registry npm npx pnpm yarn bun gradle maven docker git github worktrees \
    worktree repos repo branch code projects project workspace workspaces app apps application applications plugin \
    plugins extension extensions addon addons theme themes module service services worker server client web website \
    mobile ios android macos windows linux arm intel universal main master snapshot snapshots session sessions \
    profile profiles user users default local shared common global system library support container containers group \
    screenshot screenshots screen recording recordings movie movies music photos photo pictures documents desktop \
    file files folder untitled readme license manifest metadata thumbnails previews preview crash reports report \
    diagnostics simulator derived runtime frameworks framework headers versions shader gpu blob blobs indexed \
    mp3 mp4 mov mkv avi wav flac m4a aac png jpg jpeg gif webp heic tiff svg psd ai raw pdf docx doc xlsx xls pptx \
    ppt pages numbers key txt md rtf csv tsv json jsonl xml yaml yml toml html css js jsx ts tsx py rb rs go swift \
    java kt cpp hpp zip tar gz tgz rar xz bz iso dmg pkg xip ipa apk jar exe dll so dylib sqlite wal shm vscdb plist \
    onnx pt pth ckpt safetensors gguf bin npy npz parquet h5 pkl ipynb map pack bak part crdownload torrent epub";

/// Folders whose direct children are named after apps.
const NAMED_AFTER_APPS: &[&str] =
    &["Application Support", "Caches", "Containers", "Group Containers", "Logs", "HTTPStorages", "WebKit"];

impl Anonymizer {
    pub fn new(home: &Path) -> Self {
        let mut known: HashSet<String> = COMMON.split_whitespace().map(String::from).collect();
        for path in ml::dataset::seed_paths() {
            known.extend(path.split('/').flat_map(tokens));
        }
        let user = home.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let mut owner = tokens(&user);
        owner.push(user);
        owner.retain(|o| o.chars().count() >= 3);
        Self { known, owner, stand_ins: HashMap::new() }
    }

    fn mentions_owner(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        self.owner.iter().any(|o| text.contains(o))
    }

    fn word(&mut self, word: &str) -> String {
        if self.known.contains(word) && !self.mentions_owner(word) {
            return word.to_string();
        }
        let n = self.stand_ins.len();
        self.stand_ins
            .entry(word.to_string())
            .or_insert_with(|| {
                let (mut n, mut s) = (n, String::new());
                while n > 0 || s.len() < 3 {
                    s.insert(0, (b'a' + (n % 26) as u8) as char);
                    n /= 26;
                }
                format!("zz{s}")
            })
            .clone()
    }

    fn name(&mut self, name: &str) -> String {
        let mut out = String::new();
        let mut run = String::new();
        // The trailing separator flushes the last run.
        for ch in name.chars().chain(['\0']) {
            if ch.is_alphanumeric() {
                run.push(ch);
                continue;
            }
            if !run.is_empty() {
                let words = tokens(&run);
                let has_digit = run.chars().any(|c| c.is_numeric());
                let all_known = !words.is_empty() && words.iter().all(|w| self.known.contains(w));
                let plain = self.known.contains(&run.to_lowercase()) || (all_known && !has_digit);
                if plain && !self.mentions_owner(&run) {
                    out.push_str(&run);
                } else if run.chars().all(|c| c.is_ascii_digit()) {
                    out.extend(run.chars().map(|_| '0'));
                } else if words.is_empty() {
                    out.push('x');
                } else {
                    let words: Vec<String> = words.iter().map(|w| self.word(w)).collect();
                    out.push_str(&words.join("_"));
                }
                run.clear();
            }
            if ch.is_ascii() && !ch.is_ascii_control() {
                out.push(ch);
            } else if ch != '\0' {
                out.push('-');
            }
        }
        out
    }

    /// A path relative to home, with personal names replaced.
    pub fn path(&mut self, rel: &Path) -> String {
        let comps: Vec<String> = rel.iter().map(|c| c.to_string_lossy().to_string()).collect();
        let mut out = Vec::with_capacity(comps.len());
        for (i, c) in comps.iter().enumerate() {
            let named_after_app = match i {
                // `.ollama`, `Library`…
                0 => c.starts_with('.') || c == "Library",
                1 => comps[0] == "Library",
                2 => comps[0] == "Library" && NAMED_AFTER_APPS.contains(&comps[1].as_str()),
                _ => false,
            };
            let odd = c.chars().any(char::is_control);
            out.push(if named_after_app && !odd && !self.mentions_owner(c) { c.clone() } else { self.name(c) });
        }
        out.join("/")
    }
}

fn training_tsv(home: &Path, to_label: &[&Gap], found: &Found, feedback: &str) -> String {
    let mut names = Anonymizer::new(home);
    let mut path = |p: &Path| names.path(p.strip_prefix(home).unwrap_or(p.strip_prefix("/").unwrap_or(p)));
    let kind = |dir: bool| if dir { "dir" } else { "file" };
    let mb = |bytes: u64| bytes as f64 / MB as f64;
    let mut t = String::from(
        "# Sapu training data. Personal names are replaced by stand-ins (zz…); app names,\n\
         # common words and file types are real. Look it over before you share it.\n\
         # verdict\tkind\tpath (relative to home)\tsize_mb\tage_days\tflags\n\
         #\n\
         # ── needs a label: replace ? with Safe, Likely, Review or Keep ──\n\
         # n= is the row's number in report.html, where you can see the real name.\n",
    );
    for (i, g) in to_label.iter().enumerate() {
        let (v, p) = g.why.top();
        let app = match g.app {
            Some(AppStatus::Installed) => ",installed",
            Some(AppStatus::Gone) if g.age_days >= ml::features::LEFTOVER_DAYS => ",gone",
            _ => "",
        };
        let _ = writeln!(
            t,
            "?\t{}\t{}\t{:.1}\t{}\tfiles={},n={},guess={:?}@{p:.2}{app}",
            kind(g.kind_dir),
            path(&g.path),
            mb(g.size),
            g.age_days,
            g.files,
            i + 1,
            v,
        );
    }
    t.push_str("# ── your choices ──\n");
    for l in feedback.lines() {
        let cols: Vec<&str> = l.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }
        let flags = cols.get(5).map(|f| format!("{f},you")).unwrap_or("you".into());
        let rel = path(Path::new(cols[2]));
        let _ = writeln!(t, "{}\t{}\t{rel}\t{}\t{}\t{flags}", cols[0], cols[1], cols[3], cols[4]);
    }
    t.push_str("# ── labelled by the rules (a sample) ──\n");
    for s in found.rules.values() {
        for r in &s.rows {
            let _ = writeln!(
                t,
                "{:?}\t{}\t{}\t{:.1}\t{}\tfiles={},rule",
                r.verdict,
                kind(r.kind_dir),
                path(&r.path),
                mb(r.size),
                r.age_days,
                r.files
            );
        }
    }
    t
}

// ── report.html ─────────────────────────────────────────────────────

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn secs(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else if s < 120.0 {
        format!("{s:.1} s")
    } else {
        format!("{:.0} min", s / 60.0)
    }
}

/// `2026-12-26 14.35.10` (UTC), from seconds since 1970.
fn stamp(t: u64) -> String {
    let (days, s) = ((t / 86_400) as i64, t % 86_400);
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y}-{m:02}-{d:02} {:02}.{:02}.{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Rows are already-escaped HTML cells.
fn table(h: &mut String, head: &[&str], rows: impl IntoIterator<Item = Vec<String>>) {
    h.push_str("<div class=scroll><table><tr>");
    head.iter().for_each(|c| {
        let _ = write!(h, "<th>{c}</th>");
    });
    h.push_str("</tr>");
    for r in rows {
        h.push_str("<tr>");
        r.iter().for_each(|c| {
            let _ = write!(h, "<td>{c}</td>");
        });
        h.push_str("</tr>");
    }
    h.push_str("</table></div>\n");
}

const STYLE: &str = "<!doctype html><html lang=en><meta charset=utf-8>\
<meta name=viewport content='width=device-width'><title>Sapu analytics report</title><style>\
:root{color-scheme:light dark;--bg:#faf9f5;--fg:#29261f;--dim:#6f6a5e;--line:#dedacd}\
@media(prefers-color-scheme:dark){:root{--bg:#262624;--fg:#ece9e0;--dim:#a8a396;--line:#45433e}}\
body{background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,sans-serif;max-width:1000px;margin:40px auto;\
padding:0 20px}h1,h2{font-family:ui-serif,Georgia,serif;font-weight:500}h2{margin-top:44px}\
.dim{color:var(--dim)}.scroll{overflow-x:auto}table{border-collapse:collapse;width:100%;font-size:13.5px}\
th{text-align:left;color:var(--dim);font-weight:500}td,th{padding:6px 14px 6px 0;\
border-bottom:1px solid var(--line);vertical-align:top;overflow-wrap:break-word}th{white-space:nowrap}\
td{font-variant-numeric:tabular-nums}</style>";

fn clues(r: &Reasoning) -> String {
    let list = |v: &[ml::Clue]| {
        v.iter().map(|c| format!("{} ({:.0}%)", esc(&c.text), c.share * 100.0)).collect::<Vec<_>>().join(", ")
    };
    let mut s = format!("For: {}", list(&r.reasons_for));
    if !r.reasons_against.is_empty() {
        let _ = write!(s, "<br><span class=dim>Against: {}</span>", list(&r.reasons_against));
    }
    s
}

fn html(input: &Input, to_label: &[&Gap], found: &Found, feedback: &str) -> String {
    let (tree, st) = (input.tree, &input.tree.stats);
    let home = input.judge.home();
    let show = |p: &Path| {
        esc(&match p.strip_prefix(home) {
            Ok(r) if r.as_os_str().is_empty() => "~".into(),
            Ok(r) => format!("~/{}", r.display()),
            Err(_) => p.display().to_string(),
        })
        .replace('/', "/<wbr>") // long paths wrap between folders
    };
    let mut h = String::from(STYLE);
    let _ = write!(
        h,
        "<h1>Sapu analytics report</h1><p class=dim>{} · {} UTC · made on this Mac, sent nowhere.<br>\
         This page shows real file names. To share data, use training.tsv next to it, where names are replaced.</p>",
        show(&tree.root_path),
        stamp(input.judge.now()),
    );

    // ── the scan ──
    h.push_str("<h2>The scan</h2>");
    let mut rows = vec![
        vec!["Files".into(), count(st.files)],
        vec!["Folders".into(), count(st.dirs)],
        vec!["On disk".into(), human_size(tree.root.size)],
        vec!["Time".into(), format!("{} ({} files per second)", secs(st.elapsed), count(st.files_per_sec() as u64))],
    ];
    if let Some(t) = input.icloud {
        rows.push(vec!["iCloud, scanned separately".into(), secs(t)]);
    }
    rows.push(vec!["Couldn't be read".into(), count(st.errors)]);
    rows.push(vec!["Extra hard links, counted once".into(), count(st.hardlinks_skipped)]);
    if st.cancelled {
        rows.push(vec!["Note".into(), "The scan was stopped early, so this is partial.".into()]);
    }
    table(&mut h, &["", ""], rows);

    h.push_str("<h2>Where the time went</h2>");
    if input.areas.is_empty() {
        h.push_str("<p class=dim>No timings: this scan came from the cache. Rescan, then save the report again.</p>");
    } else {
        h.push_str(
            "<p class=dim>Time spent listing folders, added up over all threads, so it can exceed the scan time. \
             A slowest folder of a second or more usually means macOS was fetching from iCloud or another cloud drive.</p>",
        );
        let total: f64 = input.areas.iter().map(|a| a.time.as_secs_f64()).sum::<f64>().max(1e-9);
        table(
            &mut h,
            &["Area", "Time", "Share", "Slowest folder", "Folders", "Files"],
            input.areas.iter().take(25).map(|a| {
                vec![
                    show(&a.path),
                    secs(a.time),
                    format!("{:.0}%", 100.0 * a.time.as_secs_f64() / total),
                    secs(a.slowest),
                    count(a.dirs),
                    count(a.files),
                ]
            }),
        );
    }

    h.push_str("<h2>What's on the disk</h2>");
    let mut types: Vec<_> = found.types.iter().collect();
    types.sort_by(|a, b| b.1 .1.cmp(&a.1 .1).then(a.0.cmp(b.0)));
    table(
        &mut h,
        &["File type", "Files", "On disk"],
        types.iter().take(20).map(|(e, (n, b))| vec![esc(e), count(*n), human_size(*b)]),
    );

    // ── the AI ──
    h.push_str("<h2>How Sapu AI did</h2>");
    let Some(m) = input.model else {
        h.push_str("<p>Sapu AI was off for this scan.</p></html>");
        return h;
    };
    let mt = &m.metrics;
    let pct = |x: f32| format!("{:.1}%", 100.0 * x);
    let by_rules: u64 = found.rules.values().map(|s| s.seen).sum();
    let shown: Vec<&Gap> = found.gaps.iter().filter(|g| g.shown.is_some()).collect();
    let keep = found.gaps.iter().filter(|g| g.shown.is_none() && g.why.top().0 == Verdict::Keep).count();
    let unsure = found.gaps.len() - shown.len() - keep;
    let you = choices(feedback);
    table(
        &mut h,
        &["Items of 1 MB or more", ""],
        [
            vec!["Decided by a rule".into(), count(by_rules)],
            vec![
                "Suggested by Sapu AI".into(),
                format!("{} ({})", count(shown.len() as u64), human_size(shown.iter().map(|g| g.size).sum())),
            ],
            vec!["Leaned towards removable, but not sure enough to say so".into(), count(unsure as u64)],
            vec!["Thought you should keep".into(), count(keep as u64)],
        ],
    );
    table(
        &mut h,
        &["Training", ""],
        [
            vec![
                "Learned from".into(),
                format!(
                    "{} examples: {} built in, {} from rules on this Mac, {} your choices",
                    count(mt.examples as u64),
                    count(mt.from_seed as u64),
                    count(mt.from_rules as u64),
                    count(mt.from_feedback as u64)
                ),
            ],
            vec!["Right on items held out of training".into(), pct(mt.holdout_accuracy)],
            vec![
                "Confidence correction (temperature)".into(),
                format!(
                    "{:.1}. 1 means none; higher makes it less sure of itself, so it suggests less.",
                    mt.temperature
                ),
            ],
            vec![
                "Right on held-out items labelled by hand".into(),
                if mt.hand_holdout > 0 {
                    format!("{} of {}. This is the number to improve.", pct(mt.hand_accuracy), mt.hand_holdout)
                } else {
                    "no such items in this run".into()
                },
            ],
            vec![
                "Your choices so far".into(),
                format!("{} AI guesses accepted, {} kept, {} trashed by hand", you.accepted, you.kept, you.trashed),
            ],
        ],
    );

    h.push_str("<h2>Mix-ups on held-out items</h2><p class=dim>Each row is the true answer.</p>");
    table(
        &mut h,
        &["", "Said Safe", "Said Likely", "Said Review", "Said Keep"],
        CLASSES.iter().zip(&mt.confusion).map(|(v, r)| {
            std::iter::once(format!("Really {}", v.short())).chain(r.iter().map(|n| count(*n as u64))).collect()
        }),
    );

    h.push_str("<h2>How sure it was</h2><p class=dim>Items the rules don't cover, by confidence.</p>");
    let bands = [(0.0, 0.5), (0.5, 0.7), (0.7, ml::MIN_CONFIDENCE), (ml::MIN_CONFIDENCE, 1.01)];
    table(
        &mut h,
        &["Confidence", "Leaned removable", "Leaned Keep"],
        bands.iter().map(|&(lo, hi)| {
            let n = |keep: bool| {
                let hit = |g: &&Gap| {
                    let (v, p) = g.why.top();
                    p >= lo && p < hi && (v == Verdict::Keep) == keep
                };
                count(found.gaps.iter().filter(hit).count() as u64)
            };
            vec![format!("{:.0} to {:.0}%", lo * 100.0, (hi * 100.0).min(100.0)), n(false), n(true)]
        }),
    );

    if !m.vocab.is_empty() {
        h.push_str("<h2>What it learned</h2><p class=dim>The strongest clues for each answer.</p>");
        table(
            &mut h,
            &["Answer", "Clues"],
            CLASSES.iter().enumerate().map(|(k, v)| {
                let words: Vec<String> = m
                    .top_features(k, 30)
                    .iter()
                    .filter_map(|(f, _)| ml::features::describe(f))
                    .take(12)
                    .map(|w| esc(&w))
                    .collect();
                vec![v.short().into(), words.join(", ")]
            }),
        );
    }

    h.push_str("<h2>Teach it: items worth labelling</h2>");
    let _ = write!(
        h,
        "<p>These {} items would teach Sapu AI the most. Find the row with the same number in training.tsv \
         (the n= flag) and replace its ? with Safe, Likely, Review or Keep. Score Sapu AI on your labels with \
         <code>cargo run --release -p sapu-core --example ml_eval -- training.tsv</code>.</p>",
        to_label.len()
    );
    table(
        &mut h,
        &["n", "Item", "Size", "Changed", "Sapu AI", "Why"],
        to_label.iter().enumerate().map(|(i, g)| {
            let (v, p) = g.why.top();
            let says = match g.shown {
                Some(s) => format!("Suggested: {} ({:.0}%)", s.short(), p * 100.0),
                None => format!("Said nothing. Leans {} ({:.0}%)", v.short(), p * 100.0),
            };
            let age = human_age(g.age_days);
            let when = if g.age_days == 0 { age } else { format!("{age} ago") };
            vec![(i + 1).to_string(), show(&g.path), human_size(g.size), when, says, clues(&g.why)]
        }),
    );
    h.push_str("</html>");
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ml::{apps::Apps, model::TrainConfig};
    use crate::tree::{Kind, ScanStats};

    #[test]
    fn hides_personal_names_only() {
        let mut a = Anonymizer::new(Path::new("/Users/dewi"));
        let mut p = |s: &str| a.path(Path::new(s));
        assert_eq!(p("Library/Application Support/Slack/Code Cache"), "Library/Application Support/Slack/Code Cache");
        assert_eq!(p(".ollama/models"), ".ollama/models");
        assert_eq!(p("Music/node_modules/x.mp3"), "Music/node_modules/x.mp3");
        let secret = p("Documents/Divorce Papers 2024/Budi Santoso.pdf");
        assert!(secret.starts_with("Documents/zz") && secret.ends_with(".pdf"), "{secret}");
        for word in ["ivorce", "udi", "antoso", "2024"] {
            assert!(!secret.contains(word), "{secret}");
        }
        assert_eq!(p("Documents/Divorce Papers 2024/Budi Santoso.pdf"), secret, "same name, same stand-in");
        // Your user name is hidden even where app names are kept.
        assert!(!p("Library/Caches/com.dewi.notes").contains("dewi"));
    }

    #[test]
    fn dates() {
        assert_eq!(stamp(0), "1970-01-01 00.00.00");
        assert_eq!(stamp(1_709_210_096), "2024-02-29 12.34.56");
    }

    #[test]
    fn report_covers_guesses_and_training_rows_parse() {
        let now = 2_000_000_000;
        let home = PathBuf::from("/Users/dewi");
        let judge = Judge::with(home.clone(), now);
        let leaf = |name: &str, mb: u64| Node {
            name: name.into(),
            kind: Kind::Dir,
            size: mb * MB,
            files: 50,
            incomplete: false,
            modified: now - 86_400,
            logical: mb * MB,
            children: vec![],
        };
        let within = |name: &str, children: Vec<Node>| Node {
            size: children.iter().map(|c| c.size).sum(),
            children,
            ..leaf(name, 0)
        };
        let root = within(
            "dewi",
            vec![
                within(
                    "Library",
                    vec![
                        within("Application Support", vec![within("NewApp", vec![leaf("Cache", 300)])]),
                        within("Caches", vec![leaf("com.newapp", 200)]),
                    ],
                ),
                within("Documents", vec![leaf("Skripsi <Rahasia>", 90)]),
            ],
        );
        let tree = Tree { root_path: home.clone(), root, stats: ScanStats::default() };
        let apps = Apps::unknown();
        let ctx = ml::features::Ctx { home: &home, now, apps: &apps };
        let mut model = Model::train(&ml::dataset::seed_examples(&ctx), &TrainConfig::default());
        model.metrics.temperature = 1.0;
        let input = Input { tree: &tree, judge: &judge, model: Some(&model), areas: &[], icloud: None };
        let r = build_with(&input, "Keep\tdir\tDocuments/Skripsi\t90.0\t1\tfiles=5\n");

        assert!(r.html.contains("Suggested: Safe"), "{}", r.html);
        assert!(r.html.contains("<wbr>Skripsi &lt;Rahasia&gt;"), "names are escaped");
        assert!(!r.training.to_lowercase().contains("skripsi") && !r.training.contains("ahasia"), "{}", r.training);
        assert!(r.training.lines().any(|l| l.starts_with('?')), "{}", r.training);

        // Unlabelled rows are ignored; your choice and the rules' rows are read.
        let labelled = r.training.lines().filter(|l| !l.starts_with(['#', '?'])).count();
        assert_eq!(ml::dataset::parse_tsv(&r.training, &home, &ctx, 1.0).len(), labelled);
        assert!(labelled >= 2, "{}", r.training);
    }
}
