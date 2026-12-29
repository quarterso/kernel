(identifier) @variable
(block . (identifier) @keyword)
(attribute . (identifier) @property)
(object_elem key: (_) @property)
(function_call (identifier) @function)
(get_attr (identifier) @property)
(string_lit) @string
(quoted_template) @string
(template_interpolation) @plain
(heredoc_template) @string
(numeric_lit) @number
[(bool_lit) (null_lit)] @constant
(comment) @comment
