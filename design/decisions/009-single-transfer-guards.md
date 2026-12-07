# ADR 009 · Single-transfer conditional guards

Status: accepted and implemented.

Allow unbraced `if (condition)` followed by one semicolon-terminated `return`, `continue`, or `break`. Lower the body to the same one-statement branch used for the braced form. An `else` uses braces around both branches, and general statements or nested conditionals need a block.

The restriction avoids an unmatched nested conditional and makes a missing branch boundary a parser error. In the authored sum and checksum examples it saved two tokens per guard across three tokenizer vocabularies. Fully braced conditionals remain available, including one-statement branches. Explore broader syntax only if a paired model trial demonstrates lower repair cost at matched reliability. [Syntax study](../syntax.md#conditional-syntax-pilot), [surface specification](../surface-specification.md).

A chained conditional may use `else if` when each arm has a braced body. It lowers to nested checked conditionals on false branches. Unbraced transfers retain their original grammar without an `else`. Differential tests verify skipped conditions and original trap attribution.
