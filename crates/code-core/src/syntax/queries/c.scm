(identifier) @variable
((identifier) @constant (#match? @constant "^[A-Z][A-Z0-9_]+$"))
[(type_identifier) (primitive_type) (sized_type_specifier)] @type
(field_identifier) @property
(statement_identifier) @constant
(call_expression function: (identifier) @function)
(call_expression function: (field_expression field: (field_identifier) @function))
(function_declarator declarator: (identifier) @function)
[
  "#define" "#elif" "#else" "#endif" "#if" "#ifdef" "#ifndef" "#include" (preproc_directive)
] @preprocessor
(preproc_defined "defined" @preprocessor)
(preproc_function_def name: (identifier) @function)
(preproc_def name: (identifier) @constant)
; The grammar keeps the body of a macro as plain text.
(preproc_arg) @inject.c
[(string_literal) (system_lib_string) (char_literal) (concatenated_string)] @string
(escape_sequence) @escape
(number_literal) @number
[(true) (false) (null)] @constant
(comment) @comment
