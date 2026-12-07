#include <string_view>
#include <unistd.h>
#include <utility>

struct Writer {
    explicit Writer(int fd) : fd(fd) {}
    Writer(Writer&& other) : fd(std::exchange(other.fd, -1)) {}
    int fd;
};
static bool send(const Writer& output, std::string_view bytes) {
    auto written = write(output.fd, bytes.data(), bytes.size());
    return written >= 0 && static_cast<std::size_t>(written) == bytes.size();
}
static bool relay(Writer output, std::string_view first, std::string_view second) {
    return send(output, first) && send(output, second);
}
int main() {
    Writer output{STDOUT_FILENO};
    return relay(std::move(output), "AB", "CD") ? 0 : 3;
}
