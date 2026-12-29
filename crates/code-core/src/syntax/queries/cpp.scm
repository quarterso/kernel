(namespace_identifier) @type
(auto) @type
(this) @keyword
(call_expression function: (qualified_identifier name: (identifier) @function))
(template_function name: (identifier) @function)
(template_method name: (field_identifier) @function)
(function_declarator declarator: (qualified_identifier name: (identifier) @function))
(function_declarator declarator: (field_identifier) @function)
(destructor_name) @function
(destructor_name (identifier) @function)
(operator_name) @function
(template_argument_list ["<" ">"] @punctuation)
(template_parameter_list ["<" ">"] @punctuation)
(raw_string_literal) @string
(attribute_declaration) @attribute
