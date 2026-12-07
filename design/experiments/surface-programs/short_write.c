#define _GNU_SOURCE
#include <sys/syscall.h>
#include <unistd.h>

ssize_t write(int fd, const void *buffer, size_t count) {
    if (fd == STDOUT_FILENO && count > 1) count = 1;
    return syscall(SYS_write, fd, buffer, count);
}
