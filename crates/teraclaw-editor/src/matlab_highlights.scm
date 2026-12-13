; MATLAB の色分けの規則（tree-sitter-matlab 1.3.4 の文法の節の名前に合わせる。S4e）。
;
; 出典: tree-sitter-matlab（https://github.com/acristoffers/tree-sitter-matlab、MIT、
; Copyright (c) Álan Crístoffer e Sousa）の queries/helix/highlights.scm を元に、捕まえる名前を
; GPUI Kit・Zed のテーマの構文のキー（keyword・function・string・comment・number・constant・
; property・type・operator・punctuation.*）に置き換えた。Kit に無いキー（function.builtin・
; variable.parameter）は Kit が親のキー（function・variable）の色で塗る。
; 同じ節に複数の規則が当たるときは先の規則が勝つので、狭い規則を先に書く。

; 注記
[ (comment) (line_continuation) ] @comment

; 文字列
(escape_sequence) @string.escape
(formatting_sequence) @string.escape
(string) @string

; 数
(number) @number

; 真偽値と組み込みの関数（名前で見分ける）
((identifier) @boolean
  (#any-of? @boolean "true" "false"))
((function_call name: (identifier) @function.builtin)
  (#any-of? @function.builtin
    "disp" "fprintf" "sprintf" "error" "warning" "zeros" "ones" "eye" "rand" "randn"
    "size" "numel" "length" "isempty" "max" "min" "sum" "mean" "abs" "sqrt" "exp" "log"
    "plot" "figure" "hold" "xlabel" "ylabel" "title" "legend" "num2str" "str2double"
    "strcat" "strsplit" "cellfun" "arrayfun" "isfield" "struct" "cell" "fieldnames"))

; キーワード
(function_definition [ "function" "end" "endfunction" ] @keyword)
(class_definition "classdef" @keyword)
(if_statement [ "if" "end" ] @keyword)
(elseif_clause "elseif" @keyword)
(else_clause "else" @keyword)
(switch_statement [ "switch" "end" ] @keyword)
(case_clause "case" @keyword)
(otherwise_clause "otherwise" @keyword)
(for_statement [ "for" "parfor" "end" ] @keyword)
(while_statement [ "while" "end" ] @keyword)
(try_statement [ "try" "end" ] @keyword)
(catch_clause "catch" @keyword)
(break_statement) @keyword
(continue_statement) @keyword
(return_statement) @keyword
[
  "arguments"
  "enumeration"
  "events"
  "global"
  "methods"
  "persistent"
  "properties"
] @keyword
(end_keyword) @keyword

; 関数
(function_definition name: (identifier) @function)
(function_signature name: (identifier) @function)
(function_call name: (identifier) @function)
(handle_operator (identifier) @function)
(validation_functions (identifier) @function)
(command (command_name) @function)
(command_argument) @string

; 引数
(function_arguments (identifier) @variable.parameter)

; 型・定数・項目
(class_definition name: (identifier) @type)
(superclass "." (identifier) @property)
(property_name "." (identifier) @property)
(property name: (identifier) @property)
(field_expression field: (identifier) @property)
(events (identifier) @constant)
(attribute (identifier) @constant)
(enum . (identifier) @constant)
"~" @constant

; 演算子
[
  "+" ".+" "-" ".*" "*" "/" "./" "\\" ".\\" "^" ".^" "'" ".'"
  "|" "&" "?" "@" "<" "<=" ">" ">=" "==" "~=" "=" "&&" "||" ":"
] @operator

; 区切り
[ ";" "," "." ] @punctuation.delimiter
[ "(" ")" "[" "]" "{" "}" ] @punctuation.bracket
