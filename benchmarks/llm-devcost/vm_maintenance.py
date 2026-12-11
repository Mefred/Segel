"""One instruction-extension task on Segel's existing wordcode VM."""

from pathlib import Path
import random

TASK = (
    "Add the value computation for opcode 12 in a word-addressed VM. "
    "x is the old destination register and y is the source register. Both are in [0, 65535]. "
    "Replace the high byte of x with the low byte of y while retaining the low byte of x. "
    "Return the new register value. The driver supplies instruction dispatch, "
    "register updates, and memory handling. Do not perform I/O."
)
SEGEL_VM = Path(__file__).resolve().parents[2] / "examples" / "vm.sg"
DEMONSTRATION = (0x0102, 0x0304, 0x0402)

# This Rust comparison implements the existing instructions exercised by the
# driver. The unmodified Segel VM handles a larger guest instruction set.
RUST_VM = """
fn run_code(code: &[u16], memory: &mut [u16], fuel: usize) -> Option<u16> {
    let mut regs = [0_u16; 16];
    for instruction in code.iter().copied().take(fuel) {
        let dst = usize::from((instruction >> 8) & 15);
        let src = usize::from((instruction >> 4) & 15);
        let imm = instruction & 255;
        match instruction >> 12 {
            0 => return Some(regs[dst]),
            1 => regs[dst] = imm,
            3 => regs[dst] = regs[dst].wrapping_add(regs[src]),
            5 => regs[dst] = regs[dst].rotate_left(u32::from(imm)),
            6 => *memory.get_mut(usize::from(regs[src]))? = regs[dst],
            12 => regs[dst] = u16::try_from(solve(i32::from(regs[dst]), i32::from(regs[src]))).ok()?,
            _ => return None,
        }
    }
    None
}
"""


def corpus(seed):
    rng = random.Random(seed)
    pairs = [(0xAA55, 0x12AB), (0x1234, 0xFF00), (0, 0xFFFF), (0xFFFF, 0),
             (0, 0), (0xFFFF, 0xFFFF)]
    pairs.extend((rng.randrange(65536), rng.randrange(65536)) for _ in range(45))
    yield "vm_splice_byte", TASK, [
        (x, y, int.from_bytes(bytes([x % 256, y % 256]), "little"))
        for x, y in dict.fromkeys(pairs) if (x, y) != DEMONSTRATION[:2]
    ]


def guest_program(x, y):
    # Build each 16-bit operand using the existing 8-bit immediate, rotate and add.
    def load(dst, word):
        return [0x1000 | dst << 8 | word >> 8, 0x5008 | dst << 8,
                0x1F00 | word & 255, 0x30F0 | dst << 8]

    return [*load(1, x), *load(2, y), 0xC120, 0x1301, 0x6130, 0x0100]


def driver(lane, solution, cases):
    if lane == "segel":
        vm, _ = SEGEL_VM.read_text().split("pub fn main()", 1)
        anchor = "        } else {\n            return .Err(.InvalidOpcode);"
        assert vm.count(anchor) == 1
        vm = vm.replace(anchor, """        } else if (op == 12) {
            regs[dst] = solve(regs[dst] as i32, regs[src] as i32) as u16;
""" + anchor)
        helper = """fn check_case(code: &[u16], expected: u16) -> bool {
    var memory: [u16; 3] = [17, 0, 99];
    let observed = run_code(code, &mut memory, code.len);
    return observed == (expected as u32) && memory[1] == expected
        && memory[0] == 17 && memory[2] == 99;
}
"""
        main = "pub fn main() -> i32 {"
        checks = []
        for index, (x, y, expected) in enumerate(cases, start=1):
            words = ", ".join(map(str, guest_program(x, y)))
            checks.extend((f"let code{index}: [u16; _] = [{words}];",
                           f"if (!check_case(&code{index}, {expected})) return {index};"))
        end = "return 0; }"
    else:
        vm = RUST_VM
        helper = """fn check_case(code: &[u16], expected: u16) -> bool {
    let mut memory = [17, 0, 99];
    run_code(code, &mut memory, code.len()) == Some(expected) && memory == [17, expected, 99]
}
"""
        main = "fn main() {"
        checks = []
        for index, (x, y, expected) in enumerate(cases, start=1):
            words = ", ".join(map(str, guest_program(x, y)))
            checks.append(f"if !check_case(&[{words}], {expected}) {{ std::process::exit({index}); }}")
        end = "}"
    return "\n".join((solution, vm, helper, main, *checks, end, ""))
