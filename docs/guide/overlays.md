# System overlays

An overlay is a recipe repository you add to a system. It can change a published recipe, add a package, or supply a whole replacement. `laft apply` builds the packages your system selects from the overlay and installs the results. You do not need `--build-missing` for those packages. The ordinary policy for missing builds still applies to packages outside the overlay.

The examples use `greeting` from the signed `core` repository of the [QEMU fixture](./try-it). The overlay scenario runs the same path overlay examples on a booted system:

```sh
tests/vm/run --overlays
```

On another system, choose a package whose owning repository publishes a recipe snapshot and adapt the recipe and patch to it. Make the configuration edits inside the existing `system { ... }` block in `/etc/laft/system.stav`. Keep the other packages and settings. Apply the configuration as root.

## Change a recipe and add a patch

Add `greeting` to the system's `packages` list and run `laft apply --yes` to install the published version. Then create this tree:

```text
/etc/laft/overlays/mine/
├── recipes.stav
└── recipes/greeting/
    ├── package.stav
    └── patches/0001-overlay-marker.patch
```

Set `recipes.stav` to:

```stav
recipe_repo mine {
  extends = ["core"]
}
```

The `extends` entry uses the name of the configured package repository, `core`. The matching `recipes/greeting/package.stav` changes only the version, patch list and install step:

```stav
package greeting {
  version = force("2.0")
  patches = [./patches/0001-overlay-marker.patch]

  phases {
    post_install = """
      cp "$SRC/overlay-marker.txt" "$DESTDIR/usr/share/greeting/overlay-marker.txt"
    """
  }
}
```

Use `force("2.0")` to override the base recipe's scalar version. Without `force`, two different values for the same field conflict. The `patches` list instead appends the new patch after the base's patches. Paths are relative to the file that declares them. The builder runs the patches before the recipe phases. This patch creates a file in the source tree that the new `post_install` phase copies into the package.

Write `recipes/greeting/patches/0001-overlay-marker.patch`:

```diff
--- /dev/null
+++ b/overlay-marker.txt
@@ -0,0 +1 @@
+overlaid by mine
```

Enable it in the system configuration:

```stav
  overlay mine { path = ./overlays/mine }
```

The path is relative to the configuration directory. Keep the tree owned by root, and make sure only root can write to its files and to the directories leading to it. If Laft names a group-writable file, restore its permissions before applying again. For example:

```sh
chmod g-w /etc/laft/overlays/mine/recipes/greeting/package.stav
```

Apply it, inspect the active payload and compare the recipes:

```sh
laft apply --yes
cat /usr/share/greeting/base-marker.txt /usr/share/greeting/overlay-marker.txt
laft overlay list
laft overlay diff mine greeting
laft apply --yes
```

The first apply builds `greeting` 2.0 from the merged recipe and installs both markers. `overlay list` shows `mine` extending `core` and contributing `greeting`. `overlay diff` shows the version and other field changes. The second apply says `system is up to date` and builds nothing. The inspection commands read cached metadata. If a required recipe snapshot is not yet cached, run `laft check --refresh`.

Remove the `overlay mine` block and run `laft apply --yes` again. Laft installs the signed `greeting` 1.0 again, with the base marker but without the overlay marker. You can leave the overlay files on disk. Removing the block also prevents selecting stale overlay builds from the local repository.

## Add a package in a standalone overlay

An overlay can add a recipe for a name that no configured package repository lists. If it only adds packages, it does not need a base. Create `/etc/laft/overlays/standalone/recipes.stav` with an empty `extends` list, which is the default:

```stav
recipe_repo standalone {
}
```

A new package needs a complete recipe. Under that overlay, put the following in `recipes/overlay-tool/package.stav`:

```stav
package overlay-tool {
  version  = "1.0"
  summary  = "A package that only an overlay supplies"
  homepage = "https://example.org/overlay-tool"
  license  = [MIT-0]

  empty = true
  build custom {}
  env        = { LD_LIBRARY_PATH = "/usr/lib" }
  split = []

  recipe_files = [./files/tool.sh]

  phases {
    install = """
      mkdir -p "$DESTDIR/usr/bin"
      cp "$RECIPE/files/tool.sh" "$DESTDIR/usr/bin/overlay-tool"
      chmod 555 "$DESTDIR/usr/bin/overlay-tool"
    """
  }
}
```

The `recipe_files` entry copies the named file into the build, where the recipe reads it under `$RECIPE`. Put this script in `recipes/overlay-tool/files/tool.sh`:

```sh
#!/usr/bin/sh
echo "overlay-tool ${1:-ready}"
```

Add `overlay-tool` to the system's `packages` list, and add the block:

```stav
  overlay standalone { path = ./overlays/standalone }
```

```sh
laft apply --yes
overlay-tool
laft overlay list
```

The command prints `overlay-tool ready`, and the listing marks the recipe `added by standalone`. A standalone overlay cannot reuse a name listed by a configured repository. Choose a new name, or explicitly extend the owner if you intend to change or replace its recipe.

## Replace a recipe completely

To discard the base recipe instead of merging with it, list the recipe name in `replace`. Use `/etc/laft/overlays/replacement/recipes.stav`:

```stav
recipe_repo replacement {
  extends = ["core"]
  replace = ["greeting"]
}
```

The replacement must extend the repository that owns the name. Write the whole recipe at `recipes/greeting/package.stav` in the replacement tree. The base supplies no fields, options, or patches, so the version does not need `force`:

```stav
package greeting {
  version  = "3.0"
  summary  = "A greeting that an overlay replaces completely"
  homepage = "https://example.org/greeting"
  license  = [MIT-0]

  empty = true
  build custom {}
  env        = { LD_LIBRARY_PATH = "/usr/lib" }
  split = []

  phases {
    install = """
      mkdir -p "$DESTDIR/usr/share/greeting"
      printf "The greeting is replaced.\n" > "$DESTDIR/usr/share/greeting/greeting.txt"
    """
  }
}
```

The explicit library path in the standalone and replacement examples is for the minimal QEMU fixture's build tools. It is not an overlay requirement.

Leave `greeting` in `packages`, leave `mine` disabled or removed, and enable the replacement. It can run beside the standalone overlay:

```stav
  overlay replacement { path = ./overlays/replacement }
```

```sh
laft apply --yes
cat /usr/share/greeting/greeting.txt
laft overlay list
```

The text is now `The greeting is replaced.` and neither patch marker is present. The listing marks `greeting` as `replaced by replacement`. If several enabled overlays contribute recipes to a replaced name, the last contributing recipe in application order supplies the whole recipe.

## Share recipes as a signed URL overlay

Use [`laft-repo`](../reference/laft-repo#recipe-snapshots) to sign and publish the recipe snapshot. The machine builds from the recipes, not from binary packages in the overlay's index. An overlay-only repository can publish an index with no package inputs.

For `mine`, use the `current` channel and pass the index of `core` with `--with-index`. Pass one index for each repository in the descriptor's `extends` list. Keep each index inside its repository tree so `laft-repo` can find the recipe archive it references. A standalone overlay does not need `--with-index`.

```sh
laft-repo keygen --out overlay-key
laft-repo index --repo overlay-repo --name mine --channel current \
  --key overlay-key.key --recipes /etc/laft/overlays/mine \
  --with-index /srv/core/channels/current/x86_64-v3/index.json.zst
laft-repo publish overlay-repo public-overlay
```

Keep `overlay-key.key` private. Serve `public-overlay` over HTTPS, or use a `file://` URL for a local published directory. On the client, replace the `path` block with a `url` and the public key line from `overlay-key.pub`. The block name must match the name in the signed index:

```stav
  overlay mine {
    url = "https://packages.example.org/overlays/mine"
    key = "<public key line>"
  }
```

Obtain the public key through a channel you trust. Laft verifies the signed index and the recipe snapshot it names. Keep the base package repository configured separately. Run `laft check --refresh` to fetch and check the overlay, then `laft apply --yes` to build and install the selected packages.
