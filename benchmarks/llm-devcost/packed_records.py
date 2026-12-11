"""Matched packed-word systems tasks with standalone Python oracles."""

import random
import struct


def words(x, y):
    return struct.pack("<HH", x, y)


def segment_window(x, y):
    start, length = struct.pack("<H", x)
    end = start + length
    return end if end <= y else -1


def polynomial_update(x, y):
    bits = y ^ (x >> 8)
    remainder = (bits << 16) | ((x & 255) << 8)
    divisor = 0x11021
    while remainder.bit_length() >= divisor.bit_length():
        remainder ^= divisor << (remainder.bit_length() - divisor.bit_length())
    return remainder


def base128_pair(x, y):
    if x < 128:
        return x
    if y == 0 or y >= 128:
        return -1
    return x % 128 + 128 * y


def sensor_delta(x, y):
    magnitude, sign = divmod(x, 2)
    delta = ~magnitude if sign else magnitude
    return max(-2048, min(2047, y + delta))


def timestamp_window(x, y):
    delta = (y - x) % 65536
    return delta if delta <= 4096 else -1


def mixed_endian_record(x, y):
    first, second, tag, check = words(x, y)
    if ((first + second + tag) % 256) != check:
        return -1
    return (tag << 16) | struct.unpack(">H", bytes([first, second]))[0]


def opcode_mask(x, y):
    opcode, mask = struct.pack("<H", x)
    operations = {0: int.__and__, 1: int.__or__, 2: int.__xor__}
    operation = operations.get(opcode)
    return operation(y, mask) if operation else -1


def expanded_length(x, y):
    total = 0
    for byte in words(x, y):
        if byte == 0:
            return -1
        repeated, count = divmod(byte, 128)
        total += count + repeated
    return total


TASKS = [
    ("segment_window",
     "x is an unsigned 16-bit little-endian header. Its low byte is a start offset. Its high byte is "
     "a length. y is a buffer length in [0, 512]. Return start+length when that exclusive end is "
     "within the buffer, or -1. Empty ranges at the end are allowed.",
     segment_window, (0, 65535), (0, 512), [(0, 0), (255, 255), (256, 0), (65535, 509), (65535, 510)]),
    ("polynomial_update",
     "x is a 16-bit accumulator and y is an unsigned byte. XOR y into the accumulator's high byte. "
     "Repeat 8 times: shift the 16-bit accumulator one bit to the left, discarding bit 16, and XOR "
     "with 0x1021 if bit 15 before shifting was 1. Return the updated accumulator as an i32.",
     polynomial_update, (0, 65535), (0, 255), [(0, 0), (0, 128), (32768, 0), (65535, 255), (65535, 0)]),
    ("base128_pair",
     "x and y are bytes in [0, 255]. If x has bit 7 clear, return x and ignore y. Otherwise return "
     "the low seven bits of x plus 128 times y. In the two-byte form return -1 when y is zero "
     "(overlong) or y has bit 7 set (unfinished).",
     base128_pair, (0, 255), (0, 255), [(127, 255), (128, 1), (255, 127), (128, 0), (128, 128)]),
    ("sensor_delta",
     "x in [0, 65535] encodes a signed delta. An even x encodes x/2. An odd x encodes "
     "-(x/2)-1 using integer division. Add the delta to the previous observation y in "
     "[-2048, 2047], and clamp the new observation into that same signed range.",
     sensor_delta, (0, 65535), (-2048, 2047), [(0, 2047), (1, -2048), (2, 2047), (1, 0), (65535, 2047)]),
    ("timestamp_window",
     "x and y are 16-bit unsigned timestamps in [0, 65535]. Compute forward distance from x to y "
     "in the 65536-tick ring. Return the distance if it is at most 4096, inclusive, else -1.",
     timestamp_window, (0, 65535), (0, 65535), [(0, 0), (65535, 0), (65535, 4095), (65535, 4096), (1, 0)]),
    ("mixed_endian_record",
     "x and y are each in [0, 65535]. Read their four bytes in order: x low, x high, y low, y high. "
     "The fourth byte must equal the sum of the first three modulo 256. Return -1 on mismatch. "
     "Otherwise interpret the first two bytes as a big-endian unsigned 16-bit ID and return "
     "that ID plus the third byte shifted left by 16.",
     mixed_endian_record, (0, 65535), (0, 65535), [(0, 0), (0x3412, 0x7956), (0x3412, 0x9C56),
                                                   (0xFFFF, 0xFDFF), (0x0001, 0x0100)]),
    ("opcode_mask",
     "x in [0, 65535] holds an 8-bit opcode in its low byte and an 8-bit mask in its high byte. "
     "Apply the mask to y in [0, 65535] using AND for opcode 0, OR for 1, XOR for 2. Return -1 "
     "for all other opcodes.",
     opcode_mask, (0, 65535), (0, 65535), [(0xFF00, 65535), (0xFF01, 0), (0xFF02, 65535),
                                          (0xFF03, 65535), (0, 65535)]),
    ("expanded_length",
     "x and y are 16-bit unsigned words. Each of their four bytes encodes a run length. "
     "A byte in [1, 127] encodes exactly that length. A byte in [128, 255] encodes "
     "one plus its low seven bits. A zero byte is invalid. Return the sum of all four "
     "lengths or -1 if any byte is invalid.",
     expanded_length, (0, 65535), (0, 65535), [(0, 0), (0xFFFF, 0xFFFF), (0x7F80, 0x8080),
                                              (0x0101, 0x0101), (0x0101, 0x0001)]),
]


def sample(rng, name, xs, ys, index):
    x, y = rng.randint(*xs), rng.randint(*ys)
    if index % 2:
        return x, y
    if name == "mixed_endian_record":
        first, second, tag, _ = words(x, y)
        y = tag + ((first + second + tag) % 256) * 256
    elif name == "opcode_mask":
        x = (x & 0xFF00) | rng.randrange(3)
    elif name == "timestamp_window":
        y = (x + rng.randrange(4097)) % 65536
    elif name == "sensor_delta":
        x = rng.randrange(4096)
    return x, y


def corpus(seed):
    rng = random.Random(seed)
    for name, spec, oracle, xs, ys, edges in TASKS:
        pairs = dict.fromkeys(edges)
        index = 0
        while len(pairs) < len(edges) + 48:
            pairs[sample(rng, name, xs, ys, index)] = None
            index += 1
        yield name, spec, [(x, y, oracle(x, y)) for x, y in pairs]
