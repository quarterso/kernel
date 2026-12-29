(class_definition name: (identifier) @name) @class
(function_definition name: (identifier) @name) @function
(module (expression_statement (assignment left: (identifier) @name) @constant)
  (#match? @name "^[A-Z][A-Z0-9_]*$"))
