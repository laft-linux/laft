//! `laft repo` and `laft view list` and `show`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use laft_core::{Name, Timestamp};
use serde_json::json;

use crate::env::{Env, SyncMode};
use crate::failure::{Failure, exit};
use crate::ui::{self, table};

fn names(texts: &[String]) -> Result<BTreeSet<Name>, Failure> {
    texts
        .iter()
        .map(|n| {
            n.parse()
                .map_err(|e| Failure::new(exit::USAGE, format!("{n}: {e}")))
        })
        .collect()
}

/// `laft repo sync`.
pub(crate) fn sync(env: &Env, wanted: &[String]) -> Result<u8, Failure> {
    let wanted = names(wanted)?;
    env.require_write("repo sync")?;
    env.ui.start("repo sync");
    let discovery = env.discover()?;
    crate::report::emit(&env.ui, discovery.warnings());
    let mut overlays = crate::overlays::url_repos(discovery.overlays());
    if let Some(unknown) = wanted
        .iter()
        .find(|n| !discovery.repos().contains_key(*n) && !overlays.contains_key(*n))
    {
        return Err(Failure::new(
            exit::USAGE,
            format!("no repository or enabled URL overlay {unknown} is configured"),
        ));
    }
    if let Some(disabled) = wanted
        .iter()
        .find(|n| discovery.repos().get(*n).is_some_and(|repo| !repo.enable))
    {
        return Err(Failure::new(
            exit::USAGE,
            format!("repository {disabled} is disabled"),
        ));
    }
    let lock = env.lock("repo sync")?;
    let picked = |name: &Name| wanted.is_empty() || wanted.contains(name);
    let synced = env.indexes_of(discovery.repos(), SyncMode::Always, Some(&lock), &picked)?;
    overlays.retain(|name, _| picked(name));
    let overlays = env.overlay_indexes(&overlays, SyncMode::Always, Some(&lock))?;
    let generations = |indexes: &[crate::env::RepoIndex]| -> Vec<serde_json::Value> {
        indexes
            .iter()
            .map(|r| json!({"repo": r.name, "generation": r.accepted.record.generation}))
            .collect()
    };
    env.ui.event(json!({
        "event": "result",
        "repos": generations(&synced),
        "overlays": generations(&overlays),
    }));
    if !env.ui.json {
        for repo in &synced {
            env.ui.out(format!(
                "{}  generation {}",
                repo.name, repo.accepted.record.generation
            ));
        }
        for overlay in &overlays {
            env.ui.out(format!(
                "overlay {}  generation {}",
                overlay.name, overlay.accepted.record.generation
            ));
        }
    }
    Ok(0)
}

/// `laft repo serve`: serves the local repository read-only over HTTP.
///
/// This never returns: the process serves until it is stopped.
pub(crate) fn serve(env: &Env, listen: Option<&str>) -> Result<u8, Failure> {
    crate::local::Local::of(env.root.path()).refresh()?;
    let root = env.root.path().join("laft/local");
    let server = crate::serve::Serve::bind(&root, listen)?;
    let addr = server.addr();
    if env.ui.json {
        env.ui.doc(serde_json::json!({
            "repo": "local",
            "root": root.display().to_string(),
            "listen": addr.to_string(),
        }));
    } else {
        env.ui
            .note(format!("serving {} on http://{addr}", root.display()));
    }
    server.run(env.ui.quiet);
    Ok(0)
}

/// `laft repo key local`: prints the public key of the local repository.
pub(crate) fn key(env: &Env, repository: &str) -> Result<u8, Failure> {
    if repository != "local" {
        return Err(Failure::new(
            exit::USAGE,
            format!(
                "no key of repository {repository} is kept on this machine; \
                 only `laft repo key local` exists"
            ),
        ));
    }
    let _lock = env.lock("repo key")?;
    let key = crate::local::Local::of(env.root.path()).public_key()?;
    if env.ui.json {
        env.ui
            .doc(serde_json::json!({"repo": "local", "key": key.to_string()}));
    } else {
        env.ui.out(key.to_string());
    }
    Ok(0)
}

/// `laft repo list`.
pub(crate) fn list(env: &Env) -> Result<u8, Failure> {
    let discovery = env.discover()?;
    crate::report::emit(&env.ui, discovery.warnings());
    let fetcher = env.fetcher();
    let state = env.index_state();
    let now = Timestamp::now();
    let mut rows = Vec::new();
    let mut docs = Vec::new();
    for (name, repo) in discovery.repos() {
        let trust = laft_index::Repo {
            name: name.clone(),
            channel: repo.channel.clone(),
            profile: repo.profile.clone(),
            arch: crate::env::ARCH,
            key: repo.key.clone(),
            keys: repo.keys.clone(),
        };
        let mirrors = laft_fetch::Mirrors::new(&repo.url, &repo.mirrors, repo.allow_http)?;
        let request = laft_fetch::SyncRequest {
            repo: &trust,
            mirrors: &mirrors,
            state: &state,
            now,
            allow_expired: true,
        };
        let cached = fetcher.cached(&request);
        let status = match (&cached, repo.enable) {
            (_, false) => "disabled".to_owned(),
            (Ok(c), _) if c.index.expired => "expired".into(),
            (Ok(_), _) => "ok".into(),
            (Err(e), _) if matches!(e.kind(), laft_fetch::ErrorKind::NotFound) => {
                "not synced".into()
            }
            (Err(_), _) => "unusable".into(),
        };
        let index = cached.as_ref().ok().map(|c| &c.index.index);
        let expires = index.map(|i| {
            let left = i.expires.as_secs().saturating_sub(now.as_secs());
            ui::duration(std::time::Duration::from_secs(left))
        });
        docs.push(json!({
            "name": name, "url": repo.url, "channel": repo.channel, "profile": repo.profile,
            "priority": repo.priority,
            "enabled": repo.enable,
            "generation": index.map(|i| i.generation),
            "timestamp": index.map(|i| i.timestamp.to_string()),
            "expires": index.map(|i| i.expires.to_string()),
            "packages": index.map(|i| i.packages.len()),
            "status": status,
        }));
        rows.push(vec![
            name.to_string(),
            repo.channel.to_string(),
            repo.priority.to_string(),
            index.map_or_else(|| "-".into(), |i| i.generation.to_string()),
            index.map_or_else(|| "-".into(), |i| ui::age(i.timestamp, now)),
            expires.unwrap_or_else(|| "-".into()),
            index.map_or_else(|| "-".into(), |i| i.packages.len().to_string()),
            status,
        ]);
    }
    if env.ui.json {
        env.ui.doc(json!({"repos": docs}));
    } else {
        env.ui.out(
            table(
                &[
                    "NAME",
                    "CHANNEL",
                    "PRIO",
                    "GENERATION",
                    "AGE",
                    "EXPIRES",
                    "PKGS",
                    "STATUS",
                ],
                &rows,
            )
            .trim_end(),
        );
    }
    Ok(0)
}

/// `laft repo reset`.
pub(crate) fn reset(env: &Env, name: &str) -> Result<u8, Failure> {
    let name: Name = name
        .parse()
        .map_err(|e| Failure::new(exit::USAGE, format!("{name}: {e}")))?;
    env.require_write("repo reset")?;
    env.ui.start("repo reset");
    let held: Vec<(String, laft_index::IndexState)> = [
        (name.to_string(), env.index_state()),
        (format!("overlay {name}"), env.overlay_state()),
    ]
    .into_iter()
    .filter(|(_, state)| state.holds(&name))
    .collect();
    if held.is_empty() {
        if let Ok(discovery) = env.discover() {
            crate::report::emit(&env.ui, discovery.warnings());
            let overlay = discovery.overlays().get(&name).is_some_and(|overlay| {
                matches!(overlay.source, laft_config::OverlaySource::Url { .. })
            });
            if discovery.repos().contains_key(&name) || overlay {
                env.ui.event(
                    json!({"event": "result", "repo": name, "overlay": overlay, "reset": false}),
                );
                env.ui
                    .note(format!("repo {name} has no accepted records to reset"));
                return Ok(0);
            }
        }
        return Err(Failure::new(
            exit::USAGE,
            format!("nothing to reset: no repository or URL overlay {name} has accepted records"),
        ));
    }
    let subjects: Vec<&str> = held.iter().map(|(subject, _)| subject.as_str()).collect();
    let subjects = subjects.join(" and ");
    env.ui.note(format!(
        "repo reset forgets the accepted index and keys of {subjects}, so the next sync trusts what it finds like a first sync"
    ));
    env.ui.confirm("proceed?")?;
    let _lock = env.lock("repo reset")?;
    for (_, state) in &held {
        state.reset(&name)?;
    }
    let overlay = held
        .iter()
        .any(|(subject, _)| subject.starts_with("overlay "));
    env.ui
        .event(json!({"event": "result", "repo": name, "overlay": overlay, "reset": true}));
    env.ui.note(format!("done        {subjects} was reset"));
    Ok(0)
}

/// `laft view list`.
pub(crate) fn view_list(env: &Env) -> Result<u8, Failure> {
    let loaded = env.load(&|_| Ok(()))?;
    let generation = env.active()?.map(|n| env.generation(n)).transpose()?;
    let mut rows = Vec::new();
    let mut docs = Vec::new();
    for (name, view) in &loaded.config.views {
        let version = generation.as_ref().and_then(|g| g.views.get(name).copied());
        let manifest = version.and_then(|v| env.root.view(name, v).ok());
        let users: Vec<&String> = view.users.iter().collect();
        let groups: Vec<&String> = view.groups.iter().collect();
        docs.push(json!({"name": name, "version": version,
            "packages": manifest.as_ref().map(|m| m.packages.len()),
            "users": users, "groups": groups}));
        rows.push(vec![
            name.to_string(),
            version.map_or_else(|| "-".into(), |v| v.to_string()),
            manifest
                .as_ref()
                .map_or_else(|| "-".into(), |m| m.packages.len().to_string()),
            view.users.iter().cloned().collect::<Vec<_>>().join(","),
            view.groups.iter().cloned().collect::<Vec<_>>().join(","),
        ]);
    }
    if env.ui.json {
        env.ui.doc(json!({"views": docs}));
    } else {
        env.ui
            .out(table(&["VIEW", "VERSION", "PKGS", "USERS", "GROUPS"], &rows).trim_end());
    }
    Ok(0)
}

/// `laft view show`.
pub(crate) fn view_show(env: &Env, name: &str) -> Result<u8, Failure> {
    let name: Name = name
        .parse()
        .map_err(|e| Failure::new(exit::USAGE, format!("{name}: {e}")))?;
    let generation = env
        .active()?
        .map(|n| env.generation(n))
        .transpose()?
        .ok_or_else(|| Failure::general("no generation is active"))?;
    let version = generation.views.get(&name).ok_or_else(|| {
        Failure::general(format!(
            "view {name} is not in generation {}",
            generation.generation
        ))
    })?;
    let view = env.root.view(&name, *version)?;
    if env.ui.json {
        env.ui
            .doc(serde_json::to_value(&view).map_err(Failure::general)?);
        return Ok(0);
    }
    let system: std::collections::BTreeMap<&Name, &laft_store::PackageRecord> =
        generation.packages.iter().map(|p| (&p.name, p)).collect();
    let mut out = String::new();
    let _ = writeln!(out, "view        {name}@{version}");
    let _ = writeln!(out, "created     {}", ui::local_time(view.created));
    let _ = writeln!(out, "packages    {}", view.packages.len());
    let _ = writeln!(out, "users       {}", view.users.join(", "));
    let _ = writeln!(out, "groups      {}", view.groups.join(", "));
    for (group, member) in &view.alternatives {
        let _ = writeln!(out, "alternative {group} = {member}");
    }
    let differing: Vec<Vec<String>> = view
        .packages
        .iter()
        .filter(|p| system.get(&p.name).is_none_or(|s| s.id != p.id))
        .map(|p| {
            let in_system = system
                .get(&p.name)
                .map_or_else(|| "-".into(), |s| format!("{}-r{}", s.version, s.rev));
            vec![
                p.name.to_string(),
                format!("{}-r{}", p.version, p.rev),
                in_system,
            ]
        })
        .collect();
    if !differing.is_empty() {
        out.push('\n');
        out.push_str(&table(&["PACKAGE", "VIEW", "SYSTEM"], &differing));
    }
    env.ui.out(out.trim_end());
    Ok(0)
}
