#include <array>
#include <bit>
#include <cstddef>
#include <cstdint>
#include <cstdlib>

constexpr std::size_t Size = 8192;
constexpr std::size_t Rounds = 4096;

struct Summary {
    std::uint32_t total = 0;
    std::uint32_t count = 0;
    std::uint32_t mix = 0;
};

static std::uint16_t load_le16(const std::uint8_t *data) {
    return static_cast<std::uint16_t>(data[0] | (data[1] << 8));
}

static std::uint32_t load_le32(const std::uint8_t *data) {
    return static_cast<std::uint32_t>(data[0]) |
           static_cast<std::uint32_t>(data[1]) << 8 |
           static_cast<std::uint32_t>(data[2]) << 16 |
           static_cast<std::uint32_t>(data[3]) << 24;
}

static std::uint32_t load_be32(const std::uint8_t *data) {
    return static_cast<std::uint32_t>(data[0]) << 24 |
           static_cast<std::uint32_t>(data[1]) << 16 |
           static_cast<std::uint32_t>(data[2]) << 8 |
           static_cast<std::uint32_t>(data[3]);
}

static void fill(std::array<std::uint8_t, Size> &data) {
    for (std::size_t i = 0; i < data.size(); ++i) {
        data[i] = static_cast<std::uint8_t>((i * 37 + i / 16) & 255);
    }
}

static Summary parse(const std::array<std::uint8_t, Size> &data, std::size_t rounds) {
    Summary summary;
    for (std::size_t round = 0; round < rounds; ++round) {
        for (std::size_t offset = 0; offset + 16 <= data.size(); offset += 16) {
            const auto id = load_le32(data.data() + offset);
            const auto kind = data[offset + 4] & 7;
            const auto bytes = load_le16(data.data() + offset + 6);
            const auto word = load_be32(data.data() + offset + 8);
            const auto tail = load_le16(data.data() + offset + 12);
            if (kind < 4) {
                summary.total += id + bytes;
                summary.mix += std::rotl(word, static_cast<int>(tail & 31));
                summary.count += 1;
            } else if (kind == 4) {
                summary.total += tail;
            }
        }
    }
    return summary;
}

int main() {
    std::array<std::uint8_t, Size> data{};
    fill(data);
    const Summary summary = parse(data, Rounds);
    if (summary.total != 3591372800U) return 1;
    if (summary.count != 1048576U) return 1;
    if (summary.mix != 2290089984U) return 1;
    return 0;
}
