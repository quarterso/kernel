(identifier) @variable
((identifier) @type (#match? @type "^[A-Z]"))
((identifier) @constant (#match? @constant "^[A-Z][A-Z0-9_]+$"))
(type_identifier) @type
[(boolean_type) (integral_type) (floating_point_type) (void_type)] @type
(field_access field: (identifier) @property)
((field_access field: (identifier) @constant) (#match? @constant "^[A-Z][A-Z0-9_]+$"))
(method_declaration name: (identifier) @function)
(method_invocation name: (identifier) @function)
(method_reference (identifier) @function .)
(constructor_declaration name: (identifier) @function)
(type_arguments ["<" ">"] @punctuation)
(type_parameters ["<" ">"] @punctuation)
(annotation "@" @attribute name: (_) @attribute)
(marker_annotation "@" @attribute name: (_) @attribute)
[(this) (super)] @keyword
[
  (hex_integer_literal) (decimal_integer_literal) (octal_integer_literal) (binary_integer_literal)
  (decimal_floating_point_literal) (hex_floating_point_literal)
] @number
[(character_literal) (string_literal)] @string
(escape_sequence) @escape
[(true) (false) (null_literal)] @constant
[(line_comment) (block_comment)] @comment
