(identifier) @variable
(object_reference name: (identifier) @type)
(field name: (identifier) @property)
(column_definition name: (identifier) @property)
(invocation (object_reference name: (identifier) @function))
(literal) @string
((literal) @number (#match? @number "^[-+]?[0-9.]"))
[(keyword_true) (keyword_false) (keyword_null)] @constant
[
  (keyword_int) (keyword_bigint) (keyword_smallint) (keyword_tinyint) (keyword_serial) (keyword_bigserial)
  (keyword_boolean) (keyword_decimal) (keyword_numeric) (keyword_real) (keyword_float) (keyword_double)
  (keyword_char) (keyword_varchar) (keyword_text) (keyword_date) (keyword_time) (keyword_timestamp)
  (keyword_timestamptz) (keyword_uuid) (keyword_json) (keyword_jsonb) (keyword_bytea) (keyword_interval)
] @type
(parameter) @variable
[(comment) (marginalia)] @comment
