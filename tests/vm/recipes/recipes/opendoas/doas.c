/*
 * A stand-in for doas: it runs its arguments as root when it is setuid
 * root, and it prints its ids and fails otherwise.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <grp.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv)
{
	const gid_t group = 0;
	uid_t euid = geteuid();
	uid_t uid = getuid();

	if (euid != 0 || argc == 1) {
		printf("laft-vmtest: doas: euid=%u uid=%u\n", (unsigned)euid, (unsigned)uid);
		return euid == 0 ? 0 : 1;
	}
	if (setgroups(1, &group) != 0 || setgid(0) != 0 || setuid(0) != 0) {
		perror("laft-vmtest: doas");
		return 1;
	}
	execvp(argv[1], argv + 1);
	fprintf(stderr, "laft-vmtest: doas: %s: %s\n", argv[1], strerror(errno));
	return 127;
}
