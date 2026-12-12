/*
 * A stand-in for newuidmap: it reports whether it holds cap_setuid as
 * effective, which only the capability of the file gives an ordinary user.
 */
#define _GNU_SOURCE
#include <linux/capability.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <unistd.h>

int main(void)
{
	struct __user_cap_header_struct header = { _LINUX_CAPABILITY_VERSION_3, 0 };
	struct __user_cap_data_struct data[2] = { { 0 } };
	__u32 bit = 1U << CAP_SETUID;
	__u32 effective;
	__u32 permitted;

	if (syscall(SYS_capget, &header, data) != 0) {
		perror("laft-vmtest: newuidmap");
		return 1;
	}
	effective = data[0].effective & bit;
	permitted = data[0].permitted & bit;
	printf("laft-vmtest: newuidmap: cap_setuid %s\n",
	       effective ? "effective" : permitted ? "permitted" : "missing");
	return effective ? 0 : 1;
}
