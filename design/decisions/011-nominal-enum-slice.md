# ADR 011 · Nominal enum implementation slice

Status: construction and comparison implemented.

Reserve type identities for named declarations before parsing signatures. A known expected type resolves a dotted variant, then its payload type supplies context to the nested expression. Payloadless variants can omit parentheses. Qualified variants remain available for calls and local initializers with insufficient context.

The first native layout supports one scalar or payloadless-enum payload per variant, including concrete prelude `Option<T>` and `Result<T,E>` applications. It passes payload and tag through a private two-register interface and checks static type identity. The layout deliberately avoids dependency on a target extension for 128-bit ABI arguments. Recursive or multi-value payload layout, enum arrays and user-defined generics remain separate implementation work. Equality compares the logical scalar payload and tag for matching nominal types.

In the paired frame program the contextual form saves 17 tokens across every tested vocabulary. The compiler and model both validate the fully qualified and contextual spellings. [Authoring measurement](../../benchmarks/authoring/README.md).

## Exhaustive matching

Statement and expression matches use one evaluated scrutinee and an exhaustively checked nominal discriminant. One payload binding is introduced in the selected arm, or its value may be ignored explicitly. A final wildcard must cover an unmentioned tag. The native code uses a backend switch and joins value-producing arms using a typed block parameter. The independent reference model walks the chosen arm directly, including preservation of skipped trap behavior.
