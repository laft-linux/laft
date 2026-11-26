use std::fs::{self, File};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use laft_core::Blake3Hash;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Result, corrupt, io};
use crate::root::to_json;
use crate::{Error, Generation, Lock, fault, fsx};

const MAX_RECORD: u64 = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Redaction {
    format: u32,
    mode: u32,
    staged: Option<Staged>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Staged {
    config: Value,
    generation: Value,
}

impl Lock {
    /// Redacts the saved configuration of every numbered generation in place.
    ///
    /// The callback must remove confidential values from the supplied JSON and
    /// be safe to repeat. The resulting configuration is written as canonical
    /// JSON, and `gen.json` receives its hash without changing its format.
    /// Directory inodes are preserved, including those used by mounted aliases.
    ///
    /// Consistent records with a canonical configuration and sealed
    /// permissions are checked read-only first. The callback can run while
    /// their directory is public. If it leaves the configuration unchanged,
    /// nothing is rewritten. If it changes the configuration or fails, it is
    /// called again after durably restricting the configuration inode to
    /// mode `0600`. Other configurations are restricted before the callback
    /// runs. The callback must not depend on permissions or invocation count.
    ///
    /// A private durable record allows this method to resume after a crash
    /// between the two file replacements, before attempting the read-only
    /// check. Only a successfully repaired generation regains its original
    /// directory permissions. Directory traversal remains available throughout
    /// repair, including after a crash. Existing `accounts.json` files retain
    /// their content and are restricted to `0600`.
    /// Call this after transaction recovery and before deciding an apply is a
    /// no-op. An interrupted call is resumed by calling this method again.
    ///
    /// # Errors
    ///
    /// Fails on unreadable or malformed records, inconsistent configuration
    /// hashes, callback errors, or filesystem errors. Generation failures name
    /// the generation, and callback failures also name its `config.json` path.
    /// Before returning a generation failure, every configuration not yet
    /// migrated and its account record are durably restricted to `0600`,
    /// including hardlinked aliases. Unsafe configuration and account symlinks
    /// are removed without following them.
    /// Cleanup continues after individual filesystem failures and reports them
    /// along with the original error. Previously migrated generations and
    /// access to every generation's `usr` tree are preserved.
    /// Repair the named record and retry, or remove an unwanted generation
    /// with `laft gens rm` before retrying.
    ///
    /// ```no_run
    /// let root = laft_store::Root::default();
    /// let lock = root.lock("apply")?;
    /// lock.recover()?;
    /// lock.redact_generation_configs(|config| {
    ///     // Use the configuration schema to remove confidential fields.
    ///     config.as_object_mut().map(|object| object.remove("private"));
    ///     Ok(())
    /// })?;
    /// # Ok::<(), laft_store::Error>(())
    /// ```
    pub fn redact_generation_configs(
        &self,
        mut redact: impl FnMut(&mut Value) -> Result<()>,
    ) -> Result<()> {
        let state_dir = self.root().state_dir().join("config-redaction");
        fsx::ensure_dir(&state_dir, 0o700)?;
        if fs::symlink_metadata(&state_dir)
            .map_err(io(&state_dir))?
            .mode()
            & 0o7777
            != 0o700
        {
            fsx::set_mode(&state_dir, 0o700)?;
        }
        fsx::sync_dir(&state_dir)?;
        fsx::sync_dir(&self.root().state_dir())?;
        let mut numbers = self.root().generations()?.into_iter();
        while let Some(number) = numbers.next() {
            if let Err(error) = self.redact_generation(number, &state_dir, &mut redact) {
                let mut cleanup_errors = Vec::new();
                let failed = Some(number);
                #[cfg(test)]
                let failed = if matches!(error, Error::Injected(_)) {
                    None
                } else {
                    failed
                };
                for pending in failed.into_iter().chain(numbers) {
                    let dir = self.root().gen_dir(pending);
                    for record in ["config.json", "accounts.json"] {
                        if let Err(error) = restrict_pending_record(&dir, record) {
                            cleanup_errors.push(format!("generation {pending}: {error}"));
                        }
                    }
                }
                #[cfg(test)]
                if matches!(error, Error::Injected(_)) {
                    return Err(error);
                }
                let mut message = format!("generation {number}: {error}");
                if !cleanup_errors.is_empty() {
                    message.push_str("\nCould not restrict remaining private records:\n");
                    message.push_str(&cleanup_errors.join("\n"));
                }
                return Err(Error::Invalid(message));
            }
        }
        Ok(())
    }

    fn redact_generation(
        &self,
        number: u64,
        state_dir: &Path,
        redact: &mut impl FnMut(&mut Value) -> Result<()>,
    ) -> Result<()> {
        let dir = self.root().gen_dir(number);
        let state_path = state_dir.join(format!("{number}.json"));
        if already_redacted(&dir, &state_path, number, redact).unwrap_or(false) {
            return Ok(());
        }
        remove_temp(&state_dir.join(format!(".{number}.json.tmp")))?;
        fsx::sync_dir(state_dir)?;
        if !path_exists(&state_path)? {
            let state = Redaction {
                format: 1,
                mode: fs::symlink_metadata(&dir).map_err(io(&dir))?.mode() & 0o7777,
                staged: None,
            };
            fsx::write_atomic(&state_path, &to_json(&state_path, &state)?, 0o600)?;
        }
        let config_path = dir.join("config.json");
        let config_private = secure_record(&config_path, false);
        let mode = fs::symlink_metadata(&dir).map_err(io(&dir))?.mode() & 0o7777;
        fsx::set_mode(&dir, mode | 0o200)?;
        if config_private.is_err() {
            restrict_unsafe_record(&config_path)?;
        }
        fault::point("redact.restricted")?;
        fsx::sync_dir(&dir)?;
        fault::point("redact.private")?;
        secure_accounts(&dir.join("accounts.json"))?;
        remove_temp(&dir.join(".config.json.tmp"))?;
        remove_temp(&dir.join(".gen.json.tmp"))?;
        fsx::sync_dir(&dir)?;
        config_private?;

        let mut state: Redaction = parse_record(&state_path)?;
        if state.format != 1 {
            return Err(corrupt(&state_path, "unsupported redaction record format"));
        }
        if state.mode & !0o555 != 0 {
            return Err(corrupt(
                &state_path,
                "original directory mode is not sealed",
            ));
        }
        let generation_path = dir.join("gen.json");
        if state.staged.is_none() {
            let mut generation: Value = parse_record(&generation_path)?;
            let record = validate_generation(&generation_path, &generation, number)?;
            let bytes = fsx::read_regular(&config_path, MAX_RECORD).map_err(io(&config_path))?;
            let mut config: Value =
                serde_json::from_slice(&bytes).map_err(|e| corrupt(&config_path, e))?;
            if record.config.hash != Blake3Hash::of(&bytes) {
                return Err(corrupt(
                    &config_path,
                    "configuration hash does not match gen.json",
                ));
            }
            redact(&mut config).map_err(|error| callback_error(&config_path, error))?;
            let hash = Blake3Hash::of(&config_json(&config_path, &config)?);
            let config_record = generation
                .get_mut("config")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| {
                    corrupt(&generation_path, "configuration record is not an object")
                })?;
            config_record.insert("hash".into(), Value::String(hash.to_string()));
            state.staged = Some(Staged { config, generation });
            let bytes = serde_json::to_vec(&state).map_err(|e| corrupt(&state_path, e))?;
            if bytes.len() as u64 > MAX_RECORD {
                return Err(corrupt(&state_path, "redaction record is too large"));
            }
            fsx::write_atomic(&state_path, &bytes, 0o600)?;
        }
        fault::point("redact.staged")?;
        let staged = state
            .staged
            .as_ref()
            .ok_or_else(|| corrupt(&state_path, "missing staged records"))?;
        let record = validate_generation(&state_path, &staged.generation, number)?;
        let config = config_json(&config_path, &staged.config)?;
        if record.config.hash != Blake3Hash::of(&config) {
            return Err(corrupt(
                &state_path,
                "staged configuration hash does not match",
            ));
        }
        fsx::write_atomic(&config_path, &config, 0o600)?;
        fault::point("redact.config")?;
        fsx::write_atomic(
            &generation_path,
            &to_json(&generation_path, &staged.generation)?,
            0o444,
        )?;
        fault::point("redact.generation")?;
        fsx::set_mode(&config_path, 0o444)?;
        File::open(&config_path)
            .and_then(|file| file.sync_all())
            .map_err(io(&config_path))?;
        fsx::set_mode(&dir, state.mode)?;
        fault::point("redact.restored")?;
        fsx::sync_dir(&dir)?;
        fault::point("redact.sealed")?;
        fs::remove_file(&state_path).map_err(io(&state_path))?;
        fsx::sync_dir(state_dir)?;
        fault::point("redact.complete")
    }
}

fn already_redacted(
    dir: &Path,
    state_path: &Path,
    number: u64,
    redact: &mut impl FnMut(&mut Value) -> Result<()>,
) -> Result<bool> {
    if path_exists(state_path)?
        || path_exists(&state_path.with_file_name(format!(".{number}.json.tmp")))?
        || path_exists(&dir.join(".config.json.tmp"))?
        || path_exists(&dir.join(".gen.json.tmp"))?
    {
        return Ok(false);
    }
    let metadata = fs::symlink_metadata(dir).map_err(io(dir))?;
    if !metadata.is_dir() || metadata.mode() & 0o7777 & !0o555 != 0 {
        return Ok(false);
    }
    let config_path = dir.join("config.json");
    let generation_path = dir.join("gen.json");
    for path in [&config_path, &generation_path] {
        let metadata = fs::symlink_metadata(path).map_err(io(path))?;
        if !metadata.is_file() || metadata.mode() & 0o7777 != 0o444 {
            return Ok(false);
        }
    }
    let accounts_path = dir.join("accounts.json");
    if path_exists(&accounts_path)? {
        let metadata = fs::symlink_metadata(&accounts_path).map_err(io(&accounts_path))?;
        if !metadata.is_file() || metadata.mode() & 0o7777 != 0o600 {
            return Ok(false);
        }
    }
    let generation: Value = parse_record(&generation_path)?;
    let record = validate_generation(&generation_path, &generation, number)?;
    let bytes = fsx::read_regular(&config_path, MAX_RECORD).map_err(io(&config_path))?;
    let config: Value = serde_json::from_slice(&bytes).map_err(|e| corrupt(&config_path, e))?;
    if record.config.hash != Blake3Hash::of(&bytes) || config_json(&config_path, &config)? != bytes
    {
        return Ok(false);
    }
    let mut redacted = config.clone();
    redact(&mut redacted).map_err(|error| callback_error(&config_path, error))?;
    Ok(config_json(&config_path, &redacted)? == bytes)
}

fn callback_error(path: &Path, error: Error) -> Error {
    #[cfg(test)]
    if matches!(error, Error::Injected(_)) {
        return error;
    }
    corrupt(path, error)
}

fn restrict_pending_record(dir: &Path, record: &str) -> Result<()> {
    use rustix::fs::{Mode, OFlags};

    let path = dir.join(record);
    let result = secure_record(&path, true);
    if result.is_ok() {
        return result;
    }
    let metadata = fs::symlink_metadata(&path).map_err(io(&path))?;
    if metadata.is_file() {
        return result;
    }
    if metadata.is_dir() {
        return restrict_unsafe_record(&path);
    }
    let fd = rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY,
        Mode::empty(),
    )
    .map_err(io(dir))?;
    let directory = File::from(fd);
    let mode = directory.metadata().map_err(io(dir))?.mode() & 0o7777;
    directory
        .set_permissions(fs::Permissions::from_mode(mode | 0o200))
        .map_err(io(dir))?;
    let restricted = restrict_unsafe_record(&path);
    let restored = directory
        .set_permissions(fs::Permissions::from_mode(mode))
        .and_then(|()| directory.sync_all())
        .map_err(io(dir));
    restricted.and(restored)
}

fn path_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(path)(e)),
    }
}

fn config_json(path: &Path, config: &Value) -> Result<Vec<u8>> {
    laft_core::to_config_json(config).map_err(|e| corrupt(path, e))
}

fn parse_record<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fsx::read_regular(path, MAX_RECORD).map_err(io(path))?;
    serde_json::from_slice(&bytes).map_err(|e| corrupt(path, e))
}

fn validate_generation(path: &Path, value: &Value, number: u64) -> Result<Generation> {
    let generation: Generation =
        serde_json::from_value(value.clone()).map_err(|e| corrupt(path, e))?;
    if !matches!(generation.format, 1 | 2) || generation.generation != number {
        return Err(corrupt(path, "unsupported format or wrong generation"));
    }
    Ok(generation)
}

fn secure_accounts(path: &Path) -> Result<()> {
    let result = secure_record(path, true);
    if result.is_err() {
        restrict_unsafe_record(path)?;
    }
    result
}

fn secure_record(path: &Path, missing_ok: bool) -> Result<()> {
    use rustix::fs::{Mode, OFlags};

    let fd = match rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) if missing_ok => return Ok(()),
        Err(e) => return Err(io(path)(e)),
    };
    let file = File::from(fd);
    if !file.metadata().map_err(io(path))?.is_file() {
        return Err(corrupt(path, "record is not a regular file"));
    }
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .and_then(|()| file.sync_all())
        .map_err(io(path))
}

fn restrict_unsafe_record(path: &Path) -> Result<()> {
    use rustix::fs::{Mode, OFlags};

    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(metadata) if metadata.is_dir() => {
            let fd = rustix::fs::open(
                path,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY,
                Mode::empty(),
            )
            .map_err(io(path))?;
            let file = File::from(fd);
            file.set_permissions(fs::Permissions::from_mode(0o700))
                .and_then(|()| file.sync_all())
                .map_err(io(path))
        }
        Ok(_) => {
            fs::remove_file(path).map_err(io(path))?;
            fsx::sync_dir(path.parent().expect("record has a parent directory"))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io(path)(e)),
    }
}

fn remove_temp(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io(path)(e)),
    }
}

#[cfg(test)]
#[path = "redaction_tests.rs"]
mod tests;
