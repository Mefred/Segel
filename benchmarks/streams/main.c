#include <errno.h>
#include <signal.h>
#include <stddef.h>
#include <unistd.h>

static int status(int error) {
    switch (error) {
    case EPERM: case EACCES: return 1;
    case EINTR: return 2;
    case EAGAIN: return 3;
    case EBADF: case EPIPE: return 4;
    default: return 5;
    }
}

int main(void) {
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR) return 126;
    unsigned char data[16384];
    for (;;) {
        ssize_t used = read(0, data, sizeof data);
        if (used < 0) {
            if (errno == EINTR) continue;
            return status(errno);
        }
        if (used == 0) return 0;
        for (ssize_t i = 0; i < used; ++i) {
            unsigned char byte = data[i];
            if (byte >= 97 && byte <= 122) data[i] = (unsigned char)(byte - 32);
        }
        for (ssize_t sent = 0; sent < used;) {
            ssize_t n = write(1, data + sent, (size_t)(used - sent));
            if (n < 0) {
                if (errno == EINTR) continue;
                return status(errno);
            }
            if (n == 0) return 3;
            sent += n;
        }
    }
}
