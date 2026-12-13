/*
 * A stand-in for a program of a dynamic system: it maps a file of its
 * package the way such a program maps its libraries, then sleeps for the
 * number of seconds of its first argument, or for an hour. A machine test
 * starts it from a generation and collects that generation.
 */
#include <fcntl.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <unistd.h>

int main(int argc, char **argv)
{
	const char *library;
	long seconds = argc > 1 ? atol(argv[1]) : 3600;
	int fd;

	fd = open("/usr/lib/sleeper.txt", O_RDONLY);
	if (fd < 0)
		return 126;
	library = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, 0);
	if (library == MAP_FAILED)
		return 126;
	sleep(seconds);
	return library[0] == '\0';
}
