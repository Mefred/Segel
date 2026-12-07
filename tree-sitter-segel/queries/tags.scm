;; Tag queries for Segel: function and type outlines.
;; These power symbol outlines in editors.

(function_declaration) @tag.function
    (function_declaration.name) @tag.name

(enum_declaration) @tag.type
    (enum_declaration.name) @tag.name
