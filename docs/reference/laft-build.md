# The `laft-build` command

<p class="lead"><code>laft-build</code> turns recipes into Laft packages: it evaluates and checks recipes, plans builds, fetches sources, builds in sandboxes, packages the results, checks reproducibility and runs the bootstrap. This page lists every command and option of the current development version. For how they fit together, see <a href="../guide/building">Building packages</a>.</p>

```text
laft-build [OPTIONS] <COMMAND>
```

## Global options

| Option | Meaning |
|---|---|
| `--root <DIR>` | The build root. Defaults to `$LAFT_BUILD_ROOT`, then to `$XDG_DATA_HOME/laft-build` or `~/.local/share/laft-build`. |
| `--recipes [NAME=]DIR` | A recipe repository, lowest priority first. Repeat for overlays. An explicit `NAME` replaces the descriptor label in the build record and uses the given order without checking that root’s `extends` list. Defaults to the colon separated list in `$LAFT_RECIPES`. The `stage` command takes its repository from the stage file instead. |
| `--json` | Print machine readable JSON on standard output, and progress on standard error. |

Global options go before the command. The system that `bootstrap` and `stage` build is their `--target`, after the command, so `--root` always names the build root:

```sh
laft-build --root ~/.cache/laft-bootstrap/build \
  stage bootstrap/stage0.stav --target ~/.cache/laft-bootstrap/root
```

Package arguments are package names, optionally with a variant, such as `zlib` or `busybox:static`.

A repository with an empty `extends` list is standalone. Two bare recipe paths cannot supply the same recipe if either repository is standalone and the later repository does not extend the earlier one, directly or through another overlay. `R024` suggests renaming the recipe or extending the earlier repository and declaring a replacement. An explicitly named root (`NAME=DIR`) can join a stack without this check. A later bare standalone path still cannot reuse a recipe from an earlier root, named or not.

## Package options

These are global options too, so they go before the command. Each value is written `PKG.OPTION=VALUE`, where `VALUE` is `true`, `false` or a tag. Repeat an option for more values.

| Option | Meaning |
|---|---|
| `--set <PKG.OPTION=VALUE>` | Evaluate the recipe of `PKG` with this option value, and fix the value in the build views of the run. |
| `--option <PKG.OPTION=VALUE>` | Fix an option value in the build views of the run, without changing the evaluation of any recipe. |
| `--prefer <PKG.OPTION=VALUE>` | Prefer an option value in the build views of the run. A preference does not refuse a package built with another value. |
| `--dep-options <CONTEXT\|DEFAULTS>` | The option values the build views resolve with: `context`, the values of `--set`, `--option` and `--prefer`, or `defaults`, the declared defaults of the recipes. `context` by default. |

`--set` refuses a package that no recipe repository defines, and evaluating a recipe with an option it does not declare, or with a tag the option does not take, fails with `R073`. `--option` and `--prefer` accept any package name, because a build view may hold a package that the recipe repositories of the run do not build. `laft` passes the option values of a system to its local builds as `--option` and `--prefer`, or passes `--dep-options defaults` when the configuration sets `build { dep_options = defaults }`.

The build views are those of `plan`, `build` and `shell`, and of the steps of a stage that build into the store. With `--dep-options defaults`, they ignore the values of all three options, while `--set` still evaluates the recipes it names. `stage` evaluates its packages with the fixed values of both `--set` and `--option`, and ignores `--dep-options`. See [Package options and profiles](../guide/options).

A caller using the builder library may restrict which resident packages are eligible. The restriction applies to dependency planning, build keys and build views before built packages take precedence over seeds. Scheduled builds use one candidate snapshot for their key and view. Without a restriction, resident packages remain eligible as usual. The build runner may pass that restriction to `plan` or `build` with the internal `--store-admission FILE` argument. The file must be a regular versioned JSON record of at most 4 MiB. A supplied file that cannot be read or decoded stops the command. The runner uses the same policy for its own scans and seed lookups, the child build and any forced retry. For an owned name, only an explicitly admitted local index entry can be seeded from an index. A published entry cannot stand in for a missing merged output. For later build groups in the same run, the runner admits the exact store IDs of merged outputs only after verifying and publishing the packages and confirming they entered the build store.

Within one child build, an owned output can come from the recipe that the runner authorizes for that name and variant. A dependent can use the output only after that producer finishes successfully and the exact store ID is available. The runner checks the build group's fixed option values when matching an owned request to a resident or a producer. A clean build record does not substitute for a missing admitted output. Without an already admitted output, a needed producer rebuilds on each invocation, even if its previous record and artifacts remain intact. If recorded results require a retry, the runner rebuilds the merged group together rather than admitting results from the partial report.

When running with merged ownership, the runner can also reuse an owned package already in the build store or listed by the implicit local index. It checks the retained local buildinfo for the exact store ID and reevaluates the merged recipe with the package's own variant and option values. Only a matching recipe-input digest qualifies the package. An old sidecar can identify overlay provenance without qualifying the package for reuse or authorizing replacement. A build-directory report or a build record alone is not retained evidence.

Before ordering local build groups, the runner resolves the runtime dependencies of build-view packages. It follows dependencies of packages already in the store as well as packages it must seed. It imports selected package IDs and can order a separate producer group for a missing named runtime dependency. A planned output is not a store candidate. The runner checks its build views against the actual store again before starting each child. A runtime dependency that needs an output of the same group cannot add a new ordering edge inside the child.

## Options of builds

`build`, `shell`, `bootstrap` and `stage` share these:

| Option | Meaning |
|---|---|
| `--no-check` | Skip check phases. |
| `--jobs <N>` | The number of parallel jobs inside a build. Defaults to the number of CPUs. |
| `--workers <N>` | The number of builds of one run that may run at once, sharing the `--jobs` budget through a jobserver. `0`, the default, picks an eighth of the jobs, at least one. Only `build` and the store steps of `stage` run builds side by side. See [parallel builds](../guide/building#parallel-builds). |
| `--timeout-hours <HOURS>` | The longest one phase may run, from 1 to 8760 hours. 6 by default. |
| `--mirror <URL>` | Extra source mirrors, tried after the repositories' own. Repeatable. |

`plan` and `build` share these:

| Option | Meaning |
|---|---|
| `--rebuild` | Build the named packages even when they are up to date. |
| `--use-published <PKG>` | Let the dependents of this package use its published package instead of waiting for its build, which breaks a cycle. |

## Commands

### `laft-build eval <PACKAGE>`

Print the evaluated recipe of a package, with its rendered phase scripts and environment. Without a variant, every variant it builds is printed. The text header shows `replaced by <repo>` when a replacement wins. If the first supplied repository has no recipe for the name, the header shows `added by <repo>` for the first repository that supplies it. JSON still prints the evaluated recipes without display labels.

### `laft-build lint [PACKAGES]...`

Type check and evaluate recipes and run the recipe checks. Every package of the repositories by default.

### `laft-build plan [PACKAGES]...`

Show what would be built, in order, with the [rebuild trigger codes](../guide/building#building) `T1` to `T8`. Every package of the repositories by default.

### `laft-build build <PACKAGES>...`

Build packages, then everything the changes make stale.

| Option | Meaning |
|---|---|
| `--keep-work` | Keep the working tree of every build. |
| `--shell-on-failure` | Open a shell in the sandbox of a build that fails. |

### `laft-build fetch <PACKAGES>...`

Fetch and verify the sources of packages. Takes `--mirror`.

### `laft-build shell <PACKAGE>`

Run the phases of a build up to one phase, then open a shell in its sandbox. `--after <PHASE>` names the last phase to run, for example `configure`. Without it, the shell opens before the first phase.

### `laft-build check-repro [PACKAGES]...`

Rebuild the latest builds of packages elsewhere, with half the jobs, in the build view of the first build and without check phases, and compare the store ids of their outputs and their package files byte for byte. Every package is checked even when an earlier one differs or fails to rebuild. Without arguments, every package of the repositories that has a successful build.

### `laft-build bootstrap <PACKAGES>...`

Build packages in the given order without sandbox or build-side store, with the tools of a bootstrap system. The result is not hermetic and is unsuitable for normal publication. An intentional bootstrap repository may accept it with `laft-repo index --allow-bootstrap`. Dirty or unknown recipe provenance additionally requires `--allow-dirty`.

| Option | Meaning |
|---|---|
| `--target <DIR>` | The root of the bootstrap system, whose `usr/bin` provides the tools. Inside a chroot of that system, this is `/`. Required. |
| `--install <DIR>` | Install every build straight into this directory, a system under construction, instead of making packages. A package is up to date when its build key matches the one installed there. |
| `--unpack <DIR>` | Make packages as usual, then unpack all but the debug info into this directory, so that later builds there use them. A package is up to date when its build key matches the one unpacked there. |
| `--path <DIR>` | A directory to search for programs before the target's `usr/bin`, such as the `bin` directory of a cross toolchain. Repeat for more, searched in order. |
| `--dry-run` | Print what is up to date and what would be built, without building. |

### `laft-build stage <FILE>`

Run a bootstrap stage: build the packages of a [stage file](./recipe#stage-files) into a root, on the host or inside the root entered as a chroot, or into the build-side store, and run its scripts, in order. Finished steps and the finished packages of a step are skipped, so a failed run continues with the package or script that failed. A step that changed runs again, and so does every step after it. Logs go to `logs/stage/<stage>/` in the build root.

| Option | Meaning |
|---|---|
| `--target <DIR>` | The root the stage builds. It gets Laft's top-level layout. A stage that installs into the store has none, and every other stage needs one. |
| `--min-free-gib <GIB>` | The available memory, in GiB, that a build of a recipe whose CI runner is `big` waits for when it has never run, or always in a step with a root. After its first build, a store step uses the peak memory of its latest build instead. 6 by default. |
| `--dry-run` | Print what is up to date and what would run, without running. |
| `--rebuild` | Run every step, even the finished ones. |

### `laft-build seed <FILES>...`

Add package files that another build root made, such as the packages of a bootstrap, to the build-side store as seeds. A seed serves build views until a build here adds a package of the same origin and variant.

### `laft-build compare <DIR> <DIR> [--json]`

List the packages whose store ids differ between two build roots, one line each, sorted by identity. A package that only one root holds is listed with that root's directory. The command only reads the two stores, prints nothing for the packages the roots agree on, and exits `0` whether or not it found differences. With `--json`, the differences go to standard output as a JSON array.

### `laft-build interface [NAME] [--install]`

Print the host interface `laft/recipe`, `laft/recipe-repo` or `laft/stage`. With them, `stav check` and the Stav language server check recipes, repository descriptors and stage files without `laft-build`, against the same prelude, std catalog and `laft/target` module. They type check but do not evaluate, so `lint` still runs the recipe checks. The `laft/options` module is not part of them, because each package declares its own options. `--install` writes all three into `$XDG_DATA_HOME/stav/hosts/`, or `~/.local/share/stav/hosts/`, and prints their paths. A `stav.host` file in a directory names the interface that its files are checked against.

### `laft-build gc`

Remove working trees, staging files and old sources. `--sources-older-than <DAYS>` also removes cached sources not used for that many days.

## Buildinfo and recipe provenance

Every completed build writes a buildinfo file beside its packages. Formats 3 and 4 record `recipe_inputs`: the BLAKE3 of what the recipe itself contributed to the build. That is the recipe's evaluated `package` value, without the operational fields (`maintainers`, `update`, `cpe` and `ci`) and the source URLs, and with every path literal recorded as its path in the sandbox and the hash of its content. A field of the package, of its build style or of a block inside it, such as a `source` or `subpackage` block, is left out when its value equals its default, so a new or changed default in `laft-build` changes nothing. A rebuild caused only by a dependency, and the same recipe checked out somewhere else, keep the value. Setting a field to a value other than its default, or changing a file the recipe names, changes it. The recipe inputs are part of the build key, so such a change also rebuilds the package with trigger `T1`. `laft-build --json eval` shows them.

The build and repository tools read formats 1 through 4. Format 1 requires string repository commits. Formats 2 through 4 allow `null` for an unknown commit. Rewriting a legacy record without recipe inputs writes format 2. The writer uses format 3 for recipe inputs alone and format 4 when there is also overlay content evidence. Format 4 requires `recipe_inputs` and at least one `recipe_repos` entry with an `overlay` object. That object has `kind` set to `tree` for a filesystem tree or `snapshot` for a materialized snapshot, and `blake3` set to its `b3:` digest. Entries without that evidence omit `overlay`. Formats 1 through 3 do not allow `overlay`. Package, index and generation formats are unchanged.

`recipe_repos` records the contributing recipe repositories in repository order, with each repository's name, base commit and `dirty` flag. Repositories supplying only option declarations are included too. For ordinary repositories, VCS state is captured twice at the start of the build session: once before a fresh recipe evaluation, and once immediately after recipe inputs are copied. The fresh evaluation uses the supplied recipe's option values and variant. A mismatch, evaluation failure or observed state change prevents a clean claim. This also covers retained recipes whose scripts, imports, descriptors or option declarations have since changed. State is not sampled again when the build finishes.

Jujutsu metadata takes precedence over Git metadata, including in colocated repositories and when metadata belongs to an ancestor directory. An empty, conflict-free Jujutsu working-copy commit with exactly one parent records that parent's commit as clean. A nonempty working copy records the parent commit as dirty. Capturing Jujutsu state snapshots its working copy, which can create operations and rewrite the working-copy commit. Discovery and commit queries do not snapshot it again. Untracked files, merges, conflicts and command failures cannot count as clean. Harmless warnings on standard error do not make a successful state query dirty. Git-only repositories record `HEAD` and their working-tree status. Index entries marked assume-unchanged or skip-worktree conservatively make provenance dirty, even when ordinary status output is empty. Git repositories with configured nonempty clean or process filters, or with submodules, are conservatively dirty without running status, which could execute filter commands outside the sandbox. A repository without usable metadata records a `null` commit and `dirty: true`.

When `laft apply` builds from overlays, it evaluates and copies inputs from captured overlay roots. A path overlay's tree identity hashes the normalized tar archive used to stage that root. The archive sorts paths, normalizes ownership, timestamps and modes, and excludes `.git` and `.jj` metadata. A valid path overlay that the archive cannot represent still builds, but is recorded as dirty without a content identity. A URL overlay's snapshot identity is the digest of the compressed archive named by the accepted signed index. Apply verifies and extracts those bytes into protected staging instead of trusting the previously extracted cache. A backed overlay records `commit: null`, its typed content identity, and `dirty: false` unless the fresh recipe evaluation fails or differs. Overlay content evidence does not substitute for a clean VCS commit, so these builds still require `--allow-dirty` for publication. A cache hit retains evidence from the original build, not the current overlay tree.

Provenance queries run outside the recipe sandbox. Git filesystem monitoring and its untracked cache are disabled, and Jujutsu filesystem monitoring is disabled. Both commands discard all inherited `GIT_*` variables and `JJ_CONFIG`, then set only their explicit safety controls. Jujutsu automatic signing is disabled so snapshotting cannot invoke a configured signing program. Git system and global configuration are ignored, including their `safe.directory` and `core.excludesFile` settings. A foreign-owned Git repository that depends on a global `safe.directory` exception cannot be verified and is recorded as dirty. Files ignored only through a global `core.excludesFile` setting count as untracked and make the result dirty too. Repository configuration still applies except for these safety overrides. Capture prints one warning per contributing repository per build when configured Git clean/process filters or submodules force a conservative dirty result, or when Git provenance cannot be verified.

Provenance is outside the evaluated recipe, build key and package manifest. The same recipe and payload can therefore produce identical plans, build keys and store ids while their buildinfos have different repository commits, dirty flags or overlay content evidence. `Buildinfo::same_build` ignores the host, repository provenance and the wire format used to record them. Provenance differences remain in the serialized buildinfos without changing build equivalence. Equal keys do not imply equal buildinfos.

The [repository publication checks](./laft-repo#build-provenance-policy) reject dirty or unknown provenance by default. Legacy files with an empty `recipe_repos` list do not provide evidence of cleanliness and require `--allow-dirty`. Local builds used by `laft` remain available through its private local repository without applying release-publication restrictions.

## Locking and disk space

Every command that writes to the build root holds its lock for the whole run, so a second such run on the same build root fails at once. `eval`, `plan`, `lint`, `compare` and dry runs only read and take no lock. `build`, `check-repro`, `bootstrap` and `stage` need 10 GiB free in the build root and fail with `B031` otherwise.

## Exit status

| Status | Meaning |
|---|---|
| 0 | Success. |
| 1 | A build failed. |
| 2 | A usage or evaluation error. |
| 3 | The machine lacks something builds need, such as unprivileged user namespaces or free disk space. |
| 4 | Another run holds the lock of the build root. |

## `laft-repo`

`laft-repo` maintains package repositories on the build side. Its commands:

| Command | Meaning |
|---|---|
| `keygen` | Create a minisign key pair `PREFIX.key` and `PREFIX.pub`. |
| `index` | Add package files to a channel as a new index generation. |
| `sign` | Sign a channel's index with an online key, or `keys.json` with a root key. |
| `check` | Run the repository-wide checks over a channel's index. |
| `yank` | Withdraw a package from a channel with a reason, as a new generation. |
| `promote` | Copy the packages of one channel into another as a new generation, once the gates hold. |
| `keys` | Create or change `keys.json`, the list of online signing keys. |
| `publish` | Copy a repository to a static target directory in an order that is safe for readers. |

`--now <TIME>` uses a fixed RFC 3339 UTC time instead of the system clock for signing and every age check. Encrypted secret keys are decrypted with the password in `$LAFT_SIGNING_KEY_PASSWORD`, or in the variable `--password-env` names, or one typed at the terminal. `laft-repo` exits with 0 on success, 1 on failure or when a check reports an error, and 2 for a usage error.
