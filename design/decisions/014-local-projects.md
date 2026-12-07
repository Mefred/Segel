# ADR 014 · Explicit local projects and module imports

Status **Implemented for local projects.**

Use a closed manifest of logical module names and relative file paths. Resolve imports from the defining module's public declaration set. Reuse the parser, type checker, reference evaluator and native backend. Assign nominal types project-wide, and share concrete prelude enum applications where their arguments match. Preserve deterministic module order and report source diagnostics against the original module file.

An automatic filesystem search would reduce manifest entries at the cost of more environmental inputs and ambiguous resolution. Separate compiler processes would add scheduling and require serialized type and calling interfaces. The first implementation checks a bounded project together, with explicit inputs available for a later declaration-granular cache. Revisit this boundary with check and build measurements on real modules and explicit ABI/effect interfaces. [Project format](../language-specification.md#local-project-manifests).
