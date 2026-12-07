;; Local variable and symbol scope queries for Segel.
;; These power symbol highlighting (e.g. distinguishing definitions from
;; references) and rename/go-to-definition in editors that consume locals.

;; Function names are definitions.
(function_declaration.name) @scope.definition @local.definition.function

;; Parameter names.
(parameter.name) @scope.definition @local.definition.parameter

;; Let/var bindings.
(binding.name) @scope.definition @local.definition.let

;; All identifiers can be references; the editor resolves them.
(identifier) @scope.reference @local.reference

;; Variant names in patterns and constructors bind nothing themselves but
;; are references to the enum variant.
(variant_pattern.path) @scope.reference
(contextual_variant_expression.variant) @scope.reference
