//! Installing the boot files of the generations on the EFI system
//! partition and rendering the boot menu.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use laft_core::{Blake3Hash, BootState, Timestamp};
use laft_store::Root;
use serde::{Deserialize, Serialize};

use crate::config::Boot;
use crate::error::{Error, Result, corrupt, io};
use crate::{BootRecord, fault};

/// The version of `entries.json`.
const VERSION: u32 = 1;

/// The magic number of a FAT filesystem in `statfs`.
const MSDOS_SUPER_MAGIC: u32 = 0x4d44;

/// Where Limine lives in a generation, and where firmware looks for it.
const LIMINE: &str = "usr/share/limine/BOOTX64.EFI";
const LIMINE_ON_ESP: &str = "EFI/BOOT/BOOTX64.EFI";

/// What installing the boot files did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootInstall {
    /// The generations in the menu, newest first.
    pub entries: Vec<u64>,
    /// The generation the menu boots by default, if any is the default.
    pub default: Option<u64>,
    /// The files copied to the EFI system partition, relative to it.
    pub copied: Vec<String>,
    /// The files removed from it: boot files no menu entry needs, and
    /// temporary files of interrupted installations.
    pub removed: Vec<String>,
}

/// Fails unless `esp` is a mounted FAT filesystem, as the EFI system
/// partition is.
///
/// # Errors
///
/// Fails when `esp` cannot be examined or is not FAT.
pub fn check_esp(esp: &Path) -> Result<()> {
    let dir = File::open(esp).map_err(io(esp))?;
    let stat = rustix::fs::fstatfs(&dir).map_err(|e| io(esp)(e.into()))?;
    if stat.f_type as u32 != MSDOS_SUPER_MAGIC {
        return Err(Error::Invalid(format!(
            "{} is not a mounted FAT filesystem (ESP)",
            esp.display()
        )));
    }
    Ok(())
}

/// One generation in the boot menu.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MenuEntry {
    generation: u64,
    created: Timestamp,
    kernel: String,
    boot: BootRecord,
    failed: bool,
}

impl MenuEntry {
    fn kernel_file(&self) -> String {
        format!("{}.vmlinuz", self.boot.kernel_id)
    }

    fn initramfs_file(&self) -> String {
        format!("{}.initramfs", self.boot.initramfs)
    }
}

/// Installs the kernel and initramfs of every complete generation of
/// `root` into `laft/` of the EFI system partition mounted at `esp`,
/// renders `limine.conf` and `laft/entries.json` with one entry per
/// generation, newest first, and removes boot files no entry needs.
///
/// Files are content addressed: the kernel is named by the store id of its
/// package and the initramfs by its content hash, so generations share
/// identical files. Every file is written to a temporary name, synced and
/// renamed, and its directory is synced. New boot files are in place before
/// the menu that names them, and old ones are removed only after it, so a
/// crash at any point leaves a menu whose files all exist. `entries.json`
/// is durable before `limine.conf` is replaced. Limine itself is updated from the newest
/// generation before the menu, so a new menu is never read by an old
/// Limine.
///
/// Temporary files of an interrupted installation, named
/// `.tmp-<pid>-<n>` beside the files at the root of the partition, in
/// `EFI/BOOT` and in `laft/`, are removed before anything is written.
/// Files and directories with any other name are left alone.
/// Installations are serialized by the caller through the transaction
/// lock, so no concurrent installation creates any.
///
/// The menu settings come from the configuration of the default
/// generation, or of the newest one when none is the default. Generations
/// that failed to boot are marked in the menu. Before the menu changes, the
/// default generation is put on trial with [`crate::start_trial`] and the
/// `tries` of its configuration.
///
/// The partition is not checked here. Call [`check_esp`] first on a real
/// system.
///
/// ```no_run
/// use std::path::Path;
///
/// use laft_activate::{check_esp, install_boot};
/// use laft_store::Root;
///
/// let root = Root::default();
/// let _lock = root.lock("install-boot")?;
/// check_esp(Path::new("/boot"))?;
/// let installed = install_boot(&root, Path::new("/boot"))?;
/// println!("boot menu: {:?}", installed.entries);
/// # Ok::<(), laft_activate::Error>(())
/// ```
///
/// # Errors
///
/// Fails when a generation's boot files cannot be read, when a file on the
/// partition cannot be written, and when the boot state cannot be read or
/// written.
pub fn install_boot(root: &Root, esp: &Path) -> Result<BootInstall> {
    let mut entries = Vec::new();
    let failed = failed_generations(root)?;
    for number in root.generations()?.into_iter().rev() {
        let Ok(generation) = root.generation(number) else {
            continue;
        };
        let dir = gen_dir(root, number);
        let Ok(boot) = BootRecord::read(&dir) else {
            continue;
        };
        let kernel = generation
            .packages
            .iter()
            .find(|p| p.id == boot.kernel_id)
            .map_or_else(|| "kernel".to_owned(), |p| p.name.to_string());
        entries.push(MenuEntry {
            generation: number,
            created: generation.created,
            kernel,
            boot,
            failed: failed.contains(&number),
        });
    }
    let default = root.default_generation()?;
    let settings = menu_settings(root, default.or(entries.first().map(|e| e.generation)))?;

    let laft = esp.join("laft");
    fs::create_dir_all(&laft).map_err(io(&laft))?;
    let mut install = BootInstall {
        entries: entries.iter().map(|e| e.generation).collect(),
        default: default.filter(|d| entries.iter().any(|e| e.generation == *d)),
        ..BootInstall::default()
    };
    sweep_temps(esp, &mut install)?;
    #[cfg(test)]
    tests::checkpoint("swept");

    let mut wanted = BTreeSet::new();
    for entry in &entries {
        let dir = gen_dir(root, entry.generation);
        let kernel = dir.join(format!(
            "usr/lib/modules/{}/vmlinuz",
            entry.boot.kernel_release
        ));
        for (name, source) in [
            (entry.kernel_file(), kernel),
            (entry.initramfs_file(), dir.join("boot/initramfs")),
        ] {
            if wanted.insert(name.clone()) && !laft.join(&name).exists() {
                copy_in(&source, &laft.join(&name))?;
                #[cfg(test)]
                tests::checkpoint(if name.ends_with(".vmlinuz") {
                    "kernel"
                } else {
                    "initramfs"
                });
                install.copied.push(format!("laft/{name}"));
            }
        }
    }
    if let Some(newest) = entries.first() {
        let limine = gen_dir(root, newest.generation).join(LIMINE);
        if limine.exists() && hash_of(&limine)? != hash_of(&esp.join(LIMINE_ON_ESP)).ok().flatten()
        {
            let target = esp.join(LIMINE_ON_ESP);
            let parent = target.parent().unwrap_or(esp);
            fs::create_dir_all(parent).map_err(io(parent))?;
            copy_in(&limine, &target)?;
            #[cfg(test)]
            tests::checkpoint("loader");
            install.copied.push(LIMINE_ON_ESP.to_owned());
        }
    }
    fault::point("esp.files")?;

    let default_index = install
        .default
        .and_then(|d| entries.iter().position(|e| e.generation == d))
        .map_or(1, |i| i + 1);
    let index = EntriesJson {
        default_gen: install.default,
        entries: entries
            .iter()
            .enumerate()
            .map(|(i, e)| IndexEntry {
                generation: e.generation,
                index: i + 1,
            })
            .collect(),
        version: VERSION,
    };
    let json =
        laft_core::to_canonical_json(&index).map_err(|e| corrupt(&laft.join("entries.json"), e))?;
    if let Some(default) = install.default {
        crate::start_trial(root, default, settings.tries)?;
        #[cfg(test)]
        tests::checkpoint("trial");
    }
    // The index lands first: until the menu is replaced, the old menu
    // still lists only files that exist.
    write_in(&laft, "entries.json", &json)?;
    #[cfg(test)]
    tests::checkpoint("index");
    fault::point("esp.entries")?;
    write_in(
        esp,
        "limine.conf",
        render_limine(&entries, default_index, &settings).as_bytes(),
    )?;
    #[cfg(test)]
    tests::checkpoint("menu-synced");
    fault::point("esp.config")?;

    let mut names = Vec::new();
    for item in fs::read_dir(&laft).map_err(io(&laft))? {
        let name = item.map_err(io(&laft))?.file_name();
        names.push(name.to_string_lossy().into_owned());
    }
    names.sort();
    for name in names {
        let path = laft.join(&name);
        if is_temp_name(&name) {
            if fs::symlink_metadata(&path).map_err(io(&path))?.is_dir() {
                continue;
            }
            fs::remove_file(&path).map_err(io(&path))?;
            install.removed.push(format!("laft/{name}"));
        } else if name.ends_with(".vmlinuz") || name.ends_with(".initramfs") {
            if wanted.contains(&name) || fs::symlink_metadata(&path).map_err(io(&path))?.is_dir() {
                continue;
            }
            fs::remove_file(&path).map_err(io(&path))?;
            #[cfg(test)]
            tests::checkpoint("prune");
            install.removed.push(format!("laft/{name}"));
        }
    }
    sync_dir(&laft)?;
    #[cfg(test)]
    tests::checkpoint("pruned");
    Ok(install)
}

fn gen_dir(root: &Root, number: u64) -> std::path::PathBuf {
    root.path().join("laft/gens").join(number.to_string())
}

/// Removes the `.tmp-<pid>-<n>` files an interrupted installation left at
/// the root of the partition, in `EFI/BOOT` and in `laft/`, and syncs each
/// directory it emptied. No menu references those names, so the old menu
/// stays complete while they go. Other names are left alone.
fn sweep_temps(esp: &Path, install: &mut BootInstall) -> Result<()> {
    let dirs = [
        (esp.to_path_buf(), ""),
        (esp.join("EFI").join("BOOT"), "EFI/BOOT/"),
        (esp.join("laft"), "laft/"),
    ];
    for (dir, prefix) in dirs {
        let items = match fs::read_dir(&dir) {
            Ok(items) => items,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(io(&dir)(e)),
        };
        let mut emptied = false;
        let mut names = Vec::new();
        for item in items {
            let item = item.map_err(io(&dir))?;
            if item.file_type().map_err(io(&dir))?.is_dir() {
                continue;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if is_temp_name(&name) {
                names.push(name);
            }
        }
        names.sort();
        for name in names {
            let path = dir.join(&name);
            fs::remove_file(&path).map_err(io(&path))?;
            install.removed.push(format!("{prefix}{name}"));
            emptied = true;
        }
        if emptied {
            sync_dir(&dir)?;
        }
    }
    Ok(())
}

/// The part of a generation's `config.json` that the boot menu reads.
/// Every other field is ignored, so that the configuration of a generation
/// assembled with an older schema still reads.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MenuConfig {
    boot: MenuSettings,
}

/// The boot menu and boot counting settings, with the defaults of
/// [`Boot`].
#[derive(Debug, Deserialize)]
#[serde(default)]
struct MenuSettings {
    timeout: Option<u32>,
    editor: bool,
    tries: u32,
}

impl Default for MenuSettings {
    fn default() -> Self {
        let boot = Boot::default();
        Self {
            timeout: boot.timeout,
            editor: boot.editor,
            tries: boot.tries,
        }
    }
}

/// The boot settings of generation `number`, from its configuration, or
/// the defaults when there is no generation.
fn menu_settings(root: &Root, number: Option<u64>) -> Result<MenuSettings> {
    let Some(number) = number else {
        return Ok(MenuSettings::default());
    };
    let path = gen_dir(root, number).join("config.json");
    let bytes = fs::read(&path).map_err(io(&path))?;
    let config: MenuConfig = serde_json::from_slice(&bytes).map_err(|e| corrupt(&path, e))?;
    Ok(config.boot)
}

/// The generations that `laft/state/boot.json` marks as failed to boot.
fn failed_generations(root: &Root) -> Result<BTreeSet<u64>> {
    let path = root.path().join("laft/state/boot.json");
    match fs::read(&path) {
        Ok(bytes) => BootState::parse(&bytes)
            .map(|state| state.bad)
            .map_err(|e| corrupt(&path, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(io(&path)(e)),
    }
}

/// `limine.conf` for `entries`, newest first, booting entry
/// `default_index` (1-based) by default.
///
/// # Panics
///
/// Panics if a creation time does not render as an RFC 3339 date and time,
/// which [`Timestamp`] guarantees.
fn render_limine(entries: &[MenuEntry], default_index: usize, settings: &MenuSettings) -> String {
    let mut out = String::from("# Rendered by laft. Changes are overwritten on the next apply.\n");
    match settings.timeout {
        Some(seconds) => {
            let _ = writeln!(out, "timeout: {seconds}");
        }
        None => out.push_str("timeout: no\n"),
    }
    let _ = writeln!(out, "default_entry: {default_index}");
    out.push_str("remember_last_entry: no\n");
    let editor = if settings.editor { "yes" } else { "no" };
    let _ = writeln!(out, "editor_enabled: {editor}");
    out.push_str("interface_branding: Laft\n");
    for entry in entries {
        let failed = if entry.failed {
            " (failed to boot)"
        } else {
            ""
        };
        let created = entry.created.to_string();
        let (date, time) = created
            .get(..10)
            .zip(created.get(11..16))
            .expect("a timestamp renders as an RFC 3339 date and time");
        let when = format!("{date} {time} UTC");
        let _ = write!(
            out,
            "\n/Laft {}{failed}\n    comment: {when}, {} {}\n    protocol: linux\n    path: boot():/laft/{}\n    module_path: boot():/laft/{}\n    cmdline: {}\n",
            entry.generation,
            entry.kernel,
            entry.boot.kernel_release,
            entry.kernel_file(),
            entry.initramfs_file(),
            entry.boot.cmdline.join(" "),
        );
    }
    out
}

/// `laft/entries.json`, which maps menu positions to generations.
#[derive(Serialize)]
struct EntriesJson {
    default_gen: Option<u64>,
    entries: Vec<IndexEntry>,
    version: u32,
}

#[derive(Serialize)]
struct IndexEntry {
    #[serde(rename = "gen")]
    generation: u64,
    index: usize,
}

/// A name for a temporary file that no other writer in this process uses.
fn tmp_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(".tmp-{}-{n}", std::process::id())
}

/// Whether `name` is a temporary name this crate writes: `.tmp-` followed
/// by two non-empty dot-separated parts of ASCII digits. Foreign files
/// that merely start with `.tmp-` do not match and are left alone.
fn is_temp_name(name: &str) -> bool {
    name.strip_prefix(".tmp-")
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(pid, n)| {
            !pid.is_empty()
                && !n.is_empty()
                && pid.bytes().all(|b| b.is_ascii_digit())
                && n.bytes().all(|b| b.is_ascii_digit())
        })
}

/// Copies `source` to `target` through a synced temporary file in the
/// same directory, and syncs the directory, so the copy is durable. A
/// failed copy removes its temporary file.
fn copy_in(source: &Path, target: &Path) -> Result<()> {
    let mut from = File::open(source).map_err(io(source))?;
    let dir = target.parent().unwrap_or(target);
    let tmp = dir.join(tmp_name());
    let mut to = create(&tmp)?;
    let copied = io::copy(&mut from, &mut to).map(|_| ()).map_err(io(&tmp));
    let copied = copied.and_then(|()| to.sync_all().map_err(io(&tmp)));
    let copied = copied.and_then(|()| fs::rename(&tmp, target).map_err(io(target)));
    let copied = copied.and_then(|()| sync_dir(dir));
    if copied.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    copied
}

/// Writes `bytes` to `dir/name` through a synced temporary file, and syncs
/// the directory, so the new file is durable. A failed write removes its
/// temporary file.
fn write_in(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let tmp = dir.join(tmp_name());
    let mut file = create(&tmp)?;
    let target = dir.join(name);
    let written = file.write_all(bytes).map_err(io(&tmp));
    let written = written.and_then(|()| file.sync_all().map_err(io(&tmp)));
    let written = written.and_then(|()| {
        #[cfg(test)]
        if name == "limine.conf" {
            tests::checkpoint("menu-temp");
        }
        fs::rename(&tmp, &target).map_err(io(&target))
    });
    let written = written.and_then(|()| {
        #[cfg(test)]
        if name == "limine.conf" {
            tests::checkpoint("menu-renamed");
        }
        sync_dir(dir)
    });
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

fn create(path: &Path) -> Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(path)
        .map_err(io(path))
}

fn sync_dir(dir: &Path) -> Result<()> {
    File::open(dir).and_then(|d| d.sync_all()).map_err(io(dir))
}

/// The BLAKE3 hash of the file at `path`, or `None` when it does not
/// exist.
fn hash_of(path: &Path) -> Result<Option<Blake3Hash>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(Blake3Hash::of(&bytes))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(path)(e)),
    }
}

#[cfg(test)]
#[path = "esp_tests.rs"]
mod tests;
