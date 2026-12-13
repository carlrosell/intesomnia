(comment) @comment
(description (string_value) @comment.doc)
(string_value) @string
(int_value) @number
(float_value) @number
(boolean_value) @boolean
(null_value) @constant
(enum_value) @enum

(variable) @variable.special

(operation_definition (name) @function)
(fragment_definition (fragment_name) @function)
(fragment_spread (fragment_name) @function)

(field (alias (name) @label))
(field (name) @property)
(field_definition (name) @property)
(input_value_definition (name) @variable)
(argument (name) @attribute)
(object_field (name) @property)

(named_type (name) @type)
(object_type_definition (name) @type)
(interface_type_definition (name) @type)
(input_object_type_definition (name) @type)
(enum_type_definition (name) @type)
(scalar_type_definition (name) @type)
(union_type_definition (name) @type)

(directive (name) @attribute)
(directive_definition (name) @attribute)

[
  "query"
  "mutation"
  "subscription"
  "fragment"
  "on"
  "type"
  "interface"
  "union"
  "enum"
  "input"
  "scalar"
  "schema"
  "extend"
  "implements"
  "directive"
  "repeatable"
] @keyword

["(" ")" "[" "]" "{" "}"] @punctuation.bracket
[":" "=" "|" "&" "!" "..." "@"] @punctuation.delimiter
