#include <assert.h>
#include <stddef.h>
#include <stdint.h>

enum decode_error { OK, TRUNCATED, BAD_TAG };
static enum decode_error at(const uint8_t *bytes, size_t count, size_t index, uint32_t *value) {
    if (index >= count) return TRUNCATED;
    *value = bytes[index];
    return OK;
}
static enum decode_error decode(const uint8_t *bytes, size_t count, uint32_t *value) {
    uint32_t tag, low, high;
    enum decode_error error = at(bytes, count, 0, &tag);
    if (error != OK) return error;
    if (tag != 7) return BAD_TAG;
    error = at(bytes, count, 1, &low);
    if (error != OK) return error;
    error = at(bytes, count, 2, &high);
    if (error != OK) return error;
    *value = low | (high << 8);
    return OK;
}
static uint32_t classify(const uint8_t *bytes, size_t count) {
    uint32_t value = 0;
    enum decode_error error = decode(bytes, count, &value);
    if (error == TRUNCATED) return 65536;
    if (error == BAD_TAG) return 65537;
    return value;
}
int main(void) {
    const uint8_t good[] = {7, 52, 18}, short_frame[] = {7}, invalid[] = {8};
    assert(classify(good, sizeof good) == 4660);
    assert(classify(short_frame, sizeof short_frame) == 65536);
    assert(classify(invalid, sizeof invalid) == 65537);
    assert(classify(NULL, 0) == 65536);
}
