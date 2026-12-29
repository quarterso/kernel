(tag_name) @tag
[(nesting_selector) (universal_selector)] @tag
[(class_name) (id_name)] @type
(id_selector "#" @punctuation)
(attribute_name) @attribute
(pseudo_class_selector (class_name) @attribute)
(pseudo_element_selector (tag_name) @attribute)
[(property_name) (feature_name)] @property
((property_name) @variable (#match? @variable "^--"))
(plain_value) @constant
((plain_value) @variable (#match? @variable "^--"))
(attribute_selector (plain_value) @string)
(function_name) @function
[(at_keyword) (to) (from) (important)] @keyword
(string_value) @string
(color_value) @number
[(integer_value) (float_value)] @number
(unit) @number
[(comment) (js_comment)] @comment
