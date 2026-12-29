(identifier) @variable
(attribute attribute: (identifier) @property)
(keyword_argument name: (identifier) @property)
((identifier) @type (#match? @type "^[A-Z]"))
((identifier) @constant (#match? @constant "^[A-Z][A-Z0-9_]+$"))
((identifier) @keyword (#any-of? @keyword "self" "cls"))
(type (identifier) @type)
(type (subscript value: (identifier) @type subscript: (identifier) @type))
(generic_type (identifier) @type)
(call function: (identifier) @function)
(call function: (attribute attribute: (identifier) @function))
((call function: (identifier) @type) (#match? @type "^[A-Z]"))
((call function: (attribute attribute: (identifier) @type)) (#match? @type "^[A-Z]"))
(function_definition name: (identifier) @function)
(class_definition name: (identifier) @type)
(decorator "@" @attribute)
(decorator (identifier) @attribute)
(decorator (attribute (identifier) @attribute))
(decorator (call function: (identifier) @attribute))
(decorator (call function: (attribute (identifier) @attribute)))
[(integer) (float)] @number
[(none) (true) (false) (ellipsis)] @constant
(string) @string
(escape_sequence) @escape
(interpolation) @plain
(format_specifier) @string
(comment) @comment
