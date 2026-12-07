;; Runnable code detection for Segel: a `pub fn main` is runnable.
(
    (function_declaration
        name: (identifier) @name
        (#eq? @name "main"))
    (#set! tag segel-main)
    (#set! run @name)
)
