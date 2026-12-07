#include <cassert>
#include <cstdint>
#include <cstdlib>
#include <span>

static std::uint32_t mask(std::uint32_t value) {
    return ((value << 1) & 255) ^ 165;
}
static std::uint32_t transform(std::span<std::uint32_t> data) {
    std::uint32_t sum = 0;
    for (auto& slot : data) {
        auto value = mask(slot);
        slot = value;
        if (UINT32_MAX - sum < value) std::abort();
        sum += value;
    }
    return sum;
}
int main() {
    std::uint32_t data[] = {1, 2, 128, 255};
    assert(transform(data) == 584);
    assert(data[0] == 167 && data[1] == 161 && data[2] == 165 && data[3] == 91);
}
