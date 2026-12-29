[(string) (raw_string) (ansi_c_string) (translated_string) (heredoc_body) (heredoc_start) (heredoc_end)] @string
(command_name) @function
(function_definition name: (word) @function)
[(variable_name) (special_variable_name)] @variable
(command argument: (word) @constant (#match? @constant "^-"))
[(command_substitution) (process_substitution) (expansion)] @plain
(simple_expansion "$" @variable)
(expansion ["${" "}"] @punctuation)
(command_substitution ["$(" ")"] @punctuation)
(process_substitution ["<(" ">(" ")"] @punctuation)
(number) @number
(test_operator) @operator
(file_descriptor) @number
(comment) @comment
