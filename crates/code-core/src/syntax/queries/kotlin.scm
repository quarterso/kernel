(identifier) @variable
(user_type (identifier) @type)
(class_declaration name: (identifier) @type)
(object_declaration name: (identifier) @type)
(type_parameter (identifier) @type)
(function_declaration name: (identifier) @function)
(call_expression (identifier) @function)
(call_expression (navigation_expression (identifier) @function .))
(navigation_expression (identifier) . (identifier) @property)
(enum_entry (identifier) @constant)
(annotation) @attribute
(file_annotation) @attribute
(string_literal) @string
(multiline_string_literal) @string
(character_literal) @string
(escape_sequence) @escape
(interpolation) @plain
(number_literal) @number
(float_literal) @number
(label) @constant
[(line_comment) (block_comment) (shebang)] @comment
((identifier) @constant (#match? @constant "^[A-Z][A-Z0-9_]+$"))
(modifiers [(visibility_modifier) (class_modifier) (function_modifier) (member_modifier) (inheritance_modifier) (property_modifier) (parameter_modifier) (platform_modifier)] @keyword)
