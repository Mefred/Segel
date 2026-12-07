#include <cassert>
#include <cstdint>
#include <expected>
#include <span>

enum class DecodeError { truncated, bad_tag };
using Decoded = std::expected<std::uint32_t, DecodeError>;

static Decoded at(std::span<const std::uint8_t> bytes, std::size_t index) {
    if (index >= bytes.size()) return std::unexpected(DecodeError::truncated);
    return bytes[index];
}
static Decoded decode(std::span<const std::uint8_t> bytes) {
    auto tag = at(bytes, 0);
    if (!tag) return std::unexpected(tag.error());
    if (*tag != 7) return std::unexpected(DecodeError::bad_tag);
    auto low = at(bytes, 1);
    if (!low) return std::unexpected(low.error());
    auto high = at(bytes, 2);
    if (!high) return std::unexpected(high.error());
    return *low | (*high << 8);
}
static std::uint32_t classify(std::span<const std::uint8_t> bytes) {
    auto value = decode(bytes);
    if (value) return *value;
    return value.error() == DecodeError::truncated ? 65536 : 65537;
}
int main() {
    const std::uint8_t good[] = {7, 52, 18}, short_frame[] = {7}, invalid[] = {8};
    assert(classify(good) == 4660);
    assert(classify(short_frame) == 65536);
    assert(classify(invalid) == 65537);
    assert(classify({}) == 65536);
}
