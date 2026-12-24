#![cfg(feature = "analyzer")]
use grimoire_css_lib::{IndexedPosition, IndexedSource, Parser, SourceFile};
use std::sync::Arc;

#[test]
fn public_index_keeps_original_ranges_after_the_text_owner_is_released() {
    let source = Arc::new(
        SourceFile::new(
            None,
            "memory:editor".into(),
            "🧙 'color:red'\r\n<div class=\"height:2px ordinary\">".into(),
        )
        .unwrap(),
    );
    let index = IndexedSource::capture(&source, &Parser::new()).unwrap();
    drop(source);
    assert!(index.source().content().is_none());
    let token = index.token_at_utf16(0, 4).unwrap();
    assert_eq!(token.token, "color:red");
    assert_eq!(token.byte_span, (6, 9));
    assert_eq!(
        token.range.start,
        IndexedPosition {
            line: 0,
            byte_column: 6,
            utf16_column: 4
        }
    );
    let groups: Vec<_> = index.groups().collect();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].range().start.line, 1);
    assert_eq!(groups[0].byte_span().1, "height:2px ordinary".len());
    assert_eq!(
        groups[0]
            .tokens()
            .map(|item| item.token)
            .collect::<Vec<_>>(),
        ["height:2px", "ordinary"]
    );
}

#[test]
fn public_index_preserves_wide_original_byte_and_utf16_columns() {
    let prefix = "😀 ".repeat(40_000);
    let source = Arc::new(
        SourceFile::new(
            None,
            "memory:wide-editor".into(),
            format!("{prefix}'color:red'"),
        )
        .unwrap(),
    );
    let index = IndexedSource::capture(&source, &Parser::new()).unwrap();
    drop(source);
    let token = index.token_at_utf16(0, 120_002).unwrap();
    assert_eq!(token.token, "color:red");
    assert_eq!(token.byte_span, (200_001, 9));
    assert_eq!(token.range.start.byte_column, 200_001);
    assert_eq!(token.range.start.utf16_column, 120_001);
    assert_eq!(token.range.end.utf16_column, 120_010);
    assert!(index.token_at_utf16(0, 120_010).is_none());
}
