# The `laft` command

<p class="lead"><code>laft</code> applies, switches and inspects a Laft system. This page lists every command and option of the current development version, as <code>laft --help</code> and <code>laft &lt;command&gt; --help</code> print them. For how they fit together, see <a href="../guide/everyday">Everyday use</a>.</p>

```text
laft [OPTIONS] <COMMAND>
```

Commands that only read never take the transaction lock and never need root. Commands that write take the lock and need root, except below a root given with `--root`, which also means that nothing is activated on the running system. Results go to standard output, and progress, warnings and errors to standard error. With `--json`, query commands print one JSON document and long-running commands one JSON event per line.

## Global options

Every command accepts these.

| Option | Meaning |
|---|---|
| `--config <PATH>` | The configuration entry point. Defaults to `$LAFT_CONFIG`, else `etc/laft/system.stav` below the root. |
| `--root <DIR>` | Operate on a Laft system mounted at `DIR`. Nothing is activated live. |
| `--json` | Print machine readable JSON. |
| `--color <WHEN>` | `auto`, `always` or `never`. Defaults to `$LAFT_COLOR`, else `auto`. |
| `--ascii` | Use ASCII symbols instead of Unicode. |
| `-v`, `--verbose` | Print more detail. Repeat for even more. |
| `-q`, `--quiet` | Print only errors and the final result. |
| `-y`, `--yes` | Assume yes to confirmations. |
| `--offline` | Never use the network. |
| `--no-wait` | Fail with status 7 instead of waiting for the lock. |
| `--no-pager` | Never page long output. |
| `--message-format <FORMAT>` | How configuration diagnostics are written to standard error: `human`, with source excerpts, or `json`, one object per line. |

## Changing the system

### `laft plan`

Show what `laft apply` would change, without changing anything.

| Option | Meaning |
|---|---|
| `--upgrade` | Ignore the installed versions and take the newest ones. |
| `--refresh` | Sync indexes even if they are fresh. |
| `--exit-code` | Exit with status 12 when the plan contains changes. |
| `--build-missing` | Build the packages no repository publishes, for this run. The plan lists them under `build from recipe snapshots`. |
| `--allow-unsafe-permissions` | Warn instead of rejecting unsafe configuration permissions for this run. |

A scheduled overlay build shows the contributors to its recipe in merge order:

```text
  build from recipe snapshots
    + hello 3.0 (overlay mine, friends)
```

When the plan selects an already published overlay artifact, the label appears on the target of the package change. It comes from the verified build record for that artifact.

```text
  system
    ^ hello  1.0-r1 -> 3.0-r1 (overlay mine, friends)
```

New recipes show `(added by <overlay>)`. Replacements show `(replaced by <overlay>)` and name only the winner, even when an earlier overlay originally declared the replacement. A selected artifact gets this more specific label only when its verified contributors match the route that supplies it.

In `laft plan --json`, a labeled build in `builds` or a labeled target in `views` has an `"overlays": ["mine", "friends"]` field. Additions and replacements also have `"overlay_kind": "added"` or `"overlay_kind": "replaced"`. The previous version and removals do not get labels.

### `laft apply`

Build a generation from the configuration and activate it. It prints the plan and asks before it continues.

| Option | Meaning |
|---|---|
| `--dry-run` | Only show the plan, as `laft plan` does. |
| `--build-only` | Build the generation without activating it or making it the default. |
| `--boot` | Build the generation and make it the default for the next boot. |
| `--upgrade` | Ignore the installed versions and take the newest ones. |
| `--refresh` | Sync indexes even if they are fresh. |
| `--diff` | Print unified diffs of the `/etc` files the new generation changes, once it is built and before it is activated. |
| `-m`, `--message <MESSAGE>` | Store a message with the generation. |
| `--adopt <PATH>` | Move this unmanaged `/etc` file aside instead of failing. Repeatable. |
| `--force` | Build a generation even when nothing changed. |
| `--build-missing` | Build the packages no repository publishes, for this run, as `build { missing = build }` does. Without it or that setting, such a package fails the resolution with `S011`. |
| `--no-gc` | Skip the automatic garbage collection. |
| `--allow-unsafe-permissions` | Warn instead of rejecting unsafe configuration permissions for this run. |

Laft considers a package installed for resolution only if its name and store ID in the generation or view record match its store manifest. A mismatched record does not pin the installed version.

When a missing package is a split output, `apply` builds its origin recipe with the requested variant and option values. `apply` checks that the current build outputs include every requested package with the expected recipe origin, variant and option values before publishing that group to the local repository. An older local package cannot stand in for a missing output.

The local index lists one package for each name, version, revision, variant and option set. A second ordinary build of that identity must use a new revision if its store ID differs. Conflicting results in one build group are rejected before any are published.

When an overlaid library no longer provides a shared library name that a dependent needs and no eligible provider can satisfy it, `apply` stops before activation with `S007`. The hint names the dependent, the missing library and the contributing overlay or overlays. `apply` does not rebuild an ordinary dependent to work around the missing library.

#### Saved configuration and account secrets

A generation's `config.json` is a canonical JSON record for inspection, not a backup of secret values. Fields marked secret by the configuration schema, including account `password_hash` fields, contain the marker `"<secret>"` when a value is present. An absent optional secret remains `null`. The hash in `gen.json` covers these redacted bytes. Saved configurations preserve the language's full-width integers, UTF-16 object-key ordering and existing finite-float rendering. This compatibility encoding does not change the canonical JSON rules for signed repository records.

The private `accounts.json` record keeps the account data needed for activation, including password hashes, with mode `0600`. It is not removed or redacted along with the public configuration. Switching or rolling back to an older generation still restores that generation's declared accounts. Changing only a password hash builds a new generation even though its public `config.json` is unchanged. Applying the same account declarations again is a no-op. Detecting unchanged private account data requires read access to `accounts.json`. Without that access, an unprivileged plan preserves the result of the public configuration comparison and warns on standard error that password-only changes cannot be detected without root. This also applies with `--json` and `--exit-code`: an unreadable private record alone does not count as a pending change.

The first non-dry-run `apply` after upgrading also migrates the saved configuration of **every numbered generation**, including inactive and build-only generations. This happens before deciding that the system is already up to date. It replaces secret fields with the marker, updates each `gen.json` configuration hash and preserves the private account data. Generation directory inodes are preserved so existing mounted aliases see the repaired records.

Already-redacted, consistent generations are checked without rewriting files or changing their permissions. During repair, the original `config.json` inode is restricted to mode `0600`, which also protects existing hardlinks to its contents. Generation directories remain traversable so a crash cannot deny running services access to the active `/usr` tree. A malformed record, inconsistent hash or write failure stops the apply. Before returning the error, Laft restricts the affected and all remaining unmigrated `config.json` and `accounts.json` files to mode `0600` rather than leaving their secrets public. This also protects hardlinked copies of those records. Unsafe record symlinks are removed without following them. The error identifies the generation and damaged record path. Repair the reported damaged record from a trusted backup if necessary, then rerun `laft apply` to resume. An unneeded damaged generation can instead be removed with `laft gens rm <n>`. The active, booted and default generations cannot be removed, so repair them or switch and boot a healthy generation first. Do not make a failed configuration world-readable by hand. Successfully migrated configurations regain mode `0444`, generation directories regain their original sealed permissions, and existing `accounts.json` files are restricted to `0600` without changing their contents.

Redaction follows schema paths, not arbitrary strings. Copying a secret into an unannotated field, such as an account description or a generated file's contents, does not make that destination secret. Keep confidential data in fields intended for it. This redaction does not scrub configuration source files, external backups or other copies of a secret.

### `laft upgrade [NAMES]...`

Apply with newer versions of the named packages, or of every package when none is named. Takes every option of `apply`.

### `laft switch <GENERATION>`

Activate an existing generation and make it the default. `--boot` only makes it the default for the next boot.

### `laft rollback`

Switch to the parent of the active generation. `--boot` only makes it the default for the next boot.

### `laft install`

Install Laft onto a target mounted at `--root`. The target may hold nothing but `boot/`, `lost+found/` and `etc/laft/`. `--generate-config` writes a starting `system.stav`, a `hardware.stav` for the target and a `stav.host` that names the host interface `laft/system` instead. It writes none of them when one exists. A configuration generated before `stav.host` existed gets one with `echo 'host = "laft/system"' > /etc/laft/stav.host`.

### `laft hardware`

Generate `hardware.stav` for this machine, or for the target at `--root`: its mounted filesystems, swap, LUKS volumes, CPU microcode and the modules its boot devices need. `--write` writes `etc/laft/hardware.stav` below the root instead of printing it, and never replaces an existing file.

### `laft activate --boot`

Reconcile `/etc` and the accounts with the booted generation. The `laft-activate` early service runs it at every boot.

## Generations and boot

### `laft gens`

| Command | Meaning |
|---|---|
| `laft gens list` | List the generations, with flags for active (`*`), booted (`b`) and default (`d`). |
| `laft gens show <GENERATION> [--packages]` | Show a generation, and with `--packages` every package in it. |
| `laft gens diff <A> [<B>] [--etc]` | Compare two generations. `B` defaults to the active one. `--etc` adds unified diffs of changed `/etc` files. |
| `laft gens rm <GENERATIONS>... [--no-gc]` | Delete generations, then collect garbage unless `--no-gc`. The active, booted and default generations cannot be deleted. |

`gens diff` redacts schema-marked secret fields on both sides before formatting output, including historical generations whose saved configuration still contains secret values. Only account password hashes are compared privately. A changed hash is reported by its configuration path only, such as `users.accounts.root.password_hash`. Neither the text output nor the JSON configuration-change entry includes its old or new value. These changes are detected by comparing the private `accounts.json` declarations, so they can be reported even when the public configurations are identical. Other schema-marked secret fields are redacted but are not compared privately. This requires read permission on both private records, normally root on an installed system. Without that permission, the diff still shows public changes but cannot report secret-only password changes. It prints a warning, or includes a `warnings` array in JSON output, so an incomplete private comparison cannot be mistaken for unchanged secrets. Historical public secret values are not used as a substitute for private declarations. Querying a diff does not migrate the saved records.

### `laft boot`

| Command | Meaning |
|---|---|
| `laft boot list` | List the boot menu entries. |
| `laft boot show [<GENERATION>]` | Show the boot record of a generation, by default the booted one. |
| `laft boot log [<GENERATION>]` | Show boot events, optionally only those about one generation. |
| `laft boot set-default <GENERATION>` | Make a generation the boot default without activating it. |
| `laft boot mark-good` | Record the booted generation as good. The `boot-complete` service runs it. |
| `laft boot install` | Render the EFI system partition again from the generations. |

After fallback, the next human command on the running system warns on
standard error when it is a terminal. Quiet and JSON output, commands on
an offline root, and boot and service plumbing do not acknowledge the
notice. A receipt in `$XDG_STATE_HOME/laft/fallback-notices` (by default
under `$HOME/.local/state`) keeps it from repeating for the same user.
If a receipt cannot be saved, the warning can repeat. `laft boot log`
keeps showing the event after the notice has been acknowledged.

### `laft gc`

Delete generations, views and store entries nothing needs.

When a view version comes into use after the plan was made, nothing is
deleted and the command fails with a note to run it again.

| Option | Meaning |
|---|---|
| `--dry-run` | Show what would be deleted. |
| `--explain` | Explain every decision. |
| `--keep-generations <N>` | Keep at least this many newest generations. |
| `--keep-days <D>` | Keep every generation younger than this many days. |

## Checking the system

### `laft verify [PKGS]...`

Verify store entries and generations. Without arguments, the packages of the active generation.

| Option | Meaning |
|---|---|
| `--all` | Verify every store entry and every generation. |
| `--full` | Hash every file. |
| `--links` | Check that generation and view files are the store's files. |
| `--gen <N>` | The generation, by default the active one. |

### `laft doctor`

Run health checks: the layout, `/etc/static`, the runtime state, the `/laft` and generation mounts, the journal, temporary files, free space, indexes, boot files, the static Laft binaries and the clock.

### `laft etc`

| Command | Meaning |
|---|---|
| `laft etc status` | List managed paths that differ from the active generation. |
| `laft etc diff [PATHS]...` | Show how live files differ from the active generation. Every differing path by default. |
| `laft etc reset <PATHS>...` | Restore managed paths. |

### `laft rescue [--gen <N>] [-- <COMMAND>...]`

Enter a Laft system mounted at `--root` from a rescue environment: a private mount namespace with the default generation, or generation `N`, as the system, and the kernel filesystems bound in. Runs root's shell, or the given command. Needs root.

### `laft chroot <DIR> [--gen <N>] [-- <COMMAND>...]`

The same as `laft rescue`, with the mounted system given as `DIR`.

## Packages

| Command | Meaning |
|---|---|
| `laft search <QUERY> [--repo <REPO>] [--all-versions]` | Search packages by name and summary, in one repository or all, listing the newest version or every version. |
| `laft info <PKG>` | Show a package. |
| `laft files <PKG> [-l]` | List the files of a package. `-l` shows type, mode, owner and size. |
| `laft owns <TARGET> [--view <VIEW>]` | Find what provides an absolute path, or a command in `/usr/bin`, in the system view or another view. |
| `laft why <NAME> [--view <VIEW>] [--all]` | Explain why a package is in a view, or in every view. |

When the available artifact shown by `laft info` comes from the implicit local repository and has a verified overlay build record, the `repo` line shows its contributors in merge order:

```text
repo         local (overlay mine, friends)
```

In `laft info --json`, the `repo` field stays `"local"` and the document also has an `"overlays": ["mine", "friends"]` field. The label can describe past builds even after an overlay is disabled. It does not affect which packages can be selected for a generation, and it does not describe a different installed artifact.

## Repositories and views

| Command | Meaning |
|---|---|
| `laft repo sync [NAMES]...` | Sync indexes now. Every enabled repository by default, then every enabled URL overlay, whose index is kept apart from those of the repositories and never offers packages. Explicit names must be configured and enabled repositories or URL overlays, or the command exits with status 2 before syncing anything. |
| `laft repo list` | List the configured repositories. |
| `laft repo serve [--listen <ADDR>]` | Serve the local repository, the packages this machine built, read-only over HTTP, until the process is stopped. `ADDR` is an address like `127.0.0.1:7979`, which is the default. |
| `laft repo key <REPOSITORY>` | Print the public key of the local repository, generating the key when no local build has made one yet. It takes the lock, so it needs root. Only `local` has a key on the machine, and any other name exits with status 2. |
| `laft repo reset <NAME>` | Forget the accepted index and keys of the repository and of the URL overlay of that name, whichever records exist. Existing records can be cleared even if the configuration is broken. A configured name with no records succeeds without changing anything. An unknown name with no records exits with status 2. |
| `laft view list` | List the views besides the system view. |
| `laft view show <NAME>` | Show a view. |
| `laft view build [NAMES]...` | Rebuild views with the system view pinned. Every view by default. Takes the options of `apply` except `--allow-unsafe-permissions`. |
| `laft enter <VIEW> [-- <COMMAND>...]` | Run a command inside a view, through the setuid `laft-enter`. The login shell by default. |

`repo sync` and `repo list` find the repositories without checking package option assignments. You can add a repository and set its options in the same edit, then sync that repository. With no cached index, `repo list` shows `not synced` and `repo reset` has nothing to do. Reset can still forget existing records when the configuration is broken.

When `check` reads only the cache, a missing index fails with `C1710` and status 11. Run `laft repo sync`, or run `laft check --refresh` to sync while checking. A repository or overlay declaration that depends on package options fails with `C1707`, because Laft must find those declarations before it knows the option types. You can set an option declared by a recipe supplied only by an overlay in the same edit that adds the overlay. If the index is cached but a needed recipe snapshot is not, the command reports `C1712` and status 11. Run `laft check --refresh` to fetch and verify the snapshot. `repo sync` fetches indexes, not recipe snapshots.

When Laft validates package references against an index, it also recognizes the output names that the merged recipes declare under the system or any named view's option values. Recognizing a name does not guarantee that the requested variant is available or that a split will contain files.

Full `check`, `plan` and `apply` resolve each view against its merged recipes. `check FILE` still checks only the standalone configuration. The initrd uses the system routes. For a name owned by an enabled overlay, the ordinary package is masked even if the consuming view has no route for that output. When a merged build is needed, `plan` lists it and `apply` runs it even with `build.missing = fail`. After publishing the checked outputs, `apply` resolves again against the updated local index before assembling the generation.

The build runner uses the requesting view's routes for both direct requests and discovered dependencies. An owned name with no route in that view does not fall back to a recipe snapshot. The runner authorizes only the outputs that the origin owns and declares at the requested options and variant. Later groups in that route context can use their verified store IDs only after those packages enter the build store. Groups with different route contexts stay separate even with `dep_options = defaults`.

Laft identifies retained overlay artifacts by the published buildinfo for the exact store ID. A build from a configured repository does not count as an overlay build just because that repository is disabled. Reusing an overlay artifact requires a current route in the consuming view and matching recipe inputs at the artifact's recorded option values and variant. With no current route, a stale artifact cannot be selected from the implicit local index, kept from the previous generation or used as a dependency from the build store. Disabling an overlay allows resolution to select the ordinary package again and does not itself remove the overlay artifact from the local pool. An accepted ordinary repository can still supply the same exact ID for a name no enabled overlay owns.

`laft doctor` discovers repositories without typing package options. It reports an enabled repository with a missing or unusable cached index as an index health problem.

The local repository lives at `/laft/local`, and its index is signed with the key in `/laft/state/local.key`. Another machine adds a served repository like any other, with the output of `laft repo key local` as its `key` and `allow_http = true` for a plain `http://` URL. `laft repo serve` answers only `GET` and `HEAD` for regular files below the repository and resumes partial downloads. It lists no directories, follows no symlinks and accepts no uploads. It reports every request on standard error unless `--quiet` is given, and with `--json` it prints the address it listens on as one JSON document. Before it starts serving, it signs the index again when the index would expire within a day. See [sharing local builds](../guide/options#sharing-local-builds).

## Overlay inspection

`laft overlay list` shows the enabled system overlays in application order. Each row shows what the overlay extends and the recipe names it contributes to. The recipe column marks new recipes as `added by <overlay>` and lists a replacement as `replaced by <overlay>` only on the winning overlay’s row. An ordinary overlay recipe that belongs to a repository the overlay does not extend does not appear in that row.

A standalone overlay has an empty `extends` list and can add new packages. If a configured package repository already lists one of its recipe names, Laft reports `R024`, even if that repository does not publish a recipe snapshot. Rename the recipe, or extend the owning repository and list the recipe in `replace`.

A replacement must extend the repository that owns the recipe. The last contributing recipe supplies the whole replacement, including its option declarations. The base does not contribute fields, patches or options. Set the winning recipe's options in the system configuration and named views just as for any other recipe.

```text
$ laft overlay list
NAME     EXTENDS  RECIPES
mine     core     hello
friends  core     hello
```

`laft overlay diff <NAME> [<PKG>]` compares those recipes with their bases from the currently accepted repository snapshots. The named overlay selects which recipes to show. The result includes every enabled contributor to each selected recipe, in application order. `PKG` is the recipe name, not the name of a split output. Both sides use the system view's effective package options.

```text
$ laft overlay diff mine hello
hello:dynamic
- meta.summary: "A package"
+ meta.summary: "A friendly package"
- version: "1.0"
+ version: "2.0"
```

The diff shows changed fields for each build variant. Nested fields use dotted names. Keys that contain path punctuation use brackets with a quoted key, and lists are compared as a whole. A recipe with no base is compared with an empty one. If the selected recipes have no changes, the command prints `no recipe changes`. An unknown or disabled overlay, or a recipe the named overlay does not contribute to, exits with status 2.

With `--json`, `overlay list` returns an `overlays` array with `name`, `extends` and `packages` fields. The optional `added` and `replaced` arrays identify those recipes in `packages`. `overlay diff` returns the `overlay` name and a `recipes` array. Each recipe entry has `name`, `variant` and `changes`. The `changes` object maps each changed field to its `before` and `after` values. An absent field has no key on the corresponding side.

Neither command syncs indexes, fetches snapshots or builds packages. Listing does not need the base snapshots. If a needed snapshot is missing, run `laft check --refresh` first.

## Services

| Command | Meaning |
|---|---|
| `laft svc status [NAMES]...` | Show the state of services. Every enabled one by default. |
| `laft svc show <NAME>` | Show a service's spec. |
| `laft svc start <NAMES>...` | Start services until the next apply or boot. |
| `laft svc stop <NAMES>...` | Stop services until the next apply or boot. |
| `laft svc restart <NAMES>...` | Restart services. |
| `laft svc log <NAME> [-n <LINES>] [-f]` | Print a service's log, the last 50 lines by default. `-f` keeps printing new lines. A service whose `log` is `console` or `discard` has no log, and the command fails with a message that says so: its output goes to `/dev/console`, or is thrown away. |

The rendered runit scripts call hidden subcommands of `laft svc` (`exec`, `up`, `down`, `builtin`, `finish`, `logger`, `stop-early` and `ready`). They are Laft's service launcher, not commands to run by hand.

## The configuration

| Command | Meaning |
|---|---|
| `laft check [FILE] [--refresh] [--allow-unsafe-permissions]` | Check the configuration, resolving its packages, or type check one file on its own without resolving packages. |
| `laft eval [ATTR] [--file <FILE>] [-o json\|toml\|yaml]` | Print the evaluated configuration, or the value at an attribute path such as `services.sshd.exec`. |
| `laft options [PREFIX] [--all]` | List configuration options, optionally only those below a path. The list comes from the schema alone, so no configuration is needed. A `Ref<...>` field names a declared item and is listed as one option. `--all` prints whole doc comments. |
| `laft fmt [PATHS]... [--check] [--stdin]` | Format configuration files, every `.stav` file of the configuration by default. `--check` changes nothing and fails when a file would change. `--stdin` formats standard input to standard output. |
| `laft explain <CODE>` | Explain a diagnostic code, such as `C0901` or `S001`. |
| `laft interface [--install]` | Print the host interface `laft/system`, from which `stav check` and the Stav language server check configuration files without Laft. `--install` writes it into `$XDG_DATA_HOME/stav/hosts/`, or `~/.local/share/stav/hosts/`, and prints its path. |
| `laft completions <SHELL>` | Print a shell completion script for `bash`, `zsh` or `fish`. |

### Configuration trust

When the effective uid is 0, Laft checks every `.stav` source before reading it and every path literal before evaluation, including unused declarations. It also checks every file and directory of each enabled path overlay before it reads the overlay. Files and directories along both the supplied path and resolved symlink targets must be owned by root. Group writes are permitted only for gid 0, and writes by others are forbidden. Symlinks must also be owned by root, but their mode bits are ignored. An unsafe path fails with `C1304` and exit status 11. A sticky directory such as `/tmp` is still writable by others and is not trusted. Non-root evaluation neither enforces nor warns about ownership and write permissions.

For a deliberate one-time exception, `apply`, `plan`, `check` and `upgrade` accept `--allow-unsafe-permissions` after the command name. This downgrades ownership and permission failures to warnings for that invocation only. It does not suppress warnings, change file permissions, or relax other configuration checks. There is no environment-variable or configuration-file setting for this exception. Other commands, including `eval`, `repo sync` and `view build`, remain strict.

Prefer repairing the reported path's ownership or permissions, or moving the configuration below trusted directories. Only use the override when you trust everyone who can modify the configuration or any directory leading to it.

```sh
laft check --allow-unsafe-permissions
laft plan --allow-unsafe-permissions
```

## Exit status

| Status | Meaning |
|---|---|
| 0 | Success, including nothing to do. |
| 1 | General failure. |
| 2 | Usage error, or a confirmation nobody can give. |
| 3 | Activated, but a service did not become ready. |
| 4 | Resolution error. |
| 5 | Network, index trust or package integrity error. |
| 6 | Path, alternatives or `/etc` conflict. |
| 7 | The lock is busy and `--no-wait` was given. |
| 8 | Activated, but an activation step failed. |
| 9 | `verify` or `doctor` found problems. |
| 10 | Declined at a confirmation. |
| 11 | Configuration error. |
| 12 | `plan --exit-code` found changes. |

## Environment

| Variable | Meaning |
|---|---|
| `LAFT_CONFIG` | The configuration entry point, when `--config` is not given. |
| `LAFT_COLOR` | When to color output, when `--color` is not given: `auto`, `always` or `never`. |
| `NO_COLOR` | Set to anything, turns off automatic color. |
| `LAFT_PAGER`, `PAGER` | The pager for long output, in that order. `less -FRX` by default. |
