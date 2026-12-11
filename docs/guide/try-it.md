# Try it in QEMU

<p class="lead">The repository carries an end-to-end test that builds a few packages, publishes them as a signed repository, installs a Laft system onto a disk image and boots it under UEFI. Run it once with <code>--keep</code>, and the disk image and the machine's firmware variables stay behind for you to boot and explore.</p>

## What you need

- An x86-64 Linux host. Nothing runs as root.
- [rustup](https://rustup.rs). The repository pins its toolchain in `rust-toolchain.toml`, including the `x86_64-unknown-linux-musl` target, and rustup installs it on first use.
- `qemu-system-x86_64` with its UEFI firmware at `/usr/share/qemu/edk2-x86_64-code.fd` and `/usr/share/qemu/edk2-i386-vars.fd`. The test looks for the firmware at exactly those paths.
- The musl cross compiler `x86_64-linux-musl-gcc` and its tools, which the static Laft binaries and the static packages are built with.
- `gcc`, `make` and `zstd`, which the package builds use from the host, and `sfdisk`, `mkfs.vfat` and `mkfs.ext4`, which make the disk image.
- `/usr/bin/patch` and `/usr/bin/chmod` for the minimal system's build fixtures.
- 1.5 GiB of available memory for each machine, and 10 GiB of free disk space in `~/.cache`, which `laft-build` checks before it builds.
- `/dev/kvm`, ideally. Without it the machines are emulated, and everything takes about ten times longer.
- A network connection for the first run, which downloads the pinned sources.

Laft depends on [Stav](https://github.com/laft-linux/stav). Its `main` branch can use Stav changes that are not released yet, so clone both into the same directory and tell Cargo to use the Stav checkout instead of the release on crates.io:

```sh
cd ~
git clone https://github.com/laft-linux/stav
git clone https://github.com/laft-linux/laft
cd laft
mkdir -p .cargo
printf '[patch.crates-io]\nstav = { path = "../stav/crates/stav" }\n' > .cargo/config.toml
```

## Run the test

```sh
tests/vm/run --keep
```

`tests/vm/run` builds the static Laft binaries with four jobs, then runs `laft-vmtest`, the harness in `tests/vm/src`. Every step prints a line, and the run ends with:

```text
laft-vmtest: ok: generation 1 is still good
laft-vmtest: ok: nothing is bad
laft-vmtest: ok: runit stage 3
laft-vmtest: ok: the power off
laft-vmtest: ok: the machine powered off
laft-vmtest: passed
```

The first run downloads and builds its packages. Later runs find them up to date and finish in well under a minute with KVM.

### What it does

1. **Build.** `laft-build` builds busybox and runit as static packages from the recipes in `tests/vm/recipes`, and packages Limine and a prebuilt kernel. Every source is pinned by URL and SHA-256 and verified before use. These builds use the host's compiler in bootstrap mode, without the sandbox, which is fine for a test and never used for published packages.
2. **Publish.** The Laft binaries become the `laft` package, and `laft-repo` signs all five packages into a `file://` repository with a fresh key.
3. **Install.** A GPT disk image gets an empty FAT32 EFI system partition and an empty ext4 root. An installer machine boots the kernel directly, mounts both filesystems, runs `laft hardware --write` to describe them, and runs `laft install` with the configuration in `tests/vm/system.stav`.
4. **Boot.** The disk boots through the UEFI firmware, Limine and `laft-boot` into runit. The harness watches the serial console for every stage, logs in as root, and checks that every early service succeeded, that `/run/laft/system` points at generation 1, and that `/laft` is mounted read-only, `nosuid` and `nodev`.
5. **Boot again.** A second boot checks that the first one was recorded as good in `/laft/state/boot.json`.
6. **Apply live.** A third boot, from a copy of the disk, adds a service and changes the host name in `/etc/laft/system.stav`, runs `laft apply`, and checks without a reboot that the service runs and that `uname -n` prints the new name. The copy is removed afterwards, so the kept image is the system as it was installed.

Everything lives in `~/.cache/laft-vm`. The disk image, the firmware variables and the console log of each machine are in `~/.cache/laft-vm/work`:

| File | Contents |
|---|---|
| `disk.img` | The installed system, kept by `--keep` |
| `vars.fd` | The UEFI variables of the machine, kept by `--keep` |
| `install.log` | The console of the installer, with the output of `laft install` |
| `boot-1.log`, `boot-2.log`, `boot-3.log` | The consoles of the three boots |

## Try the overlay scenario

```sh
tests/vm/run --overlays
```

This runs the [system overlay walkthrough](./overlays) on a copy of the installed disk. The overlay boot uses the signed repository copied into the guest and writes its console to `~/.cache/laft-vm/work/overlays-1.log`.

## Boot it yourself

Start the kept image with the same machine the test uses, with its serial console in your terminal:

```sh
cd ~/.cache/laft-vm/work
qemu-system-x86_64 -machine q35,hpet=off -smp 2 -m 1024 \
  -accel kvm -cpu host \
  -nographic -vga none -nic none \
  -drive file=disk.img,format=raw,if=virtio \
  -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/qemu/edk2-x86_64-code.fd \
  -drive if=pflash,format=raw,unit=1,file=vars.fd
```

Without KVM, replace `-accel kvm -cpu host` with `-accel tcg -cpu max`. The machine has no HPET, because with UEFI firmware it would leave the CMOS clock without interrupts, and `hwclock` waits for one at boot.

Limine shows its menu for a second, `laft-boot` picks the generation, and runit starts the services:

```text
laft-boot: switching to generation 1 on /dev/vda2
- runit: $Id: c66c1e3b98d1b630bd51b1d56aaed5c2994e8c9d $: booting.
- runit: enter stage: /etc/runit/1
activated   generation 1 at boot
- runit: leave stage: /etc/runit/1
- runit: enter stage: /etc/runit/2
generation 1 booted completely
laft-vmtest: marker service is running
laft-vm login:
```

Log in as `root` with the password `laft`. The shell is busybox `sh`.

To leave, power the machine off with `runit-init 0`, or press <kbd>Ctrl</kbd>+<kbd>a</kbd> then <kbd>x</kbd> to stop QEMU at once. Booting the image changes it, as it would change a real disk. Run the test again for a fresh one.

## Look around

The system has five packages and nothing else. Every command below was run on it.

```console
# laft gens list
GEN  FLAGS  CREATED           PKGS  KERNEL    MESSAGE
1    * b d  2026-10-30 17:13  5     7.2.13_1
```

The flags say that generation 1 is active (`*`), booted (`b`) and the default (`d`).

```console
# laft svc status
SERVICE        STATE  READY  PID  UPTIME
boot-complete  done   yes    112  3.0s
clock          done   yes    -    -
console        done   yes    -    -
early          done   yes    -    -
getty-ttys0    up     yes    111  3.0s
hostname       done   yes    -    -
kernel-fs      done   yes    -    -
kmod           done   yes    -    -
laft-activate  done   yes    -    -
mount-fs       done   yes    -    -
random-seed    done   yes    -    -
swap           done   yes    -    -
sysctl         done   yes    -    -
udev-trigger   done   yes    -    -
vmtest-marker  up     yes    109  3.0s
```

Most of these are the early boot graph that every system includes. `vmtest-marker` and the getty come from the configuration.

```console
# laft why runit
runit 2.3.1-r1 is in view "system" because:
  requested at /etc/laft/system.stav:9:31 (runit:static)
# laft owns /usr/bin/sv
/usr/bin/sv is owned by runit 2.3.1-r1 (static)
# laft doctor
ok layout
ok etc static
ok run state
ok laft mount
ok generation mounts
ok journal
ok tmp
ok space
ok indexes
ok boot
ok static binaries
ok clock
# laft verify
ok 5 packages
```

The `why` output names the configuration file as the installed system sees it, even though the installer read it at `/mnt/etc/laft/system.stav`, with the target mounted at `/mnt`. The [core concepts](./concepts) page walks through `/laft`, the store and `/etc` on this same machine.

## Change something and roll back

The configuration is in `/etc/laft/system.stav`, and busybox `vi` can edit it. Add a service and change the host name:

```stav
  hostname = "laft-demo"

  service hello {
    description = "Say hello once a minute"
    exec        = [
      "/usr/bin/sh",
      "-c",
      "while true; do echo hello; sleep 60; done",
    ]
  }
```

The repository that the installer served is not reachable from the installed system, but this change needs no new package. Laft works from the index it accepted at installation and from the packages already in the store. When that index is more than an hour old, `laft apply` first tries to sync it, warns that the sync failed, and goes on with the accepted one.

```console
# laft plan
evaluating  /etc/laft/system.stav  2 files  10 ms
resolving   system
generation 2 (from 1)
  system            = unchanged
  services
    + hello

  download 0 B - store +0 B - 0 packages
# laft apply --diff -m "add the hello service"
evaluating  /etc/laft/system.stav  2 files  5 ms
resolving   system
generation 2 (from 1)
  system            = unchanged
  services
    + hello

  download 0 B - store +0 B - 0 packages

proceed? [Y/n] y
warning: privileged "/usr/bin/doas" is inactive: the generation has no regular file at that path
...
assembling  generation 2  103 ms
--- /etc/hostname
+++ /etc/hostname
@@ -1,1 +1,1 @@
-laft-vm
+laft-demo
--- /etc/hosts
+++ /etc/hosts
@@ -1,3 +1,3 @@
 127.0.0.1 localhost
 ::1 localhost
-127.0.1.1 laft-vm
+127.0.1.1 laft-demo
boot        entry 2 installed
activating  ok mount ok switch ok views ok etc ok accounts ok services ok unmount
done        generation 2 is active and default
```

The warnings come from the base part, which declares privileged programs such as `doas` and `passwd` that this minimal system does not contain. Generation 2 reuses every store entry of generation 1. Only its `/etc`, its services and its configuration differ, which `laft gens diff 1 2` lists.

The running system uses generation 2 at once, without a reboot. The new service runs, and the `hostname` step ran again because `/etc/hostname` changed:

```console
# laft svc status hello
SERVICE  STATE  READY  PID  UPTIME
hello    up     yes    174  0 ms
# uname -n
laft-demo
# laft svc log hello
2026-10-30_18:01:42.08238 hello
```

Go back the same way:

```console
# laft rollback
activating  ok mount ok switch ok views ok etc ok accounts ok services ok unmount
done        generation 1 is active and default
# uname -n
laft-vm
# laft svc status hello
error: no service hello is enabled
# laft gens list
GEN  FLAGS  CREATED           PKGS  KERNEL    MESSAGE
2           2026-10-30 18:01  5     7.2.13_1  add the hello service
1    * b d  2026-10-30 18:00  5     7.2.13_1
```

Generation 2 is still there, and `laft switch 2` returns to it. Both generations are in the boot menu, and `laft boot list` shows which one boots by default.

## The self-built system

The test can also install the base system that the [bootstrap](./building#the-bootstrap) builds from source, instead of the minimal one:

```sh
tests/vm/run --self-built ~/.cache/laft-bootstrap/build/out
```

That system has glibc, dash, bash, coreutils, util-linux, shadow, udev, runit, dosfstools, the kernel built from kernel.org sources and Limine built from source, with the configuration in `tests/vm/system-self-built.stav`. It boots without busybox, with udev populating `/dev`. Running it needs a finished bootstrap first, which takes hours.

### Add usable tools and networking

After stage 3, build the extra recipes against its existing store. This does not rebuild the base system. With `laft-recipes` next to the Laft checkout, run from the Laft directory:

```sh
cargo build --release --target x86_64-unknown-linux-musl -p laft-build
target/x86_64-unknown-linux-musl/release/laft-build \
  --root ~/.cache/laft-bootstrap/stage3 \
  stage ../laft-recipes/bootstrap/usable.stav --jobs 12
tests/vm/run --self-built ~/.cache/laft-bootstrap/stage3/out --usable --keep
```

This mode adds Vim, Git, curl, CA certificates, iproute2 and inetutils, and enables DHCP and OpenSSH with `tests/vm/system-usable.stav`. The host also needs `openssl`, `ssh-keygen` and `ssh` for disposable test credentials and local HTTPS fixtures.

The test gives the guest a virtio NIC on restricted QEMU user networking. Only DHCP, loopback-bound SSH ingress and explicit local HTTP/HTTPS fixtures are available. No public network is used by these acceptance checks. They verify:

- a DHCP address and subnet route, with no default route or DNS server under restricted networking, also after reboot;
- non-root public-key SSH login with a pinned host key, and root login rejection;
- Vim saving and reopening a file;
- Git committing and cloning the content over SSH and HTTPS;
- curl fetching HTTP and HTTPS, replaying cookies and rejecting an untrusted certificate.

To explore the kept usable image with ordinary outbound networking, use the manual QEMU command above but replace `-nic none` with:

```sh
-netdev user,id=usable \
-device virtio-net-pci,netdev=usable,mac=52:54:00:12:34:56,addr=0x3
```

Keep the NIC in that fixed PCI slot so the disk's firmware device path stays unchanged. Keep the root password confined to a disposable VM. The acceptance harness deletes its host-side credentials after the test, so configure your own non-root account's SSH keys before adding an SSH port forward.
