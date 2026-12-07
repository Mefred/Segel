#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

static uint32_t mask(uint32_t value) {
    return ((value << 1) & 255) ^ 165;
}
static uint32_t transform(uint32_t *data, size_t count) {
    uint32_t sum = 0;
    for (size_t index = 0; index < count; ++index) {
        uint32_t value = mask(data[index]);
        data[index] = value;
        if (UINT32_MAX - sum < value) abort();
        sum += value;
    }
    return sum;
}
int main(void) {
    uint32_t data[] = {1, 2, 128, 255};
    assert(transform(data, sizeof(data) / sizeof(data[0])) == 584);
    assert(data[0] == 167 && data[1] == 161 && data[2] == 165 && data[3] == 91);
}
