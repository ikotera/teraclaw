//! GPUI Kit に無い言語の色分けを足す（S4e: MATLAB）。
//!
//! 文法は `tree-sitter-matlab` 1.3.4（MIT。Kit の tree-sitter 0.27 と同じ ABI 15）、色分けの規則は
//! `teraclaw_editor::language::MATLAB_HIGHLIGHTS`（GUI 非依存のクレートに置き、teranote でも使える）。
//! 起動時に 1 回、Kit の言語の登録簿へ足す。

use gpui_kit::component::highlighter::{GrammarConfig, LanguageRegistry};

/// MATLAB を登録する（何度呼んでもよい）。
pub fn register_extra_languages() {
    let language: tree_sitter::Language = tree_sitter_matlab::LANGUAGE.into();
    LanguageRegistry::singleton().register(
        "matlab",
        &GrammarConfig::new(
            "matlab",
            language,
            vec![],
            teraclaw_editor::language::MATLAB_HIGHLIGHTS,
            "",
            "",
        ),
    );
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use tree_sitter::StreamingIterator as _;

    const SAMPLE: &str = r#"% 注記: 総和を求める
function total = add_all(values, scale)
    total = 0;
    for k = 1:numel(values)
        total = total + values(k) * scale;
    end
    if total > 10 && true
        disp("big");
    else
        fprintf('%d\n', total);
    end
    s.name = 'x';
end
"#;

    #[test]
    fn matlab_query_compiles_and_captures_the_main_kinds() {
        let language: tree_sitter::Language = tree_sitter_matlab::LANGUAGE.into();
        let query =
            tree_sitter::Query::new(&language, teraclaw_editor::language::MATLAB_HIGHLIGHTS)
                .unwrap_or_else(|e| panic!("query does not compile: {e}"));
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(SAMPLE, None).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "{}",
            tree.root_node().to_sexp()
        );
        let mut cursor = tree_sitter::QueryCursor::new();
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        let mut caps = cursor.captures(&query, tree.root_node(), SAMPLE.as_bytes());
        while let Some((m, i)) = caps.next() {
            let c = m.captures()[*i];
            let name = query.capture_names()[c.index as usize].to_owned();
            let text = c.node.utf8_text(SAMPLE.as_bytes()).unwrap().to_owned();
            seen.insert((name, text));
        }
        let has = |name: &str, text: &str| seen.contains(&(name.to_owned(), text.to_owned()));
        assert!(has("comment", "% 注記: 総和を求める"), "{seen:?}");
        assert!(has("keyword", "function"), "{seen:?}");
        assert!(has("keyword", "for"), "{seen:?}");
        assert!(has("keyword", "if"), "{seen:?}");
        assert!(has("function", "add_all"), "{seen:?}");
        assert!(has("function.builtin", "numel"), "{seen:?}");
        assert!(has("function.builtin", "disp"), "{seen:?}");
        assert!(has("variable.parameter", "values"), "{seen:?}");
        assert!(has("number", "0"), "{seen:?}");
        assert!(has("string", "\"big\""), "{seen:?}");
        assert!(has("boolean", "true"), "{seen:?}");
        assert!(has("property", "name"), "{seen:?}");
        assert!(has("operator", "+"), "{seen:?}");
    }

    #[test]
    fn matlab_is_registered_with_kit() {
        register_extra_languages();
        let cfg = LanguageRegistry::singleton().language("matlab").unwrap();
        assert!(cfg.has_grammar());
        assert!(cfg.highlights.contains("@keyword"));
        // 拡張子 .m は MATLAB に決まる
        let lang = teraclaw_editor::language_for(std::path::Path::new("solver.m"));
        assert_eq!(lang.id, "matlab");
    }
}
