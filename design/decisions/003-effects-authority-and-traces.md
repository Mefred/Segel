# ADR 003 · Closed effects, opaque authority and ordered traces

Status: accepted for v0.

Declare closed external-effect upper bounds and pass opaque resource capabilities to trusted operations. Use checked contracts and defined traps. Track memory reads/writes, trap order, divergence, and resource charges separately from public effect bits. Preserve first observable trap class and site, external event order and deterministic responses under fixed host inputs. Use OS isolation for executing untrusted native artifacts.

Ambient permission manifests alone cannot identify which component may use a resource. Global inference and richer effect rows add power with dependency and diagnostic costs. Undefined overflow or build-dependent assertions would allow weaker optimized semantics. Conservative traps can constrain vectorization and alias motion. Use range proofs and separate wrapping operations before introducing stronger contracts.

Reopen effect polymorphism when safe higher-order interface evidence warrants it. Any change to contracts or capability scope must include a type and trace rule, independent oracle and measured impact. [Security and correctness](../security-and-correctness.md), [execution](../execution-performance.md).

## Entry-provisioned standard streams

The first deployed I/O profile accepts exactly the stream grants listed in the manifest as opaque exclusive parameters to the root entry. The program can forward those references to helpers with checked effects. The native ABI erases the capabilities after verification because the trusted adapter binds each direction to one inherited descriptor. This makes the two-direction console profile usable before general affine handles and aggregate transfer results. An owning `Host`, file capabilities and allocation permissions will require separate resource identities and live-handle tracking. Revisit erasure when one direction can have multiple live instances or a descriptor can be replaced. [Hosted semantics](../language-specification.md#hosted-standard-streams).
