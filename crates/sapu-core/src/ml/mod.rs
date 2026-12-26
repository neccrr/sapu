//! Sapu's own model: a small classifier that learns which files are safe to
//! remove, trained on this Mac from rules, a hand-labelled seed set and your
//! feedback. No network, no LLM.
//!
//! Pipeline: [`features`] (path → sparse vector) → [`model`] (logistic
//! regression) → [`dataset`] (where labels come from). [`predict`] turns a
//! prediction into a [`Judgement`] for items the rules don't recognise.

pub mod apps;
pub mod dataset;
pub mod features;
pub mod model;

pub use dataset::{feedback_path, model_path, record_accepted_guess, record_feedback};
pub use model::{Metrics, Model};

use crate::judge::{Action, Category, Judge, Judgement, Source, Verdict};
use crate::tree::{Node, Tree};
use features::Ctx;
use model::{argmax, CLASSES};
use std::path::Path;
use tracing::info;

/// Minimum confidence before the model's opinion is shown at all.
pub const MIN_CONFIDENCE: f32 = 0.85;

/// Train on seed + your scan (via the rules) + your feedback, then save.
pub fn train(tree: &Tree, judge: &Judge) -> Model {
    train_with(tree, judge, apps::Apps::scan(judge.home()))
}

/// [`train`] with a given set of installed apps (tests, evaluation).
pub fn train_with(tree: &Tree, judge: &Judge, apps: apps::Apps) -> Model {
    if let Err(e) = dataset::compact_feedback() {
        tracing::warn!(error = %e, "could not tidy feedback file");
    }
    let ctx = Ctx { home: judge.home(), now: judge.now(), apps: &apps };
    let seed = dataset::seed_examples(&ctx);
    let rules = dataset::distill(tree, judge, &ctx);
    let feedback = dataset::feedback_examples(&ctx);
    let (n_seed, n_rules, n_feedback) = (seed.len(), rules.len(), feedback.len());

    let mut all = seed;
    all.extend(rules);
    all.extend(feedback);

    let mut model = Model::train(&all, &model::TrainConfig::default());
    model.metrics.from_seed = n_seed;
    model.metrics.from_rules = n_rules;
    model.metrics.from_feedback = n_feedback;
    model.apps = apps;
    info!(
        examples = model.metrics.examples,
        seed = n_seed,
        rules = n_rules,
        feedback = n_feedback,
        holdout_accuracy = model.metrics.holdout_accuracy,
        hand_accuracy = model.metrics.hand_accuracy,
        temperature = model.metrics.temperature,
        ms = model.metrics.train_ms,
        "model trained"
    );
    if let Err(e) = model.save(&model_path()) {
        tracing::warn!(error = %e, "could not save model");
    }
    model
}

pub fn load() -> Option<Model> {
    let mut m = Model::load(&model_path()).ok()?;
    if let Some(home) = dirs::home_dir() {
        m.apps = apps::Apps::scan(&home);
    }
    Some(m)
}

/// Folders that hold an app's whole data (`~/Library/Application Support/Slack`).
/// The model may suggest things *inside* them (Slack's Cache), never the folder itself.
fn is_app_data_root(path: &Path, home: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(home) else { return false };
    let comps: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    let containers =
        ["Application Support", "Containers", "Group Containers", "Preferences", "Saved Application State"];
    comps.len() <= 3
        && comps.first().is_some_and(|c| c == "Library")
        && comps.get(1).is_some_and(|c| containers.contains(&c.as_str()))
}

/// Is this inside a project under version control? `.git` is a folder in a
/// normal clone and a file in a git worktree (what coding agents create).
fn in_git_project(path: &Path, home: &Path) -> bool {
    path.ancestors().skip(1).take_while(|p| *p != home && p.starts_with(home)).any(|p| p.join(".git").exists())
}

/// The model's verdict for an item, if it's confident enough.
/// Never returns Keep (that's the rules' job) and never acts on its own.
///
/// Guards against confident-but-wrong calls:
/// - app data folders themselves are off-limits (look inside them instead),
///   unless their app is gone, and then only ever as Review;
/// - the evidence must include something about the item itself (its name or
///   file type), not just where it lives, so "it's in Application Support"
///   alone can never justify deleting something;
/// - inside a git project it's only ever Review: a folder called `modules`
///   may be packages, or it may be your work.
pub fn predict(model: &Model, judge: &Judge, path: &Path, node: &Node) -> Option<Judgement> {
    let ctx = Ctx { home: judge.home(), now: judge.now(), apps: &model.apps };
    let f = features::extract(path, node, &ctx);
    let leftover = f.iter().any(|ft| ft.name == "app:gone");
    let app_root = is_app_data_root(path, judge.home());
    if app_root && !leftover {
        return None;
    }
    let p = model.predict(&f);
    let k = argmax(&p);
    let mut verdict = CLASSES[k];
    if verdict == Verdict::Keep || p[k] < MIN_CONFIDENCE {
        return None;
    }
    let evidence = model.explain(&f, k);
    let about_itself =
        evidence.iter().take(4).any(|(n, _)| n.starts_with("name:") || n.starts_with("ext:") || *n == "app:gone");
    if !about_itself {
        return None;
    }
    // A whole app's data is a personal call, even when the app is gone.
    if app_root {
        verdict = Verdict::Review;
    }
    let reasons: Vec<String> = evidence.into_iter().filter_map(|(name, _)| features::describe(name)).take(3).collect();
    let because = if reasons.is_empty() { String::new() } else { format!(": {}", reasons.join(", ")) };
    let in_project = in_git_project(path, judge.home());
    if in_project {
        verdict = Verdict::Review;
    }
    let caution = if in_project { " It's inside a git project, so check it isn't your own work." } else { "" };
    Some(Judgement {
        verdict,
        category: Category::AiGuess,
        reason: format!("Sapu AI is {:.0}% sure{because}.{caution}", (p[k] * 100.0).min(99.0)),
        action: Action::TrashItem,
        look_inside: false,
        source: Source::Model { confidence: p[k] },
    })
}

/// Why the model leans the way it does, for showing next to an AI guess.
#[derive(Debug, Clone)]
pub struct Reasoning {
    /// Chance per verdict, in the order of [`CLASSES`].
    pub chances: [(Verdict, f32); 4],
    /// What speaks for the top verdict, strongest first.
    pub reasons_for: Vec<Clue>,
    /// What speaks against it, strongest first.
    pub reasons_against: Vec<Clue>,
}

#[derive(Debug, Clone)]
pub struct Clue {
    pub text: String,
    /// Share of all the evidence, for and against (0–1).
    pub share: f32,
}

impl Reasoning {
    pub fn top(&self) -> (Verdict, f32) {
        self.chances.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((Verdict::Keep, 0.0))
    }
}

/// The model's full reasoning about an item, whether or not it's sure
/// enough to suggest it.
pub fn reasoning(model: &Model, judge: &Judge, path: &Path, node: &Node) -> Reasoning {
    let f = features::extract(path, node, &Ctx { home: judge.home(), now: judge.now(), apps: &model.apps });
    let p = model.predict(&f);
    let clues = model.contributions(&f, argmax(&p));
    let total: f32 = clues.iter().map(|(_, c)| c.abs()).sum::<f32>().max(f32::MIN_POSITIVE);
    let pick = |sign: f32| -> Vec<Clue> {
        let mut v: Vec<Clue> = clues
            .iter()
            .filter(|(_, c)| c * sign > 0.0)
            .filter_map(|(name, c)| Some(Clue { text: features::describe(name)?, share: c.abs() / total }))
            .filter(|c| c.share >= 0.02)
            .collect();
        v.sort_by(|a, b| b.share.total_cmp(&a.share));
        v.truncate(5);
        v
    };
    Reasoning {
        chances: std::array::from_fn(|k| (CLASSES[k], p[k])),
        reasons_for: pick(1.0),
        reasons_against: pick(-1.0),
    }
}

/// Rules first; the model only fills the gaps.
pub fn judge_with(judge: &Judge, model: Option<&Model>, path: &Path, node: &Node) -> Option<Judgement> {
    judge.judge(path, node).or_else(|| model.and_then(|m| predict(m, judge, path, node)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::Kind;

    fn node(name: &str, kind: Kind, mb: u64, age_days: u64, now: u64) -> Node {
        Node {
            name: name.into(),
            kind,
            size: mb * 1_000_000,
            files: 50,
            incomplete: false,
            modified: now - age_days * 86_400,
            logical: mb * 1_000_000,
            children: vec![],
        }
    }

    #[test]
    fn learns_from_seed_and_generalises() {
        let now = 2_000_000_000;
        let home = std::path::PathBuf::from("/Users/test");
        let judge = Judge::with(home.clone(), now);
        let apps = apps::Apps::unknown();
        let ctx = Ctx { home: &home, now, apps: &apps };
        let model = Model::train(&dataset::seed_examples(&ctx), &model::TrainConfig::default());

        // An app the seed never mentions, hiding a cache the same way.
        let p = home.join("Library/Application Support/SomeNewChatApp/Cache");
        let jd = predict(&model, &judge, &p, &node("Cache", Kind::Dir, 300, 2, now));
        assert_eq!(jd.as_ref().map(|j| j.verdict), Some(Verdict::Safe), "{jd:?}");

        // The app's own data folder is never suggested, however confident.
        let p = home.join("Library/Application Support/SomeNewChatApp");
        assert!(predict(&model, &judge, &p, &node("SomeNewChatApp", Kind::Dir, 900, 2, now)).is_none());

        // Your own work can share a word with junk (`node_modules`).
        let p = home.join("Documents/code/book/chapters/modules");
        let jd = predict(&model, &judge, &p, &node("modules", Kind::Dir, 300, 60, now));
        assert!(jd.is_none(), "{jd:?}");

        // A recent document should not be suggested.
        let p = home.join("Documents/Lab notes.docx");
        assert!(predict(&model, &judge, &p, &node("Lab notes.docx", Kind::File, 2, 3, now)).is_none());
    }

    #[test]
    fn inside_a_git_project_is_only_ever_review() {
        let now = 2_000_000_000;
        let dir = std::env::temp_dir().join(format!("sapu-ml-git-{}", std::process::id()));
        let item = dir.join("work/book/Cache");
        std::fs::create_dir_all(&item).unwrap();
        let judge = Judge::with(dir.clone(), now);
        let home = judge.home().to_path_buf();
        let apps = apps::Apps::unknown();
        let ctx = Ctx { home: &home, now, apps: &apps };
        let mut model = Model::train(&dataset::seed_examples(&ctx), &model::TrainConfig::default());
        model.metrics.temperature = 1.0; // this test is about the guard, not calibration

        let item = home.join("work/book/Cache");
        let n = node("Cache", Kind::Dir, 300, 60, now);
        assert_eq!(predict(&model, &judge, &item, &n).map(|j| j.verdict), Some(Verdict::Safe));

        // A worktree's `.git` is a file, not a folder.
        std::fs::write(home.join("work/book/.git"), "gitdir: /elsewhere\n").unwrap();
        let jd = predict(&model, &judge, &item, &n).unwrap();
        assert_eq!(jd.verdict, Verdict::Review);
        assert!(jd.reason.contains("git project"), "{}", jd.reason);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
