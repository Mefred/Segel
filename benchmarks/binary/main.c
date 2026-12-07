#include <stddef.h>
#include <stdint.h>

#define SIZE 8192
#define ROUNDS 4096

struct Summary { uint32_t total, count, mix; };

static uint16_t load_le16(const uint8_t *p) {
    return (uint16_t)(p[0] | (p[1] << 8));
}

static uint32_t load_le32(const uint8_t *p) {
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static uint32_t load_be32(const uint8_t *p) {
    return (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | (uint32_t)p[3];
}

static uint32_t rotl32(uint32_t value, uint32_t count) {
    count &= 31;
    return count ? (value << count) | (value >> (32 - count)) : value;
}

static void fill(uint8_t *data, size_t length) {
    for (size_t i = 0; i < length; ++i) {
        data[i] = (uint8_t)((i * 37 + i / 16) & 255);
    }
}

static struct Summary parse(const uint8_t *data, size_t length, size_t rounds) {
    struct Summary summary = {0, 0, 0};
    for (size_t round = 0; round < rounds; ++round) {
        for (size_t offset = 0; offset + 16 <= length; offset += 16) {
            const uint32_t id = load_le32(data + offset);
            const uint8_t kind = data[offset + 4] & 7;
            const uint16_t bytes = load_le16(data + offset + 6);
            const uint32_t word = load_be32(data + offset + 8);
            const uint16_t tail = load_le16(data + offset + 12);
            if (kind < 4) {
                summary.total += id + bytes;
                summary.mix += rotl32(word, tail & 31);
                summary.count += 1;
            } else if (kind == 4) {
                summary.total += tail;
            }
        }
    }
    return summary;
}

int main(void) {
    uint8_t data[SIZE];
    fill(data, SIZE);
    const struct Summary summary = parse(data, SIZE, ROUNDS);
    if (summary.total != 3591372800u) return 1;
    if (summary.count != 1048576u) return 1;
    if (summary.mix != 2290089984u) return 1;
    return 0;
}
