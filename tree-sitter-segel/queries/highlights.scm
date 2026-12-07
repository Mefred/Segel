;; ============================================================================
;; Tree-sitter syntax highlighting for the Segel programming language.
;;
;; Covers the full implemented surface syntax:
;;   - Keywords (matched as string literals since they are not node types)
;;   - Types (primitive, nominal, generic, array, unit)
;;   - Functions, parameters, variables, enum variants, bindings
;;   - Contextual constructors (.Ok, .Err, .BadTag, etc.)
;;   - Literals (booleans, integers, typed integers)
;;   - Operators (binary, unary, assignment, compound)
;;   - Punctuation (brackets, delimiters)
;;   - Contracts (requires, ensures)
;;   - Builtins (core::wrapping_*, core::len, etc.)
;;   - Field access and method calls
;;   - Comments
;; ============================================================================

;; ---------------------------------------------------------------------------
;; Reserved keywords (matched as string literals within grammar rules)
;; Note: `use`, `struct`, `effects`, `result` are reserved by the lexer but
;; rejected by the parser, so they don't appear as token types.
;; ---------------------------------------------------------------------------

"fn" @keyword
"pub" @keyword
"enum" @keyword
"let" @keyword
"var" @keyword
"if" @keyword
"else" @keyword
"while" @keyword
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

;; ---------------------------------------------------------------------------
;; Boolean literals
;; ---------------------------------------------------------------------------

(boolean_literal) @constant.builtin [
  "true"
  "false"
]

;; ---------------------------------------------------------------------------
;; Types (primitive type names are tokenized as Word nodes)
;; ---------------------------------------------------------------------------

(primitive_type) @type.builtin

;; ---------------------------------------------------------------------------
;; Literals
;; ---------------------------------------------------------------------------

(integer_literal) @number
(typed_integer_literal) @number

;; ---------------------------------------------------------------------------
;; Names
;; ---------------------------------------------------------------------------

(identifier) @variable

;; Function names
(function_declaration
  name: (identifier) @function)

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
