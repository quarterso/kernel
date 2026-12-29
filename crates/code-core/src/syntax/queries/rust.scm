; In every query here a later rule wins over an earlier one for the same node, and an inner node is on top of the
; node around it. Keywords, operators and brackets have their colour without a rule.
(identifier) @variable
(type_identifier) @type
(primitive_type) @type
(field_identifier) @property
(shorthand_field_identifier) @property
((identifier) @type (#match? @type "^[A-Z]"))
((identifier) @constant (#match? @constant "^[A-Z][A-Z0-9_]+$"))
[(self) (super) (crate) (metavariable)] @keyword
(mutable_specifier) @keyword
(lifetime) @attribute
(lifetime (identifier) @attribute)
(call_expression function: (identifier) @function)
(call_expression function: (field_expression field: (field_identifier) @function))
(call_expression function: (scoped_identifier name: (identifier) @function))
(generic_function function: (identifier) @function)
(generic_function function: (scoped_identifier name: (identifier) @function))
(generic_function function: (field_expression field: (field_identifier) @function))
((call_expression function: (identifier) @type) (#match? @type "^[A-Z]"))
((call_expression function: (scoped_identifier name: (identifier) @type)) (#match? @type "^[A-Z]"))
(function_item name: (identifier) @function)
(function_signature_item name: (identifier) @function)
(macro_invocation macro: (identifier) @function "!" @function)
(macro_invocation macro: (scoped_identifier name: (identifier) @function) "!" @function)
(macro_definition name: (identifier) @function)
(type_arguments ["<" ">"] @punctuation)
(type_parameters ["<" ">"] @punctuation)
(attribute_item) @attribute
(inner_attribute_item) @attribute
(attribute (identifier) @attribute)
(attribute (scoped_identifier) @attribute)
(attribute (scoped_identifier (identifier) @attribute))
[(string_literal) (raw_string_literal) (char_literal)] @string
(escape_sequence) @escape
[(integer_literal) (float_literal)] @number
(boolean_literal) @constant
[(line_comment) (block_comment)] @comment
