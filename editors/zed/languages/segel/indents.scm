;; Auto-indentation rules for Segel.
;;
;; Indent the contents of these constructs.
(function_declaration) @indent
(block) @indent
(if_statement) @indent
(while_statement) @indent
(for_statement) @indent
(match_block) @indent
(match_value_block) @indent
(match_block_arm) @indent
(match_value_arm) @indent

;; Outdent closing braces so sibling constructs stay aligned.
(block
  "}" @end) @indent

;; Align `else` with its preceding `if`.
(match_block_arm
  "}" @end) @indent
