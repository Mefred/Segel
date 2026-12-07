"""Small model-facing codec. Versioned compiler requests use the structured format."""

import re


def node(op, **fields):
    return {"op": op, **fields}


def integer(value):
    return node("int", value=value)


def name(value):
    return node("value", name=value)


def call(function, *args):
    return node("call", function=function, arguments=list(args))


def binary(operator, left, right):
    return node("binary", operator=operator, left=left, right=right)


def returns(value):
    return node("return", value=value)


def branch(condition, yes, no):
    return node("if", condition=condition, yes=yes, no=no)


BINARY = dict(zip(
    "+ - * / % +% -% *% & | ^ << >> == != < <= > >= && ||".split(),
    "add sub mul div rem wrapping_add wrapping_sub wrapping_mul bit_and bit_or bit_xor shl shr eq ne lt le gt ge and or".split(),
    strict=True,
))

GUIDE = """Write one prefix body, without a function wrapper. Body forms:
(return EXPR), (if BOOL BODY BODY), (let NAME TYPE EXPR BODY).
Expressions: integer, true, false, NAME, (OP A B) with C-like operators,
(extract EXPR OFFSET WIDTH) for unsigned u32 bits, (cast TYPE EXPR).
Offset counts from the least-significant bit. Example unrelated to this task:
(let x u32 (+ word 1) (if (== x length) (return 0) (return (extract x 4 3))))"""


def parse(text):
    """Decode a single checked-size reply into an unvalidated body."""
    tokens = re.findall(r"\(|\)|[^\s()]+", text)
    if len(tokens) > 4096:
        raise ValueError("reply exceeds prefix token budget")
    root = []
    stack = [root]
    for token in tokens:
        if token == "(":
            if len(stack) > 32:
                raise ValueError("reply exceeds prefix nesting budget")
            child = []
            stack[-1].append(child)
            stack.append(child)
        elif token == ")":
            if len(stack) == 1:
                raise ValueError("unexpected closing parenthesis")
            stack.pop()
        else:
            stack[-1].append(token)
    if len(root) != 1 or len(stack) != 1:
        raise ValueError("expected exactly one balanced prefix body")
    return body(root[0])


def number(token):
    if not isinstance(token, str) or not re.fullmatch(r"[0-9]{1,20}|0x[0-9a-fA-F]{1,16}", token):
        raise ValueError("expected a bounded integer literal")
    value = int(token, 16 if token.startswith("0x") else 10)
    if value >= 2**64:
        raise ValueError("integer does not fit u64")
    return value


def identifier(token):
    if not isinstance(token, str) or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}", token):
        raise ValueError("expected an identifier")
    return token


def expr(tree):
    match tree:
        case "true" | "false":
            return node("bool", value=tree == "true")
        case str(token) if token[0].isdigit():
            return integer(number(token))
        case str(token):
            return name(identifier(token))
        case ["extract", value, offset, width]:
            return node("extract_bits", value=expr(value), offset=number(offset), width=number(width))
        case ["cast", str(ty), value]:
            return node("cast", ty=ty, value=expr(value))
        case ["call", str(function), *args]:
            return call(identifier(function), *(expr(arg) for arg in args))
        case [str(operator), a, b] if operator in BINARY:
            return binary(BINARY[operator], expr(a), expr(b))
        case _:
            raise ValueError("unknown prefix expression or wrong arity")


def body(tree):
    match tree:
        case ["return", value]:
            return returns(expr(value))
        case ["if", condition, yes, no]:
            return branch(expr(condition), body(yes), body(no))
        case ["let", str(binding), str(ty), value, next]:
            return node("let", binding={"name": identifier(binding), "ty": ty}, value=expr(value), next=body(next))
        case _:
            raise ValueError("expected return, if or let body")
