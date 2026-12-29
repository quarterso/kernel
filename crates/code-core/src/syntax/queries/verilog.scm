(simple_identifier) @variable
(escaped_identifier) @variable
((simple_identifier) @constant (#match? @constant "^[A-Z][A-Z0-9_]+$"))
(class_type (simple_identifier) @type)
(text_macro_usage "`" @preprocessor (simple_identifier) @preprocessor)
(text_macro_name (simple_identifier) @constant)
(package_scope (simple_identifier) @type)
(package_import_item . (simple_identifier) @type)
[(string_literal) (quoted_string) (system_lib_string)] @string
[(always_keyword) (case_keyword) (edge_identifier) (lifetime) (module_keyword) (unique_priority)] @keyword
[(integer_vector_type) (integer_atom_type) (non_integer_type) (net_type)] @type
["string" "event" "signed" "unsigned" "chandle"] @type
[(unsigned_number) (decimal_number) (hex_number) (octal_number) (binary_number) (real_number)] @number
[(unbased_unsized_literal) (time_literal)] @number
[(assignment_operator) (unary_operator) (inc_or_dec_operator)] @operator
(module_nonansi_header name: (simple_identifier) @type)
(module_ansi_header name: (simple_identifier) @type)
(interface_ansi_header name: (simple_identifier) @type)
(package_declaration name: (simple_identifier) @type)
(class_declaration name: (simple_identifier) @type)
(module_instantiation instance_type: (simple_identifier) @type)
(gate_instantiation [(n_input_gatetype) (n_output_gatetype) (enable_gatetype)] @type)
(function_body_declaration name: (simple_identifier) @function)
(task_body_declaration name: (simple_identifier) @function)
(tf_call (hierarchical_identifier (simple_identifier) @function .))
(data_type (simple_identifier) @type)
(type_declaration type_name: (simple_identifier) @type)
(named_port_connection port_name: (simple_identifier) @property)
(named_parameter_assignment (simple_identifier) @property)
(param_assignment (simple_identifier) @constant)
(enum_name_declaration (simple_identifier) @constant)
(system_tf_identifier) @function
[(resetall_compiler_directive) (undefineall_compiler_directive)] @preprocessor
[(one_line_comment) (block_comment)] @comment
