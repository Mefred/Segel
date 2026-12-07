;; Tree-sitter queries for the Segel programming language.

(boolean_literal) @constant.builtin [
  "true"
  "false"
]

(primitive_type) @type.builtin

(integer_literal) @number

(identifier) @variable

"(" @punctuation.bracket
")" @punctuation.bracket

(line_comment) @comment
