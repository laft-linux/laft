# The `laft-repo` command

`laft-repo` maintains signed package repositories. The commands below operate on a local repository directory. Use `laft-repo publish <REPO> <TARGET>` to copy the result to a static serving directory.

## Recipe snapshots

`--recipes <DIR>` on `index` and `check` names the recipe repository the packages were built from. `index` publishes it as the recipe snapshot of the new generation. The repository is opened under the label of its `recipe_repo` block.

When its `recipes.stav` extends other repositories, as an overlay does, pass the index of each of them with `--with-index`. Without it, both commands refuse the repository and name the missing base. The recipe snapshot of each base is the archive its index names, `recipes/<hash>.tar.zst`, found in the nearest directory above the index file that holds it, so pass the index from inside the base repository or a published copy of it. The archive must have the size and hash the index records. The overlay's recipes then merge into the base recipes as a system merges them, so the index of the overlay records the option declarations of the merged recipes, including those of the overlay's own `options.stav`, and the option checks evaluate the merged recipes. A base snapshot that extends other repositories itself is refused, and so are two bases that both have a recipe the overlay changes.

## Build provenance policy

`laft-repo index` validates incoming packages before publishing a new index generation. `laft-repo check` validates an existing channel. Both require readable buildinfo naming the package's store id, and both reject dirty, unknown or bootstrap provenance by default.

| Option on `index` and `check` | Permission |
|---|---|
| `--allow-dirty` | Accept dirty or unknown recipe provenance. Does not permit bootstrap builds. |
| `--allow-bootstrap` | Accept bootstrap builds. Does not permit dirty or unknown recipe provenance. |

A package that is both dirty and bootstrap-built needs both options. These options do not bypass unreadable, malformed, missing or unsupported buildinfo. CI001 reports disallowed provenance, and CI003 reports missing or invalid buildinfo.

Buildinfo formats 1 through 4 are readable. Format 1 requires string repository commits. Formats 2 through 4 also permit `null`, which represents unknown provenance. Format 3 requires `recipe_inputs` and format 4 also requires overlay content evidence in at least one `recipe_repos` entry. An `overlay` object must have a `kind` of `tree` or `snapshot` and a `blake3` digest. Older formats do not allow `overlay`. Package, index and generation formats are unchanged.

Clean evidence still requires a nonempty `recipe_repos` list, every repository marked `dirty: false`, and a full 40-character or 64-character hexadecimal commit for each repository. An empty legacy list, a null commit or a shortened commit is unknown, not clean. An overlay digest cannot substitute for a valid commit or override a dirty flag. It does not change the bootstrap policy.

Buildinfo is retained by store id. Two builds with identical package contents may have different provenance. Indexing validates every incoming record and any retained record, including its format, output id and bootstrap status. A valid clean incoming record for the same store id can replace dirty or legacy unknown retained evidence. A retained clean record never excuses a dirty incoming build, and it is not replaced by dirty incoming evidence even with `--allow-dirty`. Malformed or unreadable retained records must be repaired separately. Neither policy option bypasses those errors.

Replacement is atomic: the incoming bytes are copied to a temporary file in the buildinfo directory, synced, renamed over the retained file, and the directory is synced. An interruption leaves a complete old or new record, not a partially written retained file. A failed copy removes its temporary file, and a later attempt removes any temporary file left by an interrupted copy. Package bytes and store ids do not change.

`laft-repo promote` reruns strict checks on the source channel and accepts neither override. A report produced with permissive checks is not sufficient to promote dirty, unknown or bootstrap builds. To recover a channel with legacy unknown evidence, rebuild its packages from clean recipe repositories and re-index the clean output into that channel, including packages already listed under the same store ids. This replaces valid legacy records without deleting them by hand or permitting unrelated dirty builds. Run a strict `check` afterward and use that report for promotion. Merely re-indexing the legacy evidence with `--allow-dirty` does not make it clean or promotable.

CI001 and CI003 findings identify retained evidence as `buildinfo/<id>.json` and incoming evidence by its basename. Text and JSON reports do not include local absolute buildinfo paths.

The private local repository maintained by `laft` intentionally accepts local builds without these release-publication restrictions.

## `laft-repo resign`

Renew a channel's signed indexes without rebuilding packages or changing their contents:

```text
laft-repo resign --repo <DIR> --channel <CHANNEL> --key <FILE>
    [--arch <ARCH>] [--root-key <FILE>]
    [--if-expires-within <DURATION>] [--expires-in <DURATION>]
    [--keep-snapshots <N>] [--password-env <VAR>] [--now <TIME>] [--json]
```

Without `--arch`, every published architecture of the channel is included. Each architecture's base index and all its profile indexes are considered independently. Other channels are untouched. A channel without matching indexes is an error.

| Option | Meaning |
|---|---|
| `--repo <DIR>` | Required local repository directory. |
| `--channel <CHANNEL>` | Required channel, for example `current` or `testing`. |
| `--key <FILE>` | Required minisign secret key for the renewed indexes. |
| `--arch <ARCH>` | Limit renewal to this architecture and all its profiles. |
| `--root-key <FILE>` | Minisign public key authenticating the repository. Required when `keys.json` exists. In direct mode, defaults to the public half of `--key`. |
| `--if-expires-within <DURATION>` | Renew an index only when its expiry is at or before the signing time plus this window. Expired indexes qualify. Without this option, renew every selected index. |
| `--expires-in <DURATION>` | New lifetime, greater than zero and at most `30d`. Defaults to `14d`. |
| `--keep-snapshots <N>` | Retain this many snapshots per renewed index, at least one. Defaults to 10. Skipped indexes are not pruned. |
| `--password-env <VAR>` | Environment variable holding the secret key's password. Defaults to `LAFT_SIGNING_KEY_PASSWORD`. If unset, encrypted keys prompt at the terminal. |
| `--now <TIME>` | Use this RFC 3339 UTC time for signing and window checks instead of the system clock. Also accepted before the subcommand. |
| `--json` | Print a JSON array instead of one text line per index. |

Durations are nonnegative integers followed by `s`, `m`, `h` or `d`, such as `90s`, `30m`, `24h` or `7d`. A zero window renews indexes that have already expired or expire exactly at the signing time.

### Authentication and preservation

Every selected entry point must have a valid signature, even when its expiry would cause it to be skipped. An unsigned or tampered index is an error, not an opportunity to sign it again. The signed repository, channel, architecture, profile and generation must match the index and its location.

When `keys.json` exists, its signature is verified with `--root-key`. Existing indexes may be signed by that root or a listed, nonrevoked online key whose validity window contains their original signing time. The replacement signing key must also be trusted and valid at the new signing time. This permits renewal with a new online key while the previous key remains listed and nonrevoked. An index signed by a revoked key cannot be renewed, even with a different trusted signing key. Recover from revocation by reviewing the package inputs and generating a fresh index with `laft-repo index` and a trusted, nonrevoked key, then publish it with `laft-repo publish`. Direct-mode key replacement requires `--root-key` to name the previous trusted public key and cannot introduce an unrelated signing key without a trusted key list.

Renewal validates the signed envelope and the numeric preservation rules below, not package contents or the full index body schema. It does not check that package files exist or that their metadata, dependencies or defaults are valid. Use `laft-repo check` to validate the repository separately.

Only `generation`, `timestamp` and `expires` change in a renewed index. Packages, defaults, withdrawn packages, options, recipe references, profile values and unknown JSON members are preserved, including nested members. Renewal does not sort package lists, prune old withdrawn packages or rewrite pool, buildinfo or recipe files. Preserving an unknown member does not make it readable by clients that reject that member.

JSON numbers anywhere in the document, including unknown nested members, must be integers in the inclusive range `-2^53` through `2^53`. Fractional numbers, floating-point notation (including `1.0` and `1e0`) and larger integers are refused before any writes, even if the expiry window would skip that index. This restriction prevents rounding during canonical serialization. Values are never silently rounded, converted to strings or wrapped in another JSON representation. The document is reserialized as canonical JSON, so original whitespace and string escape spelling are not preserved.

The new generation is the UTC signing time in seconds. It must exceed both the current entry point's generation and every retained snapshot generation for that particular index. A clock that has not advanced far enough causes an error. The new timestamp is the signing time and the new expiry is that time plus `--expires-in`.

All selected indexes and replacement signatures are prepared before any repository file is written. Authentication and timing errors therefore leave the repository untouched. Each renewed index is written as a durable snapshot and signature first, followed by the entry point and its signature. Old snapshots are pruned last. A pruning failure after the entry point and its signature have been durably published produces a warning, not an error. The command continues with the remaining indexes and exits successfully if there are no publication errors. Fix the cleanup problem and remove excess old snapshots or let a later renewal prune them. A publication I/O failure stops the command. Earlier indexes may already have been renewed, and an entry point whose publication has not started remains unchanged. Entry points and signatures are separate atomic files, so readers can briefly see a mismatched pair and must retry or use the signed snapshot.

After a partial publication across architectures or profiles, fix the I/O problem and rerun `resign`. Use a signing time strictly later than every completed or partially written snapshot generation, including snapshots from the failed attempt. In particular, advance `--now` if it was supplied. An expiry window may skip indexes already renewed. Without a window they are renewed again. If publication stopped between replacing an entry point and its signature, restore a matching, authenticated index and signature pair from that index's completed snapshot before rerunning. `resign` deliberately refuses to bypass verification of a mismatched pair.

### Scheduled renewal

For a repository using online keys:

```sh
laft-repo resign --repo /srv/repo --channel current \
  --key /run/keys/online.key --root-key /srv/keys/root.pub \
  --if-expires-within 7d
```

For a direct-mode repository, use its existing signing key and omit `--root-key`. No separate root secret key is needed for either form of renewal.

An index expiring more than seven days from now is skipped. An index expiring exactly seven days from now is renewed. Skipping every index exits successfully without writing, pruning or changing repository file timestamps. The signing key is still loaded and decrypted before checking the window, so scheduled runs need access to it and may prompt for its password even when every index will be skipped.

### Output and exit status

Text output identifies each renewed or skipped index, its resulting generation and its expiry. Skipped lines end with `(expires later than the window)`. `--json` emits an array in deterministic channel, architecture and profile order. Each item has this shape:

```json
{
  "channel": "current",
  "arch": "x86_64-v3",
  "profile": null,
  "action": "resigned",
  "previous_generation": 1795219200,
  "generation": 1795824000,
  "expires": "2026-12-12T00:00:00Z"
}
```

`profile` is the profile name or `null` for the base index. `action` is `resigned` or `skipped`. For a skipped index, `generation` and `expires` describe the unchanged entry point. When snapshot cleanup fails after successful publication, the affected item also has a `warnings` array of strings describing the failure. This field is omitted when empty. Warnings are also printed on standard error, including in JSON mode.

Exit status is 0 on success, including a run that skips every index or reports only cleanup warnings, 1 on an operational error, and 2 on an invalid command line. Errors are printed on standard error.
