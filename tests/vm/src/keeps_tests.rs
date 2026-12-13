use super::{COLLECT, RUNNING, START, STATE, STORED, SYSCTL, applies, listed, packages, settings};

#[test]
fn every_kernel_setting_is_read_from_the_kernel_with_its_key() {
    let command = settings();
    assert!(command.starts_with(
        "for k in kernel.kptr_restrict kernel.dmesg_restrict kernel.yama.ptrace_scope "
    ));
    assert!(
        command
            .ends_with("; do printf '%s=' \"$k\"; cat \"/proc/sys/$(echo \"$k\" | tr . /)\"; done")
    );
    assert!(command.contains(
        " net.ipv4.conf.all.accept_source_route net.ipv4.conf.all.rp_filter; do printf '%s=' \"$k\"; "
    ));
}

#[test]
fn the_listing_names_the_key_and_the_value_of_every_setting() {
    let listing = listed();
    assert!(listing.starts_with("kernel.kptr_restrict=1\r\nkernel.dmesg_restrict=1\r\n"));
    assert!(listing.ends_with("net.ipv4.conf.all.rp_filter=2\r\n"));
    assert_eq!(listing.lines().count(), SYSCTL.len());
    assert!(listing.contains("net.ipv4.ping_group_range=0\t2147483647\r\n"));
}

#[test]
fn the_state_names_both_generation_links_the_file_and_the_boot_default() {
    assert!(
        STATE.starts_with(
            "readlink /run/laft/system; readlink /run/laft/booted; cat /etc/resolv.conf; laft --json boot list"
        )
    );
    assert!(STATE.ends_with("grep '\"default\":true' | grep -o '\"generation\":[0-9]*'"));
}

#[test]
fn the_apply_appends_the_file_entry_once_and_passes_its_option() {
    let plain = applies("");
    assert!(plain.starts_with(
        "grep -qF 'file \"/etc/resolv.conf\"' /etc/laft/system.stav \
         || { sed -i '$d' /etc/laft/system.stav && printf '%s\\n' '  file \"/etc/resolv.conf\" {' \
         '    text = \"nameserver 127.0.0.1\"' '  }' '}' >> /etc/laft/system.stav; } \
         && laft apply --yes; echo \"apply-status=$?\""
    ));

    let adopt = applies("--adopt /etc/resolv.conf");
    assert!(adopt.ends_with("laft apply --yes --adopt /etc/resolv.conf; echo \"apply-status=$?\""));
}

#[test]
fn the_packages_edit_puts_the_program_in_and_takes_it_out() {
    assert!(packages(true).starts_with(
        "sed -i 's/^  packages = \\[/  packages = [sleeper:static, /' /etc/laft/system.stav && "
    ));
    assert!(packages(false).starts_with(
        "sed -i 's/^  packages = \\[sleeper:static, /  packages = [/' /etc/laft/system.stav && "
    ));
}

#[test]
fn the_program_is_tied_to_the_generation_it_started_from() {
    assert!(
        START.starts_with("/usr/bin/sleeper 600 >/dev/null 2>&1 & echo $! > /tmp/sleeper.pid; ")
    );
    assert!(START.contains("echo \"${g##*/}\" > /tmp/sleeper.generation; "));
    assert!(START.ends_with(
        "n=$(cat /tmp/sleeper.generation); test -n \"$n\" \
         && grep -qF \"/$n/usr/lib/sleeper.txt\" /proc/$p/maps && echo mapped-from-generation"
    ));
    assert!(STORED.starts_with("ls -d /laft/store/*-sleeper-* > /tmp/sleeper.store; cat "));

    assert!(COLLECT.starts_with(
        "laft gc --keep-generations 1 --keep-days 0 --explain > /tmp/plan; echo \"gc-status=$?\"; "
    ));
    assert!(COLLECT.contains(
        "n=$(cat /tmp/sleeper.generation); test -n \"$n\" \
         && grep -qF \"deleted  gen $n \" /tmp/plan && echo generation-collected; "
    ));
    assert!(
        COLLECT.contains("test -n \"$n\" && test ! -e /laft/gens/$n && echo generation-gone; ")
    );
    assert!(COLLECT.ends_with(
        "s=$(cat /tmp/sleeper.store); test -n \"$s\" && test ! -e \"$s\" && echo package-gone"
    ));
}

#[test]
fn the_report_reads_the_mapped_file_through_the_mapping() {
    assert!(RUNNING.contains("kill -0 $p && echo process-alive; "));
    assert!(
        RUNNING.contains("$(NF-1) ~ /sleeper/ {print $(NF-1), $NF}' /proc/$p/maps | sort -u; ")
    );
    assert!(RUNNING.contains("$(NF-1) ~ /\\/usr\\/lib\\/sleeper\\.txt$/ {print $1; exit}"));
    assert!(RUNNING.ends_with("cat /proc/$p/map_files/$r"));
}

#[test]
fn the_program_maps_a_file_of_its_package_and_ships_it_as_text() {
    let source = include_str!("../recipes/recipes/sleeper/sleeper.c");
    assert!(source.contains("mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, 0)"));
    assert!(source.contains("\"/usr/lib/sleeper.txt\""));
    assert!(source.contains("sleep(seconds);"));

    let recipe = include_str!("../recipes/recipes/sleeper/package.stav");
    assert!(recipe.contains("$CC $CFLAGS $LDFLAGS -o \"$DESTDIR/usr/bin/sleeper\""));
    assert!(recipe.contains("> \"$OUT/usr/lib/sleeper.txt\""));
    assert!(recipe.contains("laft-vmtest: sleeper library"));
}
