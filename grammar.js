/**
 * Tree-sitter grammar for the Segel programming language.
 *
 * This grammar tracks the syntax accepted by the current `segel-frontend`
 * parser (crates/segel-frontend/src/{lex,parse}.rs). It intentionally accepts
 * a few spellings that the checker later rejects (for example chained
 * comparisons) so that editors can still build a
 * useful tree while the user is typing.
 */

function binary($, precedence, operators) {
  return prec.left(precedence, seq(
    field('left', $.expression),
    field('operator', choice(...operators)),
    field('right', $.expression),
  ));
}

const integer = /(?:0x[0-9a-fA-F](?:_?[0-9a-fA-F])*|0b[01](?:_?[01])*|[0-9](?:_?[0-9])*)/;
const suffix = /(?:i8|i16|i32|i64|isize|u8|u16|u32|u64|usize)/;

module.exports = grammar({
  name: 'segel',

  extras: $ => [$.line_comment, /\s/],

  // Rules in `conflicts` let Tree-sitter try several interpretations instead
  // of failing to generate the parser when two rules share a prefix.
  // `generic_type` and `named_type` share the `identifier <` prefix, so
  // Tree-sitter tries both interpretations at that point.
  conflicts: $ => [
    [$.generic_type, $.named_type],
    [$.condition, $.parenthesized_expression],
    [$.primary_expression, $.struct_expression],
  ],

  rules: {
    source_file: $ => seq(
      repeat($.use_declaration),
      repeat(choice($.function_declaration, $.enum_declaration, $.struct_declaration, $.constant_declaration)),
    ),

    use_declaration: $ => seq('use', field('path', $.scoped_identifier), ';'),

    // ---------------------------------------------------------------- modules

    constant_declaration: $ => seq(
      optional('pub'), 'const', field('name', $.identifier), ':',
      field('type', $.primitive_type), '=', field('value', $.expression), ';',
    ),

    function_declaration: $ => seq(
      optional('pub'),
      'fn',
      field('name', $.identifier),
      optional($.type_parameters),
      field('parameters', $.parameters),
      '->',
      field('result', $.type),
      optional($.effects_clause),
      optional($.requires_clause),
      optional($.ensures_clause),
      choice(
        field('body', alias($.function_block, $.block)),
        seq('=', field('body', $.expression), ';'),
      ),
    ),

    type_parameters: $ => seq('<', $.type_parameter, repeat(seq(',', $.type_parameter)), '>'),
    type_parameter: $ => seq(field('name', $.identifier), optional(seq(':', 'copy'))),
    type_arguments: $ => seq('<', $.type, repeat(seq(',', $.type)), '>'),

    parameters: $ => seq(
      '(',
      optional(seq(
        choice($.parameter, $.update_receiver),
        repeat(seq(',', $.parameter)),
        optional(','),
      )),
      ')',
    ),

    update_receiver: $ => seq('mut', 'self', ':', field('type', $.type)),

    parameter: $ => seq(
      field('name', $.identifier),
      ':',
      field('type', $.parameter_type),
    ),

    parameter_type: $ => choice(
      $.type,
      $.slice_type,
      seq('&', 'mut', field('capability', $.stream_type)),
    ),

    stream_type: _ => seq('host', '::', choice('Reader', 'Writer')),

    effects_clause: _ => seq('effects', '(', 'io', ')'),

    requires_clause: $ => seq('requires', $.condition),

    ensures_clause: $ => seq('ensures', $.condition),

    // ------------------------------------------------------------------ enums

    struct_declaration: $ => seq(
      optional('pub'), 'struct', optional(choice('noncopy', 'sealed')),
      field('name', $.identifier),
      optional($.type_parameters),
      optional($.prefix_view),
      '{',
      optional(seq($.struct_field, repeat(seq(',', $.struct_field)), optional(','))),
      '}',
    ),

    prefix_view: $ => seq('view', '(', choice(
      seq(optional('mut'), field('storage', choice($.identifier, alias('utf8', $.identifier))), '[', '..', field('length', $.identifier), ']'),
      seq('utf8', field('storage', $.identifier)),
    ), ')'),

    struct_field: $ => seq(field('name', $.identifier), ':', field('type', $.type)),

    enum_declaration: $ => seq(
      optional('pub'),
      'enum',
      field('name', $.identifier),
      optional($.type_parameters),
      '{',
      optional(seq(
        $.enum_variant,
        repeat(seq(',', $.enum_variant)),
        optional(','),
      )),
      '}',
    ),

    enum_variant: $ => seq(
      field('name', $.identifier),
      optional($.variant_payload),
    ),

    variant_payload: $ => seq(
      '(',
      optional(field('type', $.type)),
      ')',
    ),

    // ------------------------------------------------------------------ types

    type: $ => choice(
      $.primitive_type,
      $.generic_type,
      $.box_type,
      $.named_type,
      $.array_type,
      $.unit_type,
    ),

    primitive_type: _ => choice(
      'i8', 'i16', 'i32', 'i64', 'isize',
      'u8', 'u16', 'u32', 'u64', 'usize',
      'bool', 'f32', 'f64',
    ),

    // A nominal type path: either a plain identifier (`Result`) or a qualified
    // path (`core::len`). Generic arguments may follow.
    type_path: $ => choice($.scoped_identifier, $.identifier),

    generic_type: $ => seq(
      field('path', $.type_path),
      '<',
      field('first', $.type),
      repeat(seq(',', $.type)),
      '>',
    ),

    named_type: $ => $.type_path,

    box_type: $ => seq('Box', '<', field('element', choice($.type, $.boxed_slice_element)), '>'),
    boxed_slice_element: $ => seq('[', field('element', $.type), ']'),

    array_type: $ => seq(
      '[',
      field('element', $.type),
      ';',
      field('length', choice($.expression, $.inferred_length)),
      ']',
    ),

    unit_type: _ => seq('(', ')'),

    local_type: $ => choice($.type, $.slice_type),

    slice_type: $ => seq('&', choice(
      seq(optional('mut'), '[', field('element', $.type), ']'),
      $.named_type, $.generic_type,
    )),

    inferred_length: _ => '_',

    // ------------------------------------------------------------- statements

    block: $ => seq(
      '{',
      repeat($._statement),
      '}',
    ),

    function_block: $ => seq(
      '{',
      repeat($._statement),
      optional(field('tail', $.expression)),
      '}',
    ),

    _statement: $ => choice(
      $.let_statement,
      $.assert_statement,
      $.if_statement,
      $.while_statement,
      $.loop_statement,
      $.for_statement,
      $.borrow_scope,
      $.split_view_statement,
      $.allocation_scope,
      $.box_scope,
      $.open_box_scope,
      $.free_statement,
      $.match_statement,
      $.return_statement,
      $.break_statement,
      $.continue_statement,
      $.assignment_statement,
      $.expression_statement,
      $.block,
    ),

    let_statement: $ => seq(
      choice(seq('let', optional('mut')), 'var'),
      $.binding,
      repeat(seq(',', $.binding)),
      optional(','),
      ';',
    ),

    binding: $ => seq(
      field('name', $.identifier),
      optional(seq(':', field('type', $.local_type))),
      '=',
      field('value', $.expression),
    ),

    assert_statement: $ => seq('assert', $.condition, ';'),

    condition: $ => seq('(', field('value', $.expression), ')'),

    borrow_scope: $ => seq(
      'with', field('parent', $.borrow_expression),
      'as', field('view', $.identifier), field('body', $.function_block),
    ),

    split_view_statement: $ => seq(
      'with', 'core', '::', 'split_at_mut', '(',
      field('parent', $.expression), ',', field('at', $.expression), ')',
      'as', '(', field('left', $.identifier), ',', field('right', $.identifier), ')',
      field('body', $.function_block),
    ),

    allocation_scope: $ => seq(
      'with', 'core', '::', 'alloc',
      optional(seq('<', field('element', $.type), '>')),
      '(', field('size', $.expression), optional(seq(',', field('initializer', $.expression))), ')',
      'as', field('buffer', $.identifier), field('body', $.function_block),
      optional(seq('else', field('on_failure', $.function_block))),
    ),

    box_scope: $ => seq(
      'with', 'core', '::', 'box',
      '<', field('element', choice($.type, $.boxed_slice_element)), '>',
      '(', field('initializer', $.expression), ')',
      'as', field('owner', $.identifier), field('body', $.function_block),
      optional(seq('else', field('on_failure', $.function_block))),
    ),

    open_box_scope: $ => seq(
      'with', 'core', '::', 'open_box',
      '(', field('owner', $.expression), ')',
      'as', field('view', $.identifier), field('body', $.function_block),
    ),

    free_statement: $ => seq('free', field('buffer', $.expression), ';'),

    if_statement: $ => choice(
      $._braced_if,
      seq(
        'if',
        $._control_condition,
        $._control_transfer,
      ),
    ),

    _braced_if: $ => seq(
      'if',
      $._control_condition,
      field('then', $.block),
      optional(seq('else', field('else', choice($.block, alias($._braced_if, $.if_statement))))),
    ),

    _control_condition: $ => choice(prec.dynamic(1, $.condition), $.expression),

    while_statement: $ => seq(
      'while',
      $._control_condition,
      field('body', $.block),
    ),

    loop_statement: $ => seq('loop', field('body', $.block)),

    for_statement: $ => seq(
      'for',
      choice(seq('(', field('loop', $.for_loop), ')'), field('loop', $.for_loop)),
      field('body', $.block),
    ),

    for_loop: $ => seq(
      choice(seq('&', 'mut', field('index', $.identifier)),
        field('index', choice($.identifier, $.wildcard_pattern))),
      'in',
      field('lower', $.expression),
      optional(seq('..', field('upper', $.expression))),
    ),

    match_statement: $ => seq(
      'match',
      $._control_condition,
      field('arms', $.match_block),
    ),

    _control_transfer: $ => choice(
      $.return_statement,
      $.break_statement,
      $.continue_statement,
    ),

    return_statement: $ => seq('return', optional($.expression), ';'),

    break_statement: _ => seq('break', ';'),

    continue_statement: _ => seq('continue', ';'),

    assignment_statement: $ => seq(
      field('place', $.expression),
      field('operator', $.assignment_operator),
      field('value', $.expression),
      ';',
    ),

    assignment_operator: _ => choice(
      '=', '+=', '-=', '*=', '/=', '%=',
      '&=', '|=', '^=', '<<=', '>>=',
    ),

    expression_statement: $ => seq($.expression, ';'),

    // ------------------------------------------------------------------ matches

    match_block: $ => seq(
      '{',
      $.match_block_arm,
      repeat(seq(optional(','), $.match_block_arm)),
      optional(','),
      '}',
    ),

    match_value_block: $ => seq(
      '{',
      $.match_value_arm,
      repeat(seq(',', $.match_value_arm)),
      optional(','),
      '}',
    ),

    match_block_arm: $ => seq(
      field('pattern', $.pattern),
      '=>',
      field('body', $.block),
    ),

    match_value_arm: $ => seq(
      field('pattern', $.pattern),
      '=>',
      field('body', $.expression),
    ),

    pattern: $ => choice(
      $.wildcard_pattern,
      $.variant_pattern,
      $.literal_pattern,
    ),

    wildcard_pattern: _ => '_',

    variant_pattern: $ => seq(
      field('path', choice(
        seq('.', $.identifier),
        seq($.identifier, '::', $.identifier),
      )),
      optional($.pattern_payload),
    ),

    pattern_payload: $ => seq(
      '(',
      optional(choice($.wildcard_pattern, $.identifier, $.literal_pattern)),
      ')',
    ),

    literal_pattern: $ => choice(
      $.boolean_literal,
      $.byte_literal,
      seq(optional('-'), choice($.integer_literal, $.typed_integer_literal)),
    ),

    // -------------------------------------------------------------- expressions

    expression: $ => choice(
      $.binary_expression,
      $.cast_expression,
      $.unary_expression,
      $.borrow_expression,
      $.deref_expression,
      $.index_expression,
      $.field_expression,
      $.length_expression,
      $.method_call,
      $.try_expression,
      $.primary_expression,
    ),

    binary_expression: $ => choice(
      prec.left(1, seq(
        field('left', $.expression),
        field('operator', '||'),
        field('right', $.expression),
      )),
      prec.left(2, seq(
        field('left', $.expression),
        field('operator', '&&'),
        field('right', $.expression),
      )),
      prec.left(3, seq(
        field('left', $.expression),
        field('operator', choice('==', '!=')),
        field('right', $.expression),
      )),
      prec.left(4, seq(
        field('left', $.expression),
        field('operator', choice('<', '<=', '>', '>=')),
        field('right', $.expression),
      )),
      prec.left(5, seq(
        field('left', $.expression),
        field('operator', '|'),
        field('right', $.expression),
      )),
      prec.left(6, seq(
        field('left', $.expression),
        field('operator', '^'),
        field('right', $.expression),
      )),
      prec.left(7, seq(
        field('left', $.expression),
        field('operator', '&'),
        field('right', $.expression),
      )),
      prec.left(8, seq(
        field('left', $.expression),
        field('operator', choice('<<', '>>')),
        field('right', $.expression),
      )),
      prec.left(9, seq(
        field('left', $.expression),
        field('operator', choice('+', '-')),
        field('right', $.expression),
      )),
      prec.left(10, seq(
        field('left', $.expression),
        field('operator', choice('*', '/', '%')),
        field('right', $.expression),
      )),
    ),

    cast_expression: $ => prec.left(11, seq(
      field('value', $.expression),
      'as',
      field('type', $.type),
    )),

    unary_expression: $ => prec(12, seq(
      field('operator', choice('-', '!', '~')),
      field('operand', $.expression),
    )),

    borrow_expression: $ => prec.right(12, seq(
      '&',
      optional('mut'),
      optional('*'),
      field('name', $.identifier),
      repeat(seq('.', field('field', $.identifier))),
      optional(seq('[', optional(field('start', $.expression)), '..',
        optional(field('end', $.expression)), ']')),
    )),

    deref_expression: $ => prec(12, seq(
      '*',
      field('name', $.identifier),
    )),

    index_expression: $ => prec.left(13, seq(
      field('array', $.expression),
      '[',
      field('index', $.expression),
      ']',
    )),

    field_expression: $ => prec.left(13, seq(
      field('value', $.expression),
      '.',
      field('field', $.field_name),
    )),

    method_call: $ => prec.left(14, seq(
      field('receiver', $.expression), '.',
      field('function', $.field_name),
      optional(seq('::', $.type_arguments)),
      field('arguments', $.arguments),
    )),

    length_expression: $ => prec.left(13, seq(field('value', $.expression), '.', 'len', '(', ')')),

    field_name: _ => choice('len', /[A-Za-z_][A-Za-z_0-9]*/),

    try_expression: $ => prec.left(13, seq(
      field('value', $.expression),
      '?',
    )),

    primary_expression: $ => choice(
      $.boolean_literal,
      $.integer_literal,
      $.typed_integer_literal,
      $.float_literal,
      $.byte_string_literal,
      $.byte_literal,
      $.unit_expression,
      $.parenthesized_expression,
      $.array_expression,
      $.struct_expression,
      $.contextual_variant_expression,
      $.qualified_call_expression,
      $.call_expression,
      $.cast_intrinsic_expression,
      $.match_expression,
      $.if_expression,
      $.result_expression,
      $.identifier,
    ),

    boolean_literal: _ => choice('true', 'false'),

    float_literal: _ => token(prec(2,
      /[0-9](?:_?[0-9])*(?:\.[0-9](?:_?[0-9])*(?:[eE][+-]?[0-9](?:_?[0-9])*)?(?:f32|f64)?|[eE][+-]?[0-9](?:_?[0-9])*(?:f32|f64)?|f32|f64)/,
    )),

    integer_literal: _ => integer,

    typed_integer_literal: _ => token(prec(1, seq(integer, suffix))),

    byte_string_literal: _ => token(seq('b"', repeat(choice(
      /[\x20-\x21\x23-\x5b\x5d-\x7e]/,
      /\\[0nrt\\"]/,
      /\\x[0-9a-fA-F]{2}/,
    )), '"')),

    byte_literal: _ => token(seq("b'", choice(
      /[\x20-\x26\x28-\x5b\x5d-\x7e]/,
      /\\[0nrt\\']/,
      /\\x[0-9a-fA-F]{2}/,
    ), "'")),

    unit_expression: _ => seq('(', ')'),

    parenthesized_expression: $ => seq('(', $.expression, ')'),

    array_expression: $ => choice(
      seq('[', ']'),
      seq('[', field('value', $.expression), ';', field('length', $.expression), ']'),
      seq(
        '[',
        field('value', $.expression),
        repeat(seq(',', field('value', $.expression))),
        optional(','),
        ']',
      ),
    ),

    struct_expression: $ => seq(
      field('name', $.identifier),
      optional(seq('::', $.type_arguments)),
      '{',
      optional(seq($.struct_initializer, repeat(seq(',', $.struct_initializer)), optional(','))),
      '}',
    ),

    struct_initializer: $ => seq(field('name', $.identifier), ':', field('value', $.expression)),

    contextual_variant_expression: $ => seq(
      '.',
      field('variant', $.identifier),
      optional(field('arguments', $.arguments)),
    ),

    qualified_call_expression: $ => seq(
      field('path', $.scoped_identifier),
      optional(field('arguments', $.arguments)),
    ),

    call_expression: $ => seq(
      field('function', $.identifier),
      optional(seq('::', $.type_arguments)),
      field('arguments', $.arguments),
    ),

    scoped_identifier: $ => seq(
      field('namespace', $.identifier),
      '::',
      field('name', $.identifier),
    ),

    cast_intrinsic_expression: $ => seq(
      field('namespace', $.identifier),
      '::',
      field('function', $.identifier),
      '::',
      '<',
      field('type', $.type),
      '>',
      field('arguments', $.arguments),
    ),

    match_expression: $ => seq(
      'match',
      $._control_condition,
      field('arms', $.match_value_block),
    ),

    if_expression: $ => seq(
      'if',
      $._control_condition,
      field('then', $.value_block),
      'else',
      field('else', choice($.value_block, $.if_expression)),
    ),

    value_block: $ => seq('{', field('value', $.expression), '}'),

    result_expression: _ => 'result',

    arguments: $ => seq(
      '(',
      optional(seq(
        $.expression,
        repeat(seq(',', $.expression)),
        optional(','),
      )),
      ')',
    ),

    identifier: _ => /[A-Za-z_][A-Za-z0-9_]*/,

    // --------------------------------------------------------------- comments

    line_comment: _ => token(seq('//', /.*/)),
  },
});
