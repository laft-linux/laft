//! Conservative repository provenance captured beside the recipe snapshot.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use crate::{Recipe, RecipeRepo, RepoState, Repos};

/// Captures contributing repositories and checks that their current inputs
/// still render the supplied recipe. Repository changes during evaluation
/// and inputs that no longer evaluate are conservatively dirty.
pub(crate) fn capture_recipe(repos: &Repos, recipe: &Recipe) -> Vec<RepoState> {
    let contributors: Vec<_> = repos
        .repos()
        .iter()
        .filter(|repo| {
            let dir = repo.path.join("recipes").join(recipe.name.as_str());
            recipe.repos.contains(&repo.name)
                || ["package.stav", "options.stav"]
                    .iter()
                    .any(|file| dir.join(file).try_exists().unwrap_or(true))
        })
        .collect();
    let mut states: Vec<_> = contributors.iter().map(|repo| capture(repo)).collect();
    let paths: Vec<_> = repos.repos().iter().map(|repo| &repo.path).collect();
    let matches = Repos::open(&paths)
        .and_then(|current| current.evaluate_with(&recipe.name, &recipe.option_values))
        .is_ok_and(|evaluation| {
            evaluation
                .recipes
                .iter()
                .find(|current| current.variant == recipe.variant)
                == Some(recipe)
        });
    for (repo, state) in contributors.iter().zip(&mut states) {
        if !matches || *state != capture(repo) {
            state.dirty = true;
        }
    }
    states
}

pub(crate) fn capture(repo: &RecipeRepo) -> RepoState {
    let (commit, dirty) = state(&repo.path).unwrap_or((None, true));
    RepoState {
        name: repo.name.clone(),
        commit,
        dirty,
    }
}

fn state(path: &Path) -> Option<(Option<String>, bool)> {
    if run("jj", path, &["root"]).is_some() {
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
    git_state(path)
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
    Some((
        Some(parent),
        !empty || conflict || untracked || !status.stderr.is_empty() || !log.stderr.is_empty(),
    ))
}

fn git_state(path: &Path) -> Option<(Option<String>, bool)> {
    run("git", path, &["rev-parse", "--show-toplevel"])?;
    let head = run("git", path, &["rev-parse", "--verify", "HEAD"])?;
    let commit = commit_id(std::str::from_utf8(&head.stdout).ok()?.trim())?;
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
    let files = run("git", path, &["ls-files", "-v", "-z", "--", ":/"])?;
    // Assume-unchanged entries have lowercase tags, and skip-worktree
    // entries have S tags. Neither lets status establish a clean tree.
    let hidden = files
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .any(|entry| !entry.starts_with(b"H "));
    let merge = run("git", path, &["rev-parse", "--git-path", "MERGE_HEAD"])?;
    let merge_path = std::str::from_utf8(&merge.stdout).ok()?.trim();
    let merging = match fs::symlink_metadata(path.join(merge_path)) {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return None,
    };
    Some((
        Some(commit),
        merging
            || hidden
            || !status.stdout.is_empty()
            || !status.stderr.is_empty()
            || !files.stderr.is_empty()
            || !head.stderr.is_empty(),
    ))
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
    if program == "jj" {
        command.args(["--no-pager", "--color=never"]);
    } else {
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    let output = command.args(args).output().ok()?;
    output.status.success().then_some(output)
}

#[cfg(test)]
#[path = "provenance_tests.rs"]
mod tests;
