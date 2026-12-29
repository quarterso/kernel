(code_span) @string
[(emphasis_delimiter) (code_span_delimiter)] @punctuation
[(link_destination) (uri_autolink) (email_autolink)] @link
[(link_text) (link_label) (image_description)] @link
(link_title) @string
(inline_link ["[" "]" "(" ")"] @punctuation)
(image ["!" "[" "]" "(" ")"] @punctuation)
[(backslash_escape) (hard_line_break) (entity_reference) (numeric_character_reference)] @escape
(html_tag) @tag
(latex_block) @string
