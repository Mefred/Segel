# ADR 003 · Closed effects, opaque authority and ordered traces

Status: accepted for v0.

Declare closed external-effect upper bounds and pass opaque resource capabilities to trusted operations. Use checked contracts and defined traps. Track memory reads/writes, trap order, divergence, and resource charges separately from public effect bits. Preserve first observable trap class and site, external event order and deterministic responses under fixed host inputs. Use OS isolation for executing untrusted native artifacts.

Ambient permission manifests alone cannot identify which component may use a resource. Global inference and richer effect rows add power with dependency and diagnostic costs. Undefined overflow or build-dependent assertions would allow weaker optimized semantics. Conservative traps can constrain vectorization and alias motion. Use range proofs and separate wrapping operations before introducing stronger contracts.

Reopen effect polymorphism when safe higher-order interface evidence warrants it. Any change to contracts or capability scope must include a type and trace rule, independent oracle and measured impact. [Security and correctness](../security-and-correctness.md), [execution](../execution-performance.md).
