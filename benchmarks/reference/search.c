// Reference implementation of Segel's examples/search.sg in C.
// Binary search over a sorted fixed array; returns index of `key` or length
// when absent. main() returns popcount-style sum: search(23) + search(99)
// = 4 + 10 = 14.
#include <stdint.h>
#include <stddef.h>

static int32_t search(const int32_t *data, size_t len, int32_t key) {
    size_t lo = 0;
    size_t hi = len;
    size_t found = len;
    while (lo < hi) {
        size_t mid = (lo + hi) / 2;
        if (data[mid] == key) {
            found = mid;
            break;
        } else if (data[mid] < key) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    return (int32_t)found;
}

int main(void) {
    int32_t sorted[] = {3, 8, 13, 18, 23, 28, 33, 38, 43, 48};
    size_t len = sizeof(sorted) / sizeof(sorted[0]);
    int32_t result = (int32_t)search(sorted, len, 23)
                   + (int32_t)search(sorted, len, 99);
    return result;
}
