#include <cstdint>

extern "C" int segel_entry() {
    std::uint32_t hash = 1;
    for (std::uint32_t i = 0; i < 12000000; ++i) {
        hash ^= hash << 13;
        hash ^= hash >> 17;
        hash ^= hash << 5;
        hash += i;
    }
    return hash != 3070329351u;
}
