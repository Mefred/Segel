;; ============================================================================
;; Tree-sitter syntax highlighting for the Segel programming language.
;;
;; Covers the implemented surface syntax using node types that exist in the
;; grammar. Keywords are matched as string literals; variable/type names are
;; matched via the generic `identifier` node.
;; ============================================================================

;; ---------------------------------------------------------------------------
;; Reserved keywords (matched as string literals)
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
;; Names (all identifiers use the same highlight; specific roles like
;; function names, parameters, variants share the `identifier` node)
;; ---------------------------------------------------------------------------

(identifier) @variable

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
;; Comments
;; ---------------------------------------------------------------------------

(line_comment) @comment

;; ============================================================================
;; End of highlights.scm
;; ============================================================================
