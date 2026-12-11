#!/bin/busybox sh
. /setup

run_writer() {
  LAFT_VM_ESP_WRITER="$1" /esp-writer --ignored --exact esp::tests::vm_esp_writer --nocapture
}

exercise() (
  set -e
  mount -t ext4 /dev/vda2 /mnt
  mode=$(cat /esp-case)
  if [ "$mode" = stage ]; then
    mount -t tmpfs -o size=128m tmpfs /mnt/boot
    sed -i '/^  boot {$/a\    kernel = linux-next' /mnt/etc/laft/system.stav
    /usr/bin/laft --root /mnt apply --yes --build-only --no-gc
    run_writer set-default
    umount /mnt/boot
    mount -t vfat /dev/vda1 /mnt/boot
    test "$(readlink /mnt/laft/gens/default)" = 2
    grep -Fq '"default_gen":1,"entries":[{"gen":1,' /mnt/boot/laft/entries.json
    printf '\000' >> /mnt/boot/EFI/BOOT/BOOTX64.EFI
    for dir in /mnt/boot /mnt/boot/EFI/BOOT /mnt/boot/laft; do
      printf 'partial file\n' > "$dir/.tmp-100-1"
    done
    printf 'unreferenced image\n' > /mnt/boot/laft/unused.vmlinuz
  else
    mount -t vfat /dev/vda1 /mnt/boot
    run_writer "$mode"
  fi
)

exercise
result=$?
if grep -q ' /mnt/boot ' /proc/mounts; then umount /mnt/boot || result=1; fi
if grep -q ' /mnt ' /proc/mounts; then umount /mnt || result=1; fi
sync || result=1
printf 'laft-vmtest: offline disk finished with status %s\n' "$result"
poweroff -f
