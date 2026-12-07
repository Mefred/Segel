#include <stdbool.h>
#include <stddef.h>
#include <unistd.h>

struct writer { int fd; };
static bool send(const struct writer *output, const char *bytes, size_t count) {
    ssize_t written = write(output->fd, bytes, count);
    return written >= 0 && (size_t)written == count;
}
static bool relay(struct writer *source, const char first[static 2], const char second[static 2]) {
    struct writer output = *source;
    source->fd = -1;
    return send(&output, first, 2) && send(&output, second, 2);
}
int main(void) {
    struct writer output = {STDOUT_FILENO};
    return relay(&output, "AB", "CD") ? 0 : 3;
}
