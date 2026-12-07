;; Lexical editor hints. The compiler determines actual bindings and loans.
(function_declaration) @local.scope
(block) @local.scope
(match_block_arm) @local.scope
(match_value_arm) @local.scope

(parameter name: (identifier) @local.definition)
(binding name: (identifier) @local.definition)

(identifier) @local.reference
