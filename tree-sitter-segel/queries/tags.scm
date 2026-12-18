(function_declaration name: (identifier) @name) @definition.function
(constant_declaration name: (identifier) @name) @definition.constant
(enum_declaration name: (identifier) @name) @definition.type
(call_expression function: (identifier) @name) @reference.call
(method_call function: (field_name) @name) @reference.call
