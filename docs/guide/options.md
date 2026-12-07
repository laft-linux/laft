# Package options and profiles

<p class="lead">A package option is a typed switch that a recipe declares and a configuration sets, such as the mood of a greeting or a library built to shout. Every set of option values is a different package with its own store id. Repositories publish the default values and a few chosen alternatives, profiles publish whole sets of values across many packages, and a machine builds what nobody publishes. The outputs here come from the option scenario of the <a href="./try-it">virtual machine test</a>, <code>tests/vm/run --options</code>.</p>

## Declaring options

A recipe with options has an `options.stav` file next to its `package.stav`. It holds sum types and one struct named `Options`. This is the file of the test's `greeting` recipe:

```stav
## The mood the greeting is in.
type Mood = calm | loud

struct Options {
  ## Print the greeting twice.
  twice: Bool = false

  ## The mood the greeting is in.
  mood: Mood = calm
}
```

An option is a `Bool` or a sum type of bare tags declared in the same file. Every field has a `##` doc comment whose first line is at most 80 characters, and a default written as `true`, `false` or a bare tag. Option names are lowercase letters, digits and `_`, a recipe declares at most 32 options, and the file has no imports, functions or other declarations. `laft-build` refuses a file that breaks one of these rules with `R072`.

The recipe reads the values through the module `laft/options`, whose value has the type `Options`:

```stav
import "laft/options" as opt

package greeting {
  ...
  phases {
    install = """
      mkdir -p "$DESTDIR/usr/share/greeting"
      {
        printf '%s\n' "The greeting is #{opt.mood}."
        #{if opt.twice { "printf '%s\\n' twice" } else { ":" }}
      } > "$DESTDIR/usr/share/greeting/greeting.txt"
    """
  }
}
```

`laft-build` evaluates the recipe once for every set of values it builds, each time with the matching `laft/options` value. A recipe without `options.stav` has no options, and its packages keep the store ids they had before options existed.

## Setting options

The `package` block of the configuration sets options, with one block per recipe. Its schema is generated from the option declarations that the indexes of the enabled repositories carry, so an option that does not exist, or a tag that an option does not take, is an ordinary type error. `laft options package.greeting` lists the options of a package from the indexes synced on the machine.

The test machine adds `greeting` and `hello` to its packages and sets these values:

```stav
system {
  ...
  package {
    greeting {
      mood = loud
      twice = true
    }
    libgreet {
      shout = true
    }
    hello {
      banner = true
    }
  }
}
```

A value written plainly or with `force(...)` is **fixed**, and the resolver only takes packages built with that value. A value written with `default(...)` is **preferred**, and so is the value a [profile](#profiles) gives. The resolver starts from the preferred values but may choose another value when a dependency needs one. Every option the configuration leaves out is preferred at its declared default. A `view` block has a `package` block of its own, whose values merge over those of the system for that view only.

## When nobody publishes the values

The default index of the test repository publishes the three packages with their defaults only, so the first `apply` refuses and says what would have to be built:

```console
# laft apply --yes
evaluating  /etc/laft/system.stav  2 files  17 ms
error[S011]: error[S011]: view "system": no repository publishes greeting with mood=loud, twice=true
    mood=loud set at /etc/laft/system.stav:54:14
    twice=true set at /etc/laft/system.stav:55:15
    published: greeting 1.0-r1 (defaults)
    hint: set `build.missing = build` to build it on this machine,
          or run `laft apply --build-missing` once
```

The command exits with status 4, a resolution error, and builds nothing. `--build-missing` allows the builds for one run of `plan`, `apply`, `upgrade` or `view build`:

```console
# laft apply --yes --build-missing
evaluating  /etc/laft/system.stav  2 files  6 ms
resolving   system
generation 2 (from 1)
  system            = unchanged
  build from recipe snapshots
    + greeting 1.0  greeting
    + hello 1.0  hello
    sources 3.2 KiB

  download 0 B - store +0 B - 0 packages

...
building    greeting from a recipe snapshot
/laft/build/out/greeting-1.0-r1.x86_64-v3.lpkg: aoycxzdyxdbnoi4cq2s52dzf6l6qmkrj-greeting-1.0
building    libgreet from a recipe snapshot
/laft/build/out/libgreet-1.0-r1.x86_64-v3.lpkg: jfkhjqsxunx33qyio75ppwfqx3n3muqf-libgreet-1.0
building    hello from a recipe snapshot
/laft/build/out/hello-1.0-r1.x86_64-v3.lpkg: k2xkn4dx3wmzkzpvds323zhn7alyjmb4-hello-1.0
resolving   system
...
assembling  generation 2  98 ms
boot        entry 2 installed
activating  ok mount ok switch ok views ok etc ok accounts ok services ok unmount
done        generation 2 is active and default
```

To allow builds on every run, set it in the configuration:

```stav
system {
  build { missing = build }
}
```

A local build takes the recipes from the recipe snapshot that the package's index names, checks the snapshot against the hash in the signed index and unpacks it below `/laft/cache/recipes`. It then runs `laft-build` as the `laft-build` system account in the build root `/laft/build`, with the same sandbox as every other build. Only the step that adds the results to the local repository runs as root, and it verifies every package file first.

### Build dependencies follow the system

`hello` links against `libgreet`. The configuration fixes `shout = true` for `libgreet`, so the build view of `hello` holds a `libgreet` built that way. No repository publishes one, which is why the run built `libgreet` too, although the plan listed only `greeting` and `hello`. The installed `hello` records what its build view contained:

```console
# cat /usr/share/greeting/greeting.txt
The greeting is loud.
twice
# cat /usr/share/hello/banner.txt /usr/share/hello/hello.txt
The banner flies.
shout=true
```

This is `build { dep_options = context }`, the default: the build dependencies of a local build resolve with the option values of the view the package is built for, so a build sees the same features that the running system has. A local build for the initrd uses the system view's option context. A split used as a build dependency must record the values fixed for both its recipe origin and its output name. This also applies to transitive dependencies and capability providers. When repositories offer the same split from different recipe origins, each candidate is ranked using its origin's declarations. For an option that origin declares and neither name fixes, a preference for the output name overrides a preference for the origin, which in turn overrides the declared default. Among candidates of the same version, revision and variant, fewer deviations from those values rank first. The build view and link key use the same ordering. Requests with different dependency option settings run in separate build groups, even when they use the same recipes. `dep_options = defaults` resolves build dependencies with the declared defaults instead, which can save builds when the difference does not matter for what is built.

A build request passes only options the target recipe declares. A preference for an undeclared option has no effect. A fixed value or a direct request for a missing option rules out the build. A transitive runtime dependency may still match when the option is absent, just as it can match a published package that does not record the option.

The results stay in the local repository, so the next `apply` builds nothing:

```console
# laft apply --yes
evaluating  /etc/laft/system.stav  2 files  6 ms
resolving   system
system is up to date
```

### The local repository

Local builds go into a repository at `/laft/local`, with the layout of every other repository and an index signed by a key that the first local build generates in `/laft/state/local.key`. Laft adds this repository on its own, so no configuration block describes it. A configured `repo local` is a separate, followed repository. When Laft selects one of its packages or recipe snapshots, it fetches it from the configured source, even when the implicit local index also lists the same package.

## Profiles

A profile is a named set of option values across many recipes, which a repository publishes as complete indexes of their own. A recipe repository declares its profiles in `recipes.stav`. The test repository has one:

```stav
## A greeting in a loud mood.
profile loud {
  package greeting {
    options {
      mood = "loud"
    }
  }
}
```

Each entry sets one option, with a `Bool` literal or the tag as a string. `laft-repo index --profile loud` writes the profile's index below `channels/<channel>/<arch>/profiles/loud/`, next to the default index of the channel. A machine follows the profile with `profile` in its `repo` block:

```stav
repo core {
  url     = "file:///repo"
  key     = "<the root key of the repository>"
  profile = "loud"
}
```

The machine then syncs the profile's index instead of the default index of the channel. The profile's values become preferred values, as if the configuration had set them with `default(...)`, so the configuration can still fix any option differently.

`publish` blocks in `recipes.stav` are the other way to publish values. Each block is one extra option set of one recipe, for a single package that many users change on their own.

## Sharing local builds

`laft repo serve` serves the local repository read-only over HTTP, so one machine can be the binary cache of others. `laft repo key local` prints the public key of the local repository, the base64 line that the configuration of another machine needs. In the test, the first machine serves its builds on the loopback interface:

```console
# laft repo serve --listen 127.0.0.1:7979 &
```

A second machine, installed below `/srv/guest`, follows the `loud` profile of the core repository and adds the served repository like any other:

```stav
system {
  hostname = "guest"
  packages = [busybox:static, runit:static, limine, laft, greeting]
  repo core {
    url = "file:///repo"
    key = "<the root key of the repository>"
    profile = "loud"
  }
  repo local {
    url = "http://127.0.0.1:7979"
    allow_http = true
    key = "<the output of laft repo key local>"
  }
  ...
}
```

It installs without building anything:

```console
# laft --root /srv/guest apply --yes
syncing     core  generation 1795755852 (1m 3s old)
syncing     local  generation 3 (0s old)
evaluating  /srv/guest/etc/laft/system.stav  1 file  11 ms
resolving   system
generation 1
  system
    + busybox:static  1.37.0-r1
    + greeting        1.0-r1
    + laft            0.1.0-r1
    + limine          11.2.1-r1
    + linux           7.2.13-r1
    + runit:static    2.3.1-r1
...
  download 26.2 MiB - store +44.0 MiB - 6 packages

...
assembling  generation 1  188 ms
boot        entry 1 installed
activating  ok etc ok accounts
done        generation 1 is the default for the next boot
```

The served index is signed with the local key, and the client checks it like every index. Trusting that key means trusting the builds of the serving machine, so copy it to each client over a channel you already trust. The server answers only `GET` and `HEAD` for regular files below `/laft/local`. It lists no directories, follows no symlinks and accepts no uploads. It answers range requests, so interrupted downloads resume. It serves at most 64 connections at a time, at most 8 of them from one address. Every request is reported on standard error unless `--quiet` is given. Before it starts serving, it signs the index again when the index would expire within a day.

## Moving between option sets

Options are part of the package, so changing them is an ordinary apply, and every generation keeps the packages it was built with. Back on the first machine, the next boot runs generation 2. Setting the greeting back to its defaults installs the published package:

```console
# laft apply --yes --build-missing
evaluating  /etc/laft/system.stav  2 files  17 ms
resolving   system
generation 3 (from 2)
  system
    ~ greeting  1.0-r1 rebuilt

  download 704 B - store +22 B - 1 package

storing     1 package
...
done        generation 3 is active and default
# cat /usr/share/greeting/greeting.txt
The greeting is calm.
```

`--build-missing` builds nothing here, because the repository publishes the default set. A rollback returns to the loud generation, and its packages are still in the store:

```console
# laft rollback
activating  ok mount ok switch ok views ok etc ok accounts ok services ok unmount
done        generation 2 is active and default
# cat /usr/share/greeting/greeting.txt
The greeting is loud.
twice
```

## Building with options

`laft-build` takes option values before the command. `--set greeting.mood=loud` evaluates the recipe with a value, `--option` and `--prefer` fix or prefer values in the build views, and `--dep-options defaults` resolves the build views with the declared defaults. The test builds the packages of its profile index like this, with a build root and recipe repository of its own:

```sh
laft-build --root <build root> --recipes <recipe repository> \
  --set greeting.mood=loud --set greeting.twice=true --set libgreet.shout=true \
  build greeting libgreet hello
```

The [`laft-build` reference](../reference/laft-build#package-options) describes each of them.
