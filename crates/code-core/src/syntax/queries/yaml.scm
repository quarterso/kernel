[(double_quote_scalar) (single_quote_scalar) (block_scalar) (string_scalar)] @string
[(integer_scalar) (float_scalar)] @number
[(boolean_scalar) (null_scalar)] @constant
(block_mapping_pair key: (flow_node) @property)
(block_mapping_pair key: (flow_node (plain_scalar (_) @property)))
(flow_pair key: (flow_node) @property)
(flow_pair key: (flow_node (plain_scalar (_) @property)))
(escape_sequence) @escape
[(anchor) (alias)] @variable
(tag) @type
[(yaml_directive) (tag_directive) (reserved_directive)] @preprocessor
["-" "?" "---" "..."] @punctuation
(comment) @comment
