(identifier) @variable
(type_identifier) @type
(class_declaration name: (identifier) @type)
(interface_declaration name: (identifier) @type)
(enum_declaration name: (identifier) @type)
(method_declaration name: (identifier) @function)
(function_definition name: (identifier) @function)
(method_invocation name: (identifier) @function)
(juxt_function_call name: (identifier) @function)
(field_access field: (identifier) @property)
(annotation name: (identifier) @attribute)
(marker_annotation name: (identifier) @attribute)
[(string_literal) (character_literal)] @string
(escape_sequence) @escape
(string_interpolation) @plain
[(decimal_integer_literal) (hex_integer_literal) (octal_integer_literal) (binary_integer_literal) (decimal_floating_point_literal) (hex_floating_point_literal)] @number
[(true) (false) (null_literal) (this) (super)] @constant
[(integral_type) (floating_point_type) (boolean_type) (void_type)] @type
[(line_comment) (block_comment) (shebang)] @comment
