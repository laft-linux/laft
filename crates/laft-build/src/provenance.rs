//! Conservative repository provenance captured beside the recipe snapshot.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use crate::{Recipe, RecipeRepo, RepoState, Repos};

/// Repository state held across reevaluation and copying of recipe inputs.
pub(crate) struct RecipeCapture<'a> {
    repos: &'a Repos,
    contributors: Vec<&'a RecipeRepo>,
    states: Vec<RepoState>,
    warned: Vec<bool>,
}

impl RecipeCapture<'_> {
    /// Captures state after copying and conservatively marks observed changes.
    pub(crate) fn finish(mut self) -> Vec<RepoState> {
        for ((repo, state), warned) in self
            .contributors
            .iter()
            .zip(&mut self.states)
            .zip(&mut self.warned)
        {
            if self.repos.overlay_identity(&repo.name).is_none() && *state != capture(repo, warned)
            {
                state.dirty = true;
            }
        }
        self.states
    }
}

/// Captures contributing repositories before checking that their current
/// inputs still render the supplied recipe. Finish only after copying inputs.
pub(crate) fn capture_recipe<'a>(repos: &'a Repos, recipe: &Recipe) -> RecipeCapture<'a> {
    let merged = repos
        .replacement(&recipe.name)
        .is_ok_and(|winner| winner.is_none());
    let contributors: Vec<_> = repos
        .repos()
        .iter()
        .filter(|repo| {
            recipe.repos.contains(&repo.name)
                || (merged && {
                    let dir = repo.path.join("recipes").join(recipe.name.as_str());
                    ["package.stav", "options.stav"]
                        .iter()
                        .any(|file| dir.join(file).try_exists().unwrap_or(true))
                })
        })
        .collect();
    let mut warned = vec![false; contributors.len()];
    let mut states: Vec<_> = contributors
        .iter()
        .zip(&mut warned)
        .map(|(repo, warned)| {
            if let Some(identity) = repos.overlay_identity(&repo.name) {
                let overlay = recipe.recipe_inputs.and(*identity);
                RepoState {
                    name: repo.name.clone(),
                    commit: None,
                    dirty: overlay.is_none(),
                    overlay,
                }
            } else {
                capture(repo, warned)
            }
        })
        .collect();
    let matches = repos
        .reopen()
        .and_then(|current| current.evaluate_with(&recipe.name, &recipe.option_values))
        .is_ok_and(|evaluation| {
            evaluation
                .recipes
                .iter()
                .find(|current| current.variant == recipe.variant)
                == Some(recipe)
        });
    if !matches {
        for state in &mut states {
            state.dirty = true;
        }
    }
    RecipeCapture {
        repos,
        contributors,
        states,
        warned,
    }
}

fn capture(repo: &RecipeRepo, warned: &mut bool) -> RepoState {
    let mut warning = None;
    let (commit, dirty) = state(&repo.path, &mut warning).unwrap_or((None, true));
    if let Some(cause) = warning.filter(|_| !*warned) {
        eprintln!(
            "warning: recipe repository {} is marked dirty: {cause}",
            repo.name
        );
        *warned = true;
    }
    RepoState {
        name: repo.name.clone(),
        commit,
        dirty,
        overlay: None,
    }
}

fn state(path: &Path, warning: &mut Option<&'static str>) -> Option<(Option<String>, bool)> {
    if run("jj", path, &["--ignore-working-copy", "root"]).is_some() {
        return jj_state(path);
    }
    // Broken or inaccessible jj metadata must not expose a colocated Git
    // checkout as an apparently clean alternative.
    if path
        .ancestors()
        .any(|dir| match fs::symlink_metadata(dir.join(".jj")) {
            Ok(_) => true,
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        })
    {
        return None;
    }
    git_state(path, warning)
}

fn jj_state(path: &Path) -> Option<(Option<String>, bool)> {
    let status = run("jj", path, &["status"])?;
    let status_text = std::str::from_utf8(&status.stdout).ok()?;
    // Untracked paths remain outside @ when automatic tracking is disabled.
    let untracked = status_text.lines().any(|line| line.starts_with("? "));
    let log = run(
        "jj",
        path,
        &[
            "--ignore-working-copy",
            "log",
            "--no-graph",
            "-r",
            "@",
            "-T",
            "parents.map(|p| p.commit_id()).join(\"\\n\") ++ \"\\n\" ++ empty ++ \"\\n\" ++ conflict ++ \"\\n\"",
        ],
    )?;
    let text = std::str::from_utf8(&log.stdout).ok()?;
    let mut fields: Vec<&str> = text.lines().collect();
    let conflict = boolean(fields.pop()?)?;
    let empty = boolean(fields.pop()?)?;
    let [parent] = fields.as_slice() else {
        return Some((None, true));
    };
    let parent = commit_id(parent)?;
    Some((Some(parent), !empty || conflict || untracked))
}

fn git_state(path: &Path, warning: &mut Option<&'static str>) -> Option<(Option<String>, bool)> {
    *warning = Some("cannot verify Git provenance during repository discovery");
    run("git", path, &["rev-parse", "--show-toplevel"])?;
    *warning = Some("cannot verify Git provenance during HEAD verification");
    let head = run("git", path, &["rev-parse", "--verify", "HEAD"])?;
    let commit = commit_id(std::str::from_utf8(&head.stdout).ok()?.trim())?;
    *warning = Some("cannot verify Git provenance during configuration inspection");
    let config = run("git", path, &["config", "--null", "--list"])?;
    let filters = config.stdout.split(|byte| *byte == 0).any(|entry| {
        let mut fields = entry.splitn(2, |byte| *byte == b'\n');
        let key = fields.next().unwrap_or_default();
        key.starts_with(b"filter.")
            && (key.ends_with(b".clean") || key.ends_with(b".process"))
            && fields.next().is_none_or(|value| !value.is_empty())
    });
    if filters {
        *warning = Some("a nonempty Git clean/process filter is configured");
        return Some((Some(commit), true));
    }
    *warning = Some("cannot verify Git provenance during index inspection");
    let files = run(
        "git",
        path,
        &["ls-files", "--stage", "-v", "-z", "--", ":/"],
    )?;
    // Assume-unchanged entries have lowercase tags, and skip-worktree
    // entries have S tags. Neither lets status establish a clean tree.
    let hidden = files
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .any(|entry| !entry.starts_with(b"H "));
    // Status can recurse into submodules with their own executable filters.
    let submodules = files.stdout.split(|byte| *byte == 0).any(|entry| {
        entry
            .get(2..)
            .is_some_and(|mode| mode.starts_with(b"160000 "))
    });
    if hidden || submodules {
        *warning = submodules.then_some("the Git index contains a submodule (gitlink)");
        return Some((Some(commit), true));
    }
    *warning = Some("cannot verify Git provenance during working-tree status inspection");
    let status = run(
        "git",
        path,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )?;
    *warning = Some("cannot verify Git provenance during merge-state inspection");
    let merge = run("git", path, &["rev-parse", "--git-path", "MERGE_HEAD"])?;
    let merge_path = std::str::from_utf8(&merge.stdout).ok()?.trim();
    let merging = match fs::symlink_metadata(path.join(merge_path)) {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return None,
    };
    *warning = None;
    Some((Some(commit), merging || !status.stdout.is_empty()))
}

fn boolean(value: &str) -> Option<bool> {
    match value {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn commit_id(value: &str) -> Option<String> {
    (matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| value.to_owned())
}

fn run(program: &str, path: &Path, args: &[&str]) -> Option<Output> {
    let mut command = Command::new(program);
    command.current_dir(path);
    for (name, _) in std::env::vars_os() {
        if name == "JJ_CONFIG" || name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    if program == "jj" {
        // Override both accepted keys. fsmonitor.backend controls current Jujutsu.
        command.args([
            "--no-pager",
            "--color=never",
            "--config",
            "core.fsmonitor=none",
            "--config",
            "fsmonitor.backend=none",
            "--config",
            "signing.behavior=drop",
        ]);
    } else {
        command
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=false",
            ])
            .env("GIT_OPTIONAL_LOCKS", "0");
    }
    let output = command.args(args).output().ok()?;
    output.status.success().then_some(output)
}

#[cfg(test)]
#[path = "provenance_tests.rs"]
mod tests;
