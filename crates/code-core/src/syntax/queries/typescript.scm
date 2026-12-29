(type_identifier) @type
(enum_declaration name: (identifier) @type)
(predefined_type) @type
(type_arguments ["<" ">"] @punctuation)
(type_parameters ["<" ">"] @punctuation)
(method_signature name: (property_identifier) @function)
(abstract_method_signature name: (property_identifier) @function)
(function_signature name: (identifier) @function)
