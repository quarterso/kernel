(identifier) @variable
(_ type: (name . (_) @type))
(_ entity: (name . (_) @type))
(_ entity: (identifier) @type)
(_ component: (name . (_) @type))
(_ component: (identifier) @type)
(_ architecture: (_) @type)
(_ library: (_) @type)
(_ package: (_) @type)
(_ function: (identifier) @function)
(_ function: (name . (_) @function))
(_ procedure: (identifier) @function)
(_ procedure: (name . (_) @function))
(_ constant: (_) @constant)
[(library_type) (library_namespace)] @type
[(library_constant) (library_constant_std_logic) (library_constant_boolean)] @constant
(library_function) @function
[(ALL) (OTHERS) (DEFAULT) (OPEN)] @keyword
(subtype_declaration (identifier) @type)
(type_declaration (identifier) @type)
(selection (identifier) @property)
(label) @constant
[(unary_operator) (logical_operator) (shift_operator)] @keyword
[(condition_conversion) (relational_operator) (sign) (adding_operator) (exponentiate)] @operator
[(variable_assignment) (signal_assignment)] @operator
"null" @constant
[(decimal_integer) (decimal_float) (based_literal) (bit_string_literal)] @number
[(string_literal) (character_literal) (string_literal_std_logic)] @string
(unit) @number
(library_constant_unit) @number
[
  (attribute_function) (attribute_range) (attribute_signal) (attribute_subtype) (attribute_type) (attribute_value)
] @attribute
[(line_comment) (block_comment)] @comment
