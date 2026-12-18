;; ============================================================================
;; Tree-sitter syntax highlighting for the Segel programming language.
;;
;; Covers the full implemented surface syntax:
;;   - Keywords (matched as string literals since they are not node types)
;;   - Types (primitive, nominal, generic, array, unit)
;;   - Functions, parameters, variables, enum variants, bindings
;;   - Contextual constructors (.Ok, .Err, .BadTag, etc.)
;;   - Literals (booleans, integers, typed integers, floats)
;;   - Operators (binary, unary, assignment, compound)
;;   - Punctuation (brackets, delimiters)
;;   - Contracts (requires, ensures)
;;   - Builtins (core::wrapping_*, core::len, etc.)
;;   - Field access and function calls
;;   - Comments
;; ============================================================================

;; ---------------------------------------------------------------------------
;; Reserved keywords (matched as string literals within grammar rules)
;; The grammar has a separate node for the contract value `result`.
;; ---------------------------------------------------------------------------

"fn" @keyword
"pub" @keyword
"enum" @keyword
"struct" @keyword
"noncopy" @keyword
"sealed" @keyword
"view" @keyword
"utf8" @keyword
"copy" @keyword
(type_parameter name: (identifier) @type)
"use" @keyword
"let" @keyword
"const" @keyword
"var" @keyword
"if" @keyword
"else" @keyword
"while" @keyword
"loop" @keyword
"for" @keyword
"in" @keyword
"break" @keyword
"continue" @keyword
"return" @keyword
"assert" @keyword
"as" @keyword
"match" @keyword
"mut" @keyword
"requires" @keyword
"ensures" @keyword
"effects" @keyword
"io" @constant.builtin
"with" @keyword
"alloc" @function.builtin
"free" @keyword

;; ---------------------------------------------------------------------------
;; Boolean literals
;; ---------------------------------------------------------------------------

(boolean_literal) @constant.builtin
(result_expression) @variable.builtin

;; ---------------------------------------------------------------------------
;; Types (primitive type names are tokenized as Word nodes)
;; ---------------------------------------------------------------------------

(primitive_type) @type.builtin
(stream_type) @type.builtin

;; ---------------------------------------------------------------------------
;; Literals
;; ---------------------------------------------------------------------------

(integer_literal) @number
(typed_integer_literal) @number
(float_literal) @number
(byte_string_literal) @string
(byte_literal) @string

;; ---------------------------------------------------------------------------
;; Names
;; ---------------------------------------------------------------------------

(identifier) @variable

(named_type) @type
(generic_type path: (type_path) @type)
(call_expression function: (identifier) @function)
(method_call function: (field_name) @function)

;; Function names
(function_declaration
  name: (identifier) @function)

(struct_declaration name: (identifier) @type.definition)
(struct_expression name: (identifier) @type)
(struct_field name: (identifier) @property)
(struct_initializer name: (identifier) @property)

;; Enum names
(enum_declaration
  name: (identifier) @type.definition)

;; Enum variant names
(enum_variant
  name: (identifier) @type.definition)

;; Parameter names
(parameter
  name: (identifier) @variable.parameter)

;; Binding names (let/var)
(binding
  name: (identifier) @variable)

;; Contextual enum constructors (.Ok, .Err, .BadTag, etc.)
(contextual_variant_expression
  variant: (identifier) @function.builtin)

(variant_pattern
  path: (identifier) @function.builtin)

;; ---------------------------------------------------------------------------
;; Punctuation
;; ---------------------------------------------------------------------------

"(" @punctuation.bracket
")" @punctuation.bracket
"{" @punctuation.bracket
"}" @punctuation.bracket
"[" @punctuation.bracket
"]" @punctuation.bracket

"," @punctuation.delimiter
";" @punctuation.delimiter
"::" @punctuation.delimiter
"." @punctuation.delimiter
":" @punctuation.delimiter

;; ---------------------------------------------------------------------------
;; Operators
;; ---------------------------------------------------------------------------

;; Assignment operator symbols
"=" @operator
"+=" @operator
"-=" @operator
"*=" @operator
"/=" @operator
"%=" @operator
"&=" @operator
"|=" @operator
"^=" @operator
"<<=" @operator
">>=" @operator

;; Binary operator symbols
"||" @operator
"&&" @operator
"==" @operator
"!=" @operator
"<" @operator
"<=" @operator
">" @operator
">=" @operator
"|" @operator
"^" @operator
"&" @operator
"<<" @operator
">>" @operator
"+" @operator
"-" @operator
"*" @operator
"/" @operator
"%" @operator

;; Unary operator symbols
"-" @operator
"!" @operator
"~" @operator
"?" @operator
".." @operator
"=>" @operator
"->" @operator

;; ---------------------------------------------------------------------------
;; Properties / field access
;; ---------------------------------------------------------------------------

(field_expression
  field: (field_name) @property)

;; ---------------------------------------------------------------------------
;; Comments
;; ---------------------------------------------------------------------------

(line_comment) @comment

;; ============================================================================
;; End of highlights.scm
;; ============================================================================
