(atx_heading) @heading
(setext_heading) @heading
(inline) @inject.markdown_inline
(pipe_table_cell) @inject.markdown_inline
(pipe_table_header "|" @punctuation)
(pipe_table_row "|" @punctuation)
(pipe_table_delimiter_row) @punctuation
[
  (list_marker_plus) (list_marker_minus) (list_marker_star) (list_marker_dot) (list_marker_parenthesis)
  (thematic_break) (block_quote_marker) (task_list_marker_checked) (task_list_marker_unchecked)
] @punctuation
(indented_code_block) @string
(fenced_code_block_delimiter) @punctuation
(info_string) @attribute
(fenced_code_block (info_string (language) @inject.name) (code_fence_content) @inject.content)
(html_block) @inject.html
(minus_metadata) @inject.yaml
(plus_metadata) @inject.toml
(link_reference_definition) @link
