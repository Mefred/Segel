;; Tree-sitter queries for the Segel programming language.
;;
;; Highlighting targets follow the compiler's lexical categories where
;; possible, while staying theme-compatible with popular dark/light themes.

;; ---------------------------------------------------------------- keywords

; Reserved words that introduce declarations or control flow.
(keyword) @keyword [
  "fn"
  "pub"
  "enum"
  "let"
  "var"
  "if"
  "else"
  "while"
  "for"
  "in"
  "break"
  "continue"
  "return"
  "assert"
  "as"
  "match"
  "use"
  "struct"
  "mut"
  "requires"
  "ensures"
  "effects"
  "result"
]

;; Boolean literals.
(boolean_literal) @constant.builtin [
  "true"
  "false"
]

;; Primitive type names.
(primitive_type) @type.builtin

;; ---------------------------------------------------------------- literals

(integer_literal) @number
(typed_integer_literal) @number

;; ---------------------------------------------------------------- names

(identifier) @variable
(parameter.name) @variable.parameter
(function_declaration.name) @function
(enum_declaration.name) @type
(enum_variant.name) @type.definition
(contextual_variant_expression.variant) @function.builtin
(variant_pattern.path) @function.builtin

;; ---------------------------------------------------------------- punctuation

(punctuation.bracket) @punctuation.bracket [
  "(" ")" "{" "}" "[" "]"
]

(punctuation.delimiter) @punctuation.delimiter [
  "," ";" ":"
]

(assignment_operator) @operator [
  "=" "+=" "-=" "*=" "/=" "%="
  "&=" "|=" "^=" "<<=" ">>="
]

(binary_expression.operator) @operator

(unary_expression.operator) @operator

(field_expression.field) @property
(field_name) @property

;; ---------------------------------------------------------------- comments

(line_comment) @comment
