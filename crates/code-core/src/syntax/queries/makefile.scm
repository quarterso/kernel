(targets (word) @function)
(variable_assignment name: (word) @variable)
(variable_reference (word) @variable)
(variable_reference ["$" "(" ")" "{" "}"] @punctuation)
(function_call ["$" "(" ")"] @punctuation)
(function_call function: _ @function)
(automatic_variable) @variable
(text) @plain
(string) @string
(raw_text) @string
(shell_text) @plain
(comment) @comment
