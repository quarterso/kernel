(identifier) @variable
(function_definition name: (name) @function)
(class_name_statement name: (name) @type)
(class_definition name: (name) @type)
(enum_definition name: (name) @type)
(signal_statement name: (name) @function)
(variable_statement name: (name) @variable)
(const_statement name: (name) @constant)
(type (identifier) @type)
(call . (identifier) @function)
(attribute_call . (identifier) @function)
(attribute (_) (identifier) @property)
(annotation) @attribute
[(string) (string_name) (node_path) (get_node)] @string
(escape_sequence) @escape
[(integer) (float)] @number
[(true) (false) (null)] @constant
[(comment) (region_start) (region_end)] @comment
