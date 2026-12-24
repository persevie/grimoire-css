//! Reject detached selectors so the following spells cannot apply unconditionally.
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn build(classes: &str) -> (bool, String, Option<String>) {
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("index.html"),
        format!(
            "<link rel=\"stylesheet\" href=\"dist/base.css\"><link rel=\"stylesheet\" href=\"dist/styles.css\">\n<p class=\"{classes}\"></p>\n"
        ),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .arg("build")
        .output()
        .unwrap();
    let css = fs::read_to_string(Path::new(root.path()).join("dist/styles.css")).ok();
    (
        output.status.success(),
        String::from_utf8(output.stdout).unwrap(),
        css,
    )
}

#[test]
fn a_selector_written_as_a_class_stops_the_build_with_the_fix() {
    for token in [
        "#billing-monthly:checked_+_&",
        "[data-theme=dark]_&",
        "#yearly:checked_~_.plans",
    ] {
        let (ok, out, _) = build(&format!("label {token} color:red"));
        assert!(!ok, "{token} was accepted: {out}");
        assert!(
            out.contains(&format!(
                "'{token}' is not a spell. Grimoire has no selector classes"
            )),
            "{out}"
        );
        assert!(out.contains("index.html:2:"), "{out}");
        assert!(out.contains("write & for it"), "{out}");
        assert!(
            out.contains("{#a:checked_+_&}background-color:white"),
            "{out}"
        );
    }
}

#[test]
fn a_css_rule_in_a_class_explains_how_to_split_its_properties() {
    let invalid =
        "@media_(width<40rem)__.switch:checked_+_label_+_.panel{display:block;color:black}";
    let (ok, out, _) = build(invalid);
    assert!(!ok, "{out}");
    assert!(out.contains("join them with ';' in one spell"), "{out}");
    let (ok, out, css) = build(
        "(width<40rem)__{.switch:checked_+_label_+_&}display:block (width<40rem)__{.switch:checked_+_label_+_&}color:black",
    );
    assert!(ok, "{out}");
    let css = css.unwrap();
    assert_eq!(
        css.matches(".switch:checked + label + ").count(),
        2,
        "{css}"
    );
    assert!(css.contains("display:block;"), "{css}");
    assert!(css.contains("color:black;"), "{css}");
}

#[test]
fn other_classes_and_code_still_build() {
    // Tailwind arbitrary variants keep '&' in [...]; `a&&b` is code; a clause without a property is an
    // ordinary class.
    let (ok, out, css) = build(
        "[&_p]:mt-2 [&>svg]:size-4 hover:bg-red-500 a&&b x_y {:hover_>_div} {:has(#yearly:checked)_.price}display:block",
    );
    assert!(ok, "{out}");
    assert!(!out.contains("warning:"), "{out}");
    assert!(
        css.unwrap()
            .contains(":has(#yearly:checked) .price{display:block;}")
    );
}

#[test]
fn a_spell_in_a_form_of_another_tool_gets_a_warning_and_the_fix_builds() {
    // The build ignored these spells without a message, so the sticky
    // column, the arrow and the FAQ icon had no styles.
    for (token, fixed, css) in [
        (
            "[&:first-child]left:0",
            Some("{:first-child}left:0"),
            ":first-child{left:0;}",
        ),
        (
            "[&::-webkit-details-marker]display:none",
            Some("{::-webkit-details-marker}display:none"),
            "::-webkit-details-marker{display:none;}",
        ),
        (
            "{_a}(width<768px)__height:48px",
            Some("(width<768px)__{_a}height:48px"),
            " a{height:48px;}",
        ),
        ("card_{:hover_&}translate:4px", None, ""),
        ("faq-item_{[open]_&}rotate:45deg", None, ""),
    ] {
        let (ok, out, _) = build(&format!("x {token}"));
        assert!(ok, "{token}: {out}");
        assert!(out.contains("warning: "), "{token}: {out}");
        assert!(out.contains("the build ignores"), "{token}: {out}");
        if let Some(fixed) = fixed {
            assert!(out.contains(&format!("Write {fixed}.")), "{out}");
            let (ok, out, built) = build(fixed);
            assert!(ok, "{fixed}: {out}");
            assert!(built.unwrap().contains(css), "{fixed}");
        }
    }
}

#[test]
fn an_error_names_the_part_of_the_spell_and_the_fix_builds() {
    // These errors said "make sure that the value is valid CSS".
    for (token, message, fixed, css) in [
        (
            "(width>=768px)(width<1024px)__gap:1px",
            "has two media queries without 'and'",
            "(width>=768px)_and_(width<1024px)__gap:1px",
            "@media (width>=768px) and (width<1024px)",
        ),
        (
            "{:hover_._arrow}translate:4px",
            "has '._'. '_' is a space",
            "{:hover_.arrow}translate:4px",
            ":hover .arrow{translate:4px;}",
        ),
    ] {
        let (ok, out, _) = build(token);
        assert!(!ok, "{token} was accepted: {out}");
        assert!(out.contains(message), "{out}");
        assert!(out.contains(&format!("Correct: {fixed}")), "{out}");
        assert!(out.contains("index.html:2:"), "{out}");
        assert!(!out.contains("Make sure that the value"), "{out}");
        let (ok, out, built) = build(fixed);
        assert!(ok, "{fixed}: {out}");
        assert!(built.unwrap().contains(css), "{fixed}");
    }
    // A '.' and '_' in a quoted attribute value are text.
    let (ok, out, _) = build("{[href='a._b']}color:red");
    assert!(ok, "{out}");
}

#[test]
fn escaped_media_comparisons_point_to_the_literal_operator() {
    for (token, fixed, media) in [
        (
            "(width&gt;=48rem)__{:hover}color:navy",
            "(width>=48rem)__{:hover}color:navy",
            "@media (width>=48rem)",
        ),
        (
            "(24rem&lt;=width&lt;64rem)__content:'&gt;'",
            "(24rem<=width<64rem)__content:'&gt;'",
            "@media (24rem<=width<64rem)",
        ),
        (
            "screen__(height_&lt;_40rem)__color:navy",
            "screen__(height_<_40rem)__color:navy",
            "@media (height < 40rem)",
        ),
    ] {
        let (ok, out, css) = build(token);
        assert!(!ok && css.is_none(), "{token}: {out}");
        assert!(out.contains("grimoire_css::compile_error"), "{out}");
        assert!(out.contains("index.html:2:"), "{out}");
        assert!(out.contains("literal comparison operators"), "{out}");
        assert!(out.contains(&format!("Correct: {fixed}")), "{out}");
        assert!(!out.contains("Make sure that the value"), "{out}");
        let (ok, out, css) = build(fixed);
        assert!(ok, "{fixed}: {out}");
        assert!(css.unwrap().contains(media), "{fixed}: {out}");
    }

    let (ok, out, _) = build("(width=>48rem)__content:'&gt;'");
    assert!(!ok, "{out}");
    assert!(
        out.contains("The media area '(width=>48rem)' is invalid."),
        "{out}"
    );
    assert!(!out.contains("Correct:"), "{out}");
}

#[test]
fn compile_errors_identify_invalid_media_conditions() {
    for (area, token, fixed, query) in [
        (
            "(width>=30rem)_(width<60rem)",
            "(width>=30rem)_(width<60rem)__gap:8px",
            "(30rem<=width<60rem)__gap:8px",
            "@media (30rem<=width<60rem)",
        ),
        (
            "(width>=30rem_and_width<60rem)",
            "screen__(width>=30rem_and_width<60rem)__{:hover}gap:8px",
            "screen__(30rem<=width<60rem)__{:hover}gap:8px",
            "@media (30rem<=width<60rem)",
        ),
        (
            "@media_(width>=30rem)_(orientation:landscape)",
            "@media_(width>=30rem)_(orientation:landscape)__opacity:0.7",
            "@media_(width>=30rem)_and_(orientation:landscape)__opacity:0.7",
            "@media (width>=30rem) and (orientation:landscape)",
        ),
    ] {
        let (ok, out, css) = build(token);
        assert!(!ok && css.is_none(), "{token}: {out}");
        assert!(out.contains("grimoire_css::compile_error"), "{out}");
        assert!(out.contains("index.html:2:"), "{out}");
        assert!(
            out.contains(&format!("The media area '{area}' is invalid.")),
            "{out}"
        );
        assert!(
            out.contains("(width>=30rem)_and_(orientation:landscape)__gap:8px"),
            "{out}"
        );
        assert!(out.contains("(30rem<=width<60rem)__gap:8px"), "{out}");
        assert!(!out.contains("Make sure that the value"), "{out}");
        assert!(!out.contains("Correct:"), "{out}");
        let (ok, out, css) = build(fixed);
        assert!(ok, "{fixed}: {out}");
        let css = css.unwrap();
        assert!(css.contains(query), "{fixed}: {css}");
        if fixed.starts_with("screen__") {
            assert!(css.contains("@media screen"), "{css}");
            assert!(css.contains(":hover{gap:8px"), "{css}");
        }
    }
}

#[test]
fn valid_media_areas_do_not_hide_other_compile_errors() {
    for token in [
        // Not `width:1px;:blue`: a ';' separates declarations and has its own error.
        "(width>=30rem)__width:1px!x",
        "md__{[#permission:checked_+_&][data-mode=on]}color:red",
        "@supports_(display:grid)_(color:red)__opacity:0.7",
    ] {
        let (ok, out, css) = build(token);
        assert!(!ok && css.is_none(), "{token}: {out}");
        assert!(out.contains("Make sure that the value"), "{out}");
        assert!(!out.contains("The media area"), "{out}");
    }
}

#[test]
fn an_unnamed_at_rule_reports_the_area_without_inventing_a_condition() {
    let (ok, out, css) = build("@()__padding:1rem");
    assert!(!ok && css.is_none(), "{out}");
    assert!(out.contains("starts an at-rule without a name"), "{out}");
    assert!(!out.contains("Correct:"), "{out}");

    let (ok, out, css) = build("@media_(orientation:landscape)__padding:1rem");
    assert!(ok, "{out}");
    assert!(css.unwrap().contains("@media (orientation:landscape)"));
}

#[test]
fn a_bracketed_selector_clause_suggests_removing_only_the_outer_pair() {
    for (token, fixed, selector) in [
        (
            "{[#permission:checked_+_&]}color:red",
            "{#permission:checked_+_&}color:red",
            "#permission:checked + ",
        ),
        (
            "md__{[#permission[data-mode='a]b']:checked_~_&]}content:'[notes]'",
            "md__{#permission[data-mode='a]b']:checked_~_&}content:'[notes]'",
            "#permission[data-mode='a]b']:checked ~ ",
        ),
        (
            "{[form:has(#ack:checked)_&]}color:red",
            "{form:has(#ack:checked)_&}color:red",
            "form:has(#ack:checked) ",
        ),
        (
            "md__{[section:HAS(input[data-mode='a]b']:checked)_&]}content:'[notes]'",
            "md__{section:HAS(input[data-mode='a]b']:checked)_&}content:'[notes]'",
            "section:HAS(input[data-mode='a]b']:checked) ",
        ),
    ] {
        let (ok, out, css) = build(token);
        assert!(!ok && css.is_none(), "{token}: {out}");
        assert!(out.contains("grimoire_css::compile_error"), "{out}");
        assert!(out.contains("index.html:2:"), "{out}");
        assert!(out.contains("Remove the outer square brackets"), "{out}");
        assert!(out.contains(&format!("Correct: {fixed}")), "{out}");
        assert!(!out.contains("Make sure that the value"), "{out}");
        let (ok, out, css) = build(fixed);
        assert!(ok, "{fixed}: {out}");
        let css = css.unwrap();
        assert!(css.contains(selector), "{css}");
        if fixed.starts_with("md__") {
            assert!(css.contains("@media (min-width: 768px)"), "{css}");
            assert!(css.contains("content:'[notes]'"), "{css}");
        }
    }
}

#[test]
fn a_bare_pseudo_class_repair_explains_where_the_condition_matches() {
    for (token, fixed, selector) in [
        ("{open}color:navy", "{:open}color:navy", ":open{color:navy;"),
        (
            "md__{hover,:focus}color:navy",
            "md__{:hover,:focus}color:navy",
            ":focus{color:navy;",
        ),
    ] {
        let (ok, out, css) = build(token);
        assert!(!ok && css.is_none(), "{token}: {out}");
        assert!(out.contains("grimoire_css::invalid_spell_format"), "{out}");
        assert!(out.contains("index.html:2:"), "{out}");
        assert!(out.contains("to test the element with the spell"), "{out}");
        assert!(out.contains(&format!("Correct: {fixed}")), "{out}");
        assert!(out.contains("For a condition on an ancestor"), "{out}");
        assert!(out.contains("{details[open]_&}color:navy"), "{out}");
        let (ok, out, css) = build(fixed);
        assert!(ok, "{fixed}: {out}");
        let css = css.unwrap();
        assert!(css.contains(selector), "{fixed}: {css}");
        if fixed.starts_with("md__") {
            assert!(css.contains("@media (min-width: 768px)"), "{css}");
            assert!(css.contains(":hover,"), "{css}");
        }
    }

    let (ok, out, css) = build("{details[open]_&}color:navy");
    assert!(ok, "{out}");
    assert!(css.unwrap().contains("details[open] ."), "{out}");

    let (ok, out, css) = build("{span}color:navy");
    assert!(!ok && css.is_none(), "{out}");
    assert!(
        out.contains("For a descendant, start it with '_'."),
        "{out}"
    );
    assert!(!out.contains("For a condition on an ancestor"), "{out}");
}

#[test]
fn other_attribute_clauses_and_value_errors_keep_their_behavior() {
    for token in [
        "{[id=permission]:checked_+_&}color:red",
        "{[data-mode='[#permission_&]']_&}content:'[#other_&]'",
        "{[lang|=en][data-filter='form:has(#ack:checked)']_&}color:red",
    ] {
        let (ok, out, css) = build(token);
        assert!(ok && css.is_some(), "{token}: {out}");
        assert!(!out.contains("Remove the outer square brackets"), "{out}");
    }
    for (token, expected) in [
        (
            "{[#permission:checked_+_&][data-mode=on]}color:red",
            "Make sure that the value",
        ),
        (
            "{[id=permission]:checked_+_&}color:rgb(1_2_3",
            "Invalid spell value",
        ),
    ] {
        let (ok, out, css) = build(token);
        assert!(!ok && css.is_none(), "{token}: {out}");
        assert!(out.contains(expected), "{out}");
        assert!(!out.contains("Correct:"), "{out}");
    }
}

#[test]
fn a_class_attribute_without_a_closing_quote_is_named() {
    // Report the unclosed class attribute instead of treating the next attribute as a spell.
    for (classes, name) in [
        ("opacity:0 md__display:none type=\"checkbox", "type"),
        ("display:flex data-testid=\"nav", "data-testid"),
    ] {
        let (ok, out, _) = build(classes);
        assert!(!ok, "{classes} was accepted: {out}");
        assert!(
            out.contains(&format!(
                "'{name}=' is an HTML attribute, not a spell. The class attribute before it has no closing quote."
            )),
            "{out}"
        );
        assert!(out.contains(&format!("{name}=\"…\"")), "{out}");
    }
    // A similar name is a plain class with a warning.
    let (ok, out, _) = build("colr:red");
    assert!(ok, "{out}");
    assert!(out.contains("Did you mean color:red?"), "{out}");
}

#[test]
fn a_fix_keeps_the_meaning_of_the_spell_and_builds() {
    // The first hint for `{_a}md__…` was `class="md_ color:red"`: it built, without
    // the focus and the area.
    for (token, fixed, css) in [
        (
            "{_a}md__color:red",
            "md__{_a}color:red",
            "@media (min-width: 768px){.md\\_\\_\\{\\_a\\}color\\:red a{color:red;}}",
        ),
        (
            "[&[data-x=y]]color:red",
            "{[data-x=y]}color:red",
            "[data-x=y]{color:red;}",
        ),
        (
            "[&:has(a[b])]color:red",
            "{:has(a[b])}color:red",
            ":has(a[b]){color:red;}",
        ),
    ] {
        let (ok, out, _) = build(&format!("x {token}"));
        assert!(ok, "{token}: {out}");
        assert!(out.contains(&format!("Write {fixed}.")), "{token}: {out}");
        let (ok, out, built) = build(&format!("x {fixed}"));
        assert!(ok, "{fixed} does not build: {out}");
        assert!(built.unwrap().contains(css), "{fixed}: {out}");
    }
    // One fix exists, so the build stops.
    let (ok, out, _) = build("x hover:md__color:red");
    assert!(!ok, "{out}");
    assert!(out.contains("Correct: md__{:hover}color:red"), "{out}");
}

#[test]
fn a_comma_inside_a_clause_does_not_separate_its_parts() {
    for (token, css) in [
        ("{:is(a,b)}color:red", ":is(a,b){color:red;}"),
        (
            "{:hover:not(.a,.b)}color:red",
            ":hover:not(.a,.b){color:red;}",
        ),
        ("{:not([x='a,b'])}color:red", ":not([x='a,b']){color:red;}"),
    ] {
        let (ok, out, built) = build(token);
        assert!(ok, "{token}: {out}");
        assert!(built.unwrap().contains(css), "{token}: {out}");
    }
}

#[test]
fn a_class_with_a_joined_spell_still_gets_the_join_message() {
    let (ok, out, _) = build("my_color:red");
    assert!(!ok);
    assert!(out.contains("Correct: class=\"my color:red\""), "{out}");
}
