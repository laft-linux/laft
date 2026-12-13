/*
 * A shared library that leaves a marker naming the process that loaded
 * it. A machine test offers it to laft-enter through LD_PRELOAD, which a
 * static binary ignores. It calls the kernel directly, so it needs no
 * library to be loaded, and its numbers are those of x86_64.
 */
#include <fcntl.h>
#include <sys/syscall.h>

static long call(long number, long first, long second, long third)
{
	long result;

	__asm__ volatile("syscall"
			 : "=a"(result)
			 : "a"(number), "D"(first), "S"(second), "d"(third)
			 : "rcx", "r11", "memory");
	return result;
}

/* Copies `word` to `text`, and returns where it ends. */
static char *copy(char *text, const char *word)
{
	while (*word != '\0')
		*text++ = *word++;
	return text;
}

/* Writes `value` in decimal to `text`, and returns where it ends. */
static char *decimal(char *text, unsigned long value)
{
	char digits[20];
	unsigned count = 0;

	do {
		digits[count++] = '0' + value % 10;
		value /= 10;
	} while (value != 0);
	while (count != 0)
		*text++ = digits[--count];
	return text;
}

__attribute__((constructor)) static void mark(void)
{
	static const char marker[] = "/tmp/evil-loaded";
	char text[64] = "euid=";
	char *end;
	long fd;

	end = decimal(text + 5, (unsigned long)call(__NR_geteuid, 0, 0, 0));
	end = copy(end, " uid=");
	end = decimal(end, (unsigned long)call(__NR_getuid, 0, 0, 0));
	*end++ = '\n';
	fd = call(__NR_open, (long)marker, O_WRONLY | O_CREAT | O_EXCL, 0644);
	if (fd < 0)
		return;
	call(__NR_write, fd, (long)text, end - text);
	call(__NR_close, fd, 0, 0);
}
