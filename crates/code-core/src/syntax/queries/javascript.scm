(identifier) @variable
(property_identifier) @property
(private_property_identifier) @property
[(shorthand_property_identifier) (shorthand_property_identifier_pattern)] @variable
(statement_identifier) @constant
((identifier) @type (#match? @type "^[A-Z]"))
((identifier) @constant (#match? @constant "^[A-Z][A-Z0-9_]+$"))
(call_expression function: (identifier) @function)
(call_expression function: (member_expression property: [(property_identifier) (private_property_identifier)] @function))
(new_expression constructor: (identifier) @type)
(function_expression name: (identifier) @function)
(function_declaration name: (identifier) @function)
(generator_function_declaration name: (identifier) @function)
(method_definition name: [(property_identifier) (private_property_identifier)] @function)
(variable_declarator name: (identifier) @function value: [(function_expression) (arrow_function)])
(pair key: (property_identifier) @function value: [(function_expression) (arrow_function)])
(assignment_expression left: (member_expression property: (property_identifier) @function) right: [(function_expression) (arrow_function)])
(decorator "@" @attribute)
(decorator (identifier) @attribute)
(decorator (call_expression function: (identifier) @attribute))
[(this) (super)] @keyword
[(true) (false) (null) (undefined)] @constant
(number) @number
[(string) (template_string) (regex)] @string
(escape_sequence) @escape
(template_substitution) @plain
(optional_chain) @punctuation
"=>" @operator
[(comment) (hash_bang_line)] @comment
