(module_declaration (module_ansi_header name: (_) @name)) @module
(module_declaration (module_nonansi_header name: (_) @name)) @module
(interface_declaration (interface_ansi_header name: (_) @name)) @interface
(package_declaration name: (_) @name) @module
(class_declaration name: (_) @name) @class
(function_declaration (function_body_declaration name: (_) @name)) @function
(task_declaration (task_body_declaration name: (_) @name)) @function
(type_declaration type_name: (_) @name) @type
