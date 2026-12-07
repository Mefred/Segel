# Reference conformance fixtures

JSON fixtures contain format version 1, a function table, and a source-spanned tree of scalar expressions and statements. Function index 0 is the test entry. Parameters occupy the first local slots. Integers encode their type and zero-extended bit pattern. These fixtures are hand-authored independently of source parsing and lowering.

The initial fixtures check function and loop execution, short-circuit behavior, the first evaluated trap site, and explicit observation budgets for divergence and recursion. Exhaustive signed and unsigned byte arithmetic tests supplement the fixtures. The evaluator currently models the scalar subset. Memory, capability traces and ownership fixtures follow in later increments.
