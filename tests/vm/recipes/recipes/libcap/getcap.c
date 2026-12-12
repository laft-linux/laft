/*
 * A stand-in for getcap: it prints `<path> cap_<name>=<flags>` for every
 * argument with file capabilities, and walks directories with -r.
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <endian.h>
#include <limits.h>
#include <linux/capability.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/xattr.h>

static const char *const names[] = {
	"chown", "dac_override", "dac_read_search", "fowner", "fsetid", "kill",
	"setgid", "setuid", "setpcap", "linux_immutable", "net_bind_service",
	"net_broadcast", "net_admin", "net_raw", "ipc_lock", "ipc_owner",
	"sys_module", "sys_rawio", "sys_chroot", "sys_ptrace", "sys_pacct",
	"sys_admin", "sys_boot", "sys_nice", "sys_resource", "sys_time",
	"sys_tty_config", "mknod", "lease", "audit_write", "audit_control",
	"setfcap", "mac_override", "mac_admin", "syslog", "wake_alarm",
	"block_suspend", "audit_read", "perfmon", "bpf", "checkpoint_restore",
};

static const char *const groups[] = { "eip", "ei", "ep", "ip", "i", "p" };

static void show(const char *path)
{
	/* The third revision of the format ends with a root id, which the
	 * flags do not depend on, so both layouts share the buffer. */
	union {
		struct vfs_ns_cap_data ns;
		struct vfs_cap_data caps;
	} value;
	ssize_t size = getxattr(path, "security.capability", &value, sizeof value);
	const struct vfs_cap_data *caps = &value.caps;
	unsigned magic;
	unsigned bits;
	size_t expected;
	size_t g;
	int shown = 0;
	int first_group = 1;

	if (size < (ssize_t)sizeof caps->magic_etc)
		return;
	magic = le32toh(caps->magic_etc);
	switch (magic & VFS_CAP_REVISION_MASK) {
	case VFS_CAP_REVISION_1:
		expected = XATTR_CAPS_SZ_1;
		bits = 32;
		break;
	case VFS_CAP_REVISION_2:
		expected = XATTR_CAPS_SZ_2;
		bits = 64;
		break;
	case VFS_CAP_REVISION_3:
		expected = XATTR_CAPS_SZ_3;
		bits = 64;
		break;
	default:
		return;
	}
	/* The kernel ignores a value whose size does not match its revision. */
	if ((size_t)size != expected)
		return;
	for (g = 0; g < sizeof groups / sizeof groups[0]; g++) {
		int first = 1;
		unsigned bit;

		for (bit = 0; bit < bits; bit++) {
			__u32 permitted = le32toh(caps->data[bit / 32].permitted) >> (bit % 32) & 1;
			__u32 inheritable = le32toh(caps->data[bit / 32].inheritable) >> (bit % 32) & 1;
			char flags[4];

			/* The value has one effective flag for all capabilities, so a
			 * capability is effective when the flag is set and the
			 * capability is permitted or inheritable. */
			snprintf(flags, sizeof flags, "%s%s%s",
				 (magic & VFS_CAP_FLAGS_EFFECTIVE) && (permitted || inheritable)
					 ? "e"
					 : "",
				 inheritable ? "i" : "", permitted ? "p" : "");
			if (strcmp(flags, groups[g]) != 0)
				continue;
			if (!shown)
				printf("%s", path);
			shown = 1;
			printf("%scap_", first ? " " : ",");
			first = 0;
			if (bit < sizeof names / sizeof names[0])
				printf("%s", names[bit]);
			else
				printf("%u", bit);
		}
		if (!first) {
			printf("%c%s", first_group ? '=' : '+', groups[g]);
			first_group = 0;
		}
	}
	if (shown)
		printf("\n");
}

static void walk(const char *path)
{
	size_t len = strlen(path);
	char *joined;
	DIR *dir;
	struct dirent *item;

	show(path);
	dir = opendir(path);
	if (dir == NULL)
		return;
	joined = malloc(len + NAME_MAX + 3);
	if (joined == NULL) {
		closedir(dir);
		return;
	}
	memcpy(joined, path, len);
	joined[len] = '/';
	while ((item = readdir(dir)) != NULL) {
		struct stat st;

		strcpy(joined + len + 1, item->d_name);
		if (strcmp(item->d_name, ".") == 0 || strcmp(item->d_name, "..") == 0)
			continue;
		if (lstat(joined, &st) != 0 || S_ISLNK(st.st_mode))
			continue;
		if (S_ISDIR(st.st_mode))
			walk(joined);
		else
			show(joined);
	}
	free(joined);
	closedir(dir);
}

int main(int argc, char **argv)
{
	int recursive = 0;
	int i;

	for (i = 1; i < argc; i++) {
		if (strcmp(argv[i], "-r") == 0)
			recursive = 1;
		else if (recursive)
			walk(argv[i]);
		else
			show(argv[i]);
	}
	return 0;
}
