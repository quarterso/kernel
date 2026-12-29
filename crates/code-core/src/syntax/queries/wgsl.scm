(identifier) @variable
(type_declaration) @type
(function_declaration name: (identifier) @function)
(struct_declaration name: (identifier) @type)
(type_constructor_or_function_call_expression (type_declaration) @function)
(attribute) @attribute
[(int_literal) (float_literal)] @number
(bool_literal) @constant
[(address_space) (access_mode)] @constant
[(preproc_import) (define_import_path)] @preprocessor
[(line_comment) (block_comment)] @comment
