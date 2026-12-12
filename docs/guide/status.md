# Status and roadmap

<p class="lead">Laft is pre-release software, and no version of it has been released yet. It installs and boots in a virtual machine, its tools are covered by unit, integration and namespace tests, and its base system bootstraps from source. It is not ready for real hardware or for daily use, and nothing about its formats or commands is stable yet.</p>

## What works today

<span class="works">works</span> **Installing and booting.** `laft install` installs onto an empty ext4 root and a FAT32 EFI system partition. The machine boots under UEFI through Limine and `laft-boot` into runit, with every early service, a getty and the configured services. The [virtual machine test](./try-it) does this on every run, then boots a second time and checks that the first boot was recorded as good.

<span class="works">works</span> **Generations.** `laft apply`, `rollback`, `switch`, `gens`, `boot` and `gc` build, list, compare, switch and collect generations. Their integration tests run against temporary roots with a signed `file://` repository and real package files. The [virtual machine test](./try-it) applies a configuration with a new service and a new host name on the running machine, and checks without a reboot that the service runs and the host name changed.

<span class="works">works</span> **Boot counting and fallback.** New boot defaults are on trial, failed attempts are counted, and `laft-boot` falls back to the last good generation. The decisions are unit tested, including a power loss after every step of the fallback.

<span class="works">works</span> **The emergency shell.** When `laft-boot` cannot find the root device, when the check of the root filesystem leaves errors for a person to repair, and at a break point, the machine stops at a shell on the console. Leaving the shell of a failed step retries it, and leaving it at a break point continues the boot. When the check reports that the machine must reboot, `laft-boot` reboots the machine instead. A panic of `laft-boot` opens the shell once and then reboots. The [virtual machine test](./try-it) checks each of these paths on a booted machine.

<span class="works">works</span> **Crash safety.** Every transaction is journaled, and the tests interrupt transactions and live switches after every recorded step and check that recovery leaves a consistent system.

<span class="works">works</span> **The configuration.** The whole schema described in the [reference](../reference/system) is checked, validated and turned into a generation: packages, alternatives, users and groups, files in `/etc`, kernel modules and sysctl settings, filesystems, swap, LUKS volumes, the boot loader and initramfs, services and gettys.

<span class="works">works</span> **Configuration trust and secrets.** Run as root, `laft` refuses a configuration that anyone but root could change, along the whole path to every source file, unless `--allow-unsafe-permissions` allows it for that one run. A generation's readable `config.json` no longer holds password hashes. They live in a private record that only root can read, and the first `apply` after an upgrade cleans the records of older generations. The [virtual machine test](./try-it) checks, as an unprivileged user, that no password hash is readable anywhere under `/laft`. See [configuration trust](../reference/laft#configuration-trust) in the reference.

<span class="works">works</span> **Packages and repositories.** Package files, signed indexes with generation numbers that never decrease, two-level keys, mirrors with failover, and dependency resolution with explanations for every choice and every failure. `laft-repo resign` renews the signatures of a channel's indexes before they expire, without rebuilding or changing any package. Every build records the recipe repositories it came from, with their commits and whether their trees were clean, and `laft-repo index` refuses packages built from dirty or unknown recipes unless it is told to accept them. The [`laft-repo` reference](../reference/laft-repo) describes both.

<span class="works">works</span> **Package options and profiles.** Recipes declare build-time options, and a configuration fixes their values per package. A repository can publish profiles, prebuilt sets of option values that a machine follows with the `profile` of its `repo` block. A package that no repository publishes with the chosen values is built on the machine, with `laft apply --build-missing` or `build { missing = build }`, into a private local repository with a key of its own, and `laft repo serve` shares that repository with other machines. The option scenario of the [virtual machine test](./try-it), `tests/vm/run --options`, fixes options, builds the packages, serves them to a second machine that follows a profile, and rolls back and forward through the optioned generations.

<span class="works">works</span> **System overlays.** `laft apply` builds and installs packages from path overlays and signed URL recipe snapshots. The [overlay scenario](./overlays) builds a changed recipe, checks that the next apply builds nothing, and restores the signed base after removing the overlay. It also checks permission refusal, a standalone package, and a whole-recipe replacement on a booted system.

<span class="works">works</span> **Parallel builds.** `laft-build build` and `laft-build stage` run independent builds side by side, share one job budget between them through a jobserver, and admit each build by the memory its last build needed. Their results do not depend on the number of workers. In the latest run on the development machine, a stage 3 run with three workers produced all 254 packages byte for byte identical to those of the serial run, and built GCC in less than half the time. [Building packages](./building#parallel-builds) explains how.

<span class="works">works</span> **The bootstrap.** The 89 recipes of the base system bootstrap from a cross toolchain through all four stages, with their test suites in stage 3. The self-built system installs and boots in the virtual machine test. In the latest run on the development machine, `check-repro` found every package of stage 3 reproducible byte for byte.

## Implemented, but early

These exist and have unit or namespace tests, but have not yet been tested on a booted machine. The plan for those tests is in `tests/vm/README`.

- **Declared views and `laft-enter`.** Additional `/usr` trees and the setuid helper that enters them.
- **Rescue.** `laft rescue` and `laft chroot` from a rescue system.
- **LUKS, xfs, btrfs and f2fs roots** in `laft-boot`.
- **The service catalog.** `std/services` declares `sshd`, `dbus`, `seatd`, `elogind`, `dhcpcd`, `iwd`, `chronyd` and `nftables`, but most of the packages behind them have no recipes yet.

## Planned

<span class="planned">planned</span> **Static musl variants.** The `static` variant exists in the package format, the resolver and the builder, and the test system already runs static busybox and runit built against musl. The recipes of the base system build only the dynamic variant against glibc so far.

<span class="planned">planned</span> **Git sources.** The recipe schema has `git`, `commit` and `submodules` for sources fetched from a git repository at one commit, but `laft-build` refuses such a source until it can make a reproducible tarball of the checkout. Recipes use release tarballs meanwhile.

<span class="planned">planned</span> **User views.** Views that users declare and manage for themselves.

<span class="planned">planned</span> **Hosted, signed repositories.** The `core` repository in the base part points at a placeholder URL until an official repository is published. Until then, packages come from repositories you build and serve yourself.

<span class="planned">planned</span> **Real hardware.** Installs on physical machines, with the firmware, drivers and kernel configuration they need.

<span class="planned">planned</span> **A desktop.** `std/desktop` already describes a Wayland desktop for one user, with a choice of compositor, but its packages do not exist yet.

## Following along

The source is at [github.com/laft-linux/laft](https://github.com/laft-linux/laft), and the configuration language at [github.com/laft-linux/stav](https://github.com/laft-linux/stav). The fastest way to see where things stand is to run [the virtual machine test](./try-it) yourself.
