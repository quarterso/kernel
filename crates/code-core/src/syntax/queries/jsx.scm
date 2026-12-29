(jsx_opening_element name: (_) @tag)
(jsx_closing_element name: (_) @tag)
(jsx_self_closing_element name: (_) @tag)
(jsx_opening_element ["<" ">"] @punctuation)
(jsx_closing_element ["</" ">"] @punctuation)
(jsx_self_closing_element ["<" "/>"] @punctuation)
(jsx_attribute (property_identifier) @attribute)
(jsx_attribute (jsx_namespace_name) @attribute)
(jsx_text) @plain
(html_character_reference) @escape
