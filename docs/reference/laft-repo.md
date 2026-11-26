# The `laft-repo` command

`laft-repo` maintains signed package repositories. The commands below operate on a local repository directory. Use `laft-repo publish <REPO> <TARGET>` to copy the result to a static serving directory.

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

When `keys.json` exists, its signature is verified with `--root-key`. Existing indexes may be signed by that root or a listed, nonrevoked online key whose validity window contains their original signing time. The replacement signing key must also be trusted and valid at the new signing time. This permits renewal with a new online key while the previous key remains listed. Direct-mode key replacement requires `--root-key` to name the previous trusted public key and cannot introduce an unrelated signing key without a trusted key list.

Only `generation`, `timestamp` and `expires` change in a renewed index. Packages, defaults, withdrawn packages, options, recipe references, profile values and unknown JSON members are preserved, including nested members. Renewal does not sort package lists, prune old withdrawn packages or rewrite pool, buildinfo or recipe files. Preserving an unknown member does not make it readable by clients that reject that member.

The new generation is the UTC signing time in seconds. It must exceed both the current entry point's generation and every retained snapshot generation for that particular index. A clock that has not advanced far enough causes an error. The new timestamp is the signing time and the new expiry is that time plus `--expires-in`.

All selected indexes and replacement signatures are prepared before any repository file is written. Authentication and timing errors therefore leave the repository untouched. Each renewed index is written as a durable snapshot and signature first, followed by the entry point and its signature. Old snapshots are pruned last. A publication I/O failure stops the command. Earlier indexes may already have been renewed, and an entry point whose publication has not started remains unchanged. Entry points and signatures are separate atomic files, so readers can briefly see a mismatched pair and must retry or use the signed snapshot.

### Scheduled renewal

For a repository using online keys:

```sh
laft-repo resign --repo /srv/repo --channel current \
  --key /run/keys/online.key --root-key /srv/keys/root.pub \
  --if-expires-within 7d
```

For a direct-mode repository, use its existing signing key and omit `--root-key`. No separate root secret key is needed for either form of renewal.

An index expiring more than seven days from now is skipped. An index expiring exactly seven days from now is renewed. Skipping every index exits successfully without writing, pruning or changing repository file timestamps.

### Output and exit status

Text output identifies each renewed or skipped index, its resulting generation and its expiry. `--json` emits an array in deterministic channel, architecture and profile order. Each item has this shape:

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

`profile` is the profile name or `null` for the base index. `action` is `resigned` or `skipped`. For a skipped index, `generation` and `expires` describe the unchanged entry point.

Exit status is 0 on success, including a run that skips every index, 1 on an operational error, and 2 on an invalid command line. Errors are printed on standard error.
