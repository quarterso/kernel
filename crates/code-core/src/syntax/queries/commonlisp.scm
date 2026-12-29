(list_lit . (sym_lit) @function)
(defun_header keyword: (defun_keyword) @keyword)
(defun_header function_name: (_) @function)
(kwd_lit) @constant
(str_lit) @string
(char_lit) @string
(num_lit) @number
(nil_lit) @constant
(package_lit package: (_) @type)
((sym_lit) @keyword (#match? @keyword "^(let|let\\*|if|when|unless|cond|case|progn|setf|setq|lambda|loop|dolist|dotimes|return|and|or|not|defvar|defparameter|defconstant|defclass|defstruct|defpackage|in-package|flet|labels|block|handler-case|unwind-protect|quote)$"))
[(comment) (block_comment)] @comment
