# ADR 011 · Nominal enum implementation slice

Status: construction, comparison, exhaustive matching, and propagation implemented in the tagged scalar profile.

Reserve type identities for named declarations before parsing signatures. A known expected type resolves a dotted variant, then its payload type supplies context to the nested expression. Payloadless variants can omit parentheses. Qualified variants remain available for calls and local initializers with insufficient context.

The first native layout supports one scalar or payloadless-enum payload per variant, including concrete prelude `Option<T>` and `Result<T,E>` applications. It passes payload and tag through a private two-register interface and checks static type identity. The layout deliberately avoids dependency on a target extension for 128-bit ABI arguments. Recursive or multi-value payload layout, enum arrays and user-defined generics remain separate implementation work. Equality compares the logical scalar payload and tag for matching nominal types.

In the paired frame program the contextual form saves 17 tokens across every tested vocabulary. The compiler and model both validate the fully qualified and contextual spellings. [Authoring measurement](../../benchmarks/authoring/README.md).

## Exhaustive matching

Statement and expression matches use one evaluated scrutinee and an exhaustively checked nominal discriminant. One payload binding is introduced in the selected arm, or its value may be ignored explicitly. A final wildcard must cover an unmentioned tag. The native code uses a backend switch and joins value-producing arms using a typed block parameter. The independent reference model walks the chosen arm directly, including preservation of skipped trap behavior.

## Result propagation

Use postfix `?` on the prelude `Result` when the enclosing function returns another `Result` with the same nominal error type. A direct explicit match can express the same operation. Putting that match in authored source requires repeated temporaries and return arms. The propagation primitive preserves operand evaluation order and requires no hidden error conversion. In the paired frame decoder it saves 117, 117, and 120 source tokens across the measured vocabularies. [Authoring measurement](../../benchmarks/authoring/README.md).

The checked interchange advances to version 2 because it attaches a postcondition to the function exit. The evaluator still accepts the original version 1 fixtures. A native function with an `ensures` clause emits one typed return block for normal and propagated returns. A function without that clause can return directly. Independent model and native tests cover both branches, an error that skips a later trap, and a propagated return that triggers a failed postcondition.
