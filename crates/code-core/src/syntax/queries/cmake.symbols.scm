(function_def (function_command (argument_list . (argument) @name))) @function
(macro_def (macro_command (argument_list . (argument) @name))) @macro
((normal_command (identifier) @_command (argument_list . (argument) @name)) @section (#match? @_command "^(add_executable|add_library|add_custom_target|project)$"))
