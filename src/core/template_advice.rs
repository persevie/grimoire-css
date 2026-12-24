//! Warnings for a spell that a template language reads before the browser does.
//!
//! The advice reads the extension of the file and the text around the token. It does not
//! change which tokens are spells.

use std::path::Path;

pub(crate) const SVELTE_LITERAL_CLAUSE: &str = "svelte_literal_clause";
pub(crate) const TEMPLATE_COMMENT_CLAUSE: &str = "template_comment_clause";

/// How far back the start of an attribute value is looked for.
const ATTRIBUTE_WINDOW: usize = 4096;

/// The template language of a file by its extension. A `.html` file has none: the engine
/// that renders it is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TemplateKind {
    Svelte,
    /// Jinja2, Nunjucks, Twig: `{#` starts a comment.
    Jinja,
}

impl TemplateKind {
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "svelte" => Some(Self::Svelte),
            "jinja" | "jinja2" | "j2" | "njk" | "twig" => Some(Self::Jinja),
            _ => None,
        }
    }
}

/// The code and the message for the token at `offset` of `text`, or `None`.
pub(crate) fn template_advice(
    kind: TemplateKind,
    text: &str,
    offset: usize,
    token: &str,
) -> Option<(&'static str, String)> {
    match kind {
        TemplateKind::Svelte if token.contains('{') && in_literal_class(text, offset) => Some((
            SVELTE_LITERAL_CLAUSE,
            format!(
                "Svelte reads '{{' in class=\"…\" as code, so '{token}' does not reach the page. Write the value as a string: class={{\"{token}\"}}."
            ),
        )),
        TemplateKind::Jinja if token.starts_with("{#") && !in_raw_block(text, offset) => Some((
            TEMPLATE_COMMENT_CLAUSE,
            format!(
                "'{{#' starts a comment in this template language, so '{token}' does not reach the page. Put the spell in {{% raw %}} … {{% endraw %}} with spaces around it, or start the clause with another selector, for example {{:is(#id)…}}."
            ),
        )),
        _ => None,
    }
}

/// Whether the token at `offset` is in the value of a literal `class="…"` attribute: the
/// nearest quote before the token follows `class=`. In `class={"…"}` and `class={['…']}`
/// the quote follows `{`, `[` or `,`.
fn in_literal_class(text: &str, offset: usize) -> bool {
    let Some(before) = text.get(..offset) else {
        return false;
    };
    let mut start = before.len().saturating_sub(ATTRIBUTE_WINDOW);
    while !before.is_char_boundary(start) {
        start += 1;
    }
    let window = &before[start..];
    let Some(quote) = window.rfind(['"', '\'', '`']) else {
        return false;
    };
    // A tag end between the quote and the token: the token is text, not an attribute value.
    if window[quote..].contains(['<', '>']) {
        return false;
    }
    let name = window[..quote].trim_end();
    let Some(name) = name.strip_suffix('=') else {
        return false;
    };
    let name = name.trim_end();
    name.ends_with("class")
        && !name[..name.len() - "class".len()]
            .ends_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
}

/// Whether `offset` is after a `{% raw %}` that no `{% endraw %}` closes.
fn in_raw_block(text: &str, offset: usize) -> bool {
    let Some(before) = text.get(..offset) else {
        return false;
    };
    match (before.rfind("raw"), before.rfind("endraw")) {
        (Some(raw), Some(end)) => raw != end + 3,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advice(file: &str, text: &str, token: &str) -> Option<&'static str> {
        let kind = TemplateKind::of(Path::new(file))?;
        let offset = text.find(token).expect("the token is in the text");
        template_advice(kind, text, offset, token).map(|(code, _)| code)
    }

    #[test]
    fn a_clause_in_a_literal_class_of_a_svelte_file_gives_the_advice() {
        let token = "{:hover}color:red";
        for text in [
            "<a class=\"{:hover}color:red\">x</a>",
            "<a class='{:hover}color:red'>x</a>",
            "<a class=\"display:flex gap:8px\n   {:hover}color:red\">x</a>",
            "<a id=\"x\" class = \"{:hover}color:red\">x</a>",
        ] {
            assert_eq!(
                advice("App.svelte", text, token),
                Some(SVELTE_LITERAL_CLAUSE),
                "{text}"
            );
        }
        for text in [
            "<a class={\"{:hover}color:red\"}>x</a>",
            "<a class={['display:flex', '{:hover}color:red']}>x</a>",
            "<a class={on && '{:hover}color:red'}>x</a>",
            "<a class={`{:hover}color:red`}>x</a>",
            "<script>const c = \"{:hover}color:red\";</script>",
            "<a data-class=\"{:hover}color:red\">x</a>",
            "<p class=\"a\">text {:hover}color:red</p>",
        ] {
            assert_eq!(advice("App.svelte", text, token), None, "{text}");
        }
        assert_eq!(
            advice("App.svelte", "<a class=\"color:red\">x</a>", "color:red"),
            None
        );
        assert_eq!(
            advice("page.html", "<a class=\"{:hover}color:red\">x</a>", token),
            None
        );
        assert_eq!(
            advice("App.vue", "<a class=\"{:hover}color:red\">x</a>", token),
            None
        );
    }

    #[test]
    fn a_clause_that_starts_with_a_hash_in_a_jinja_file_gives_the_advice() {
        let token = "{#more:checked~&}display:block";
        let text = "<p class=\"{#more:checked~&}display:block\">x</p>";
        for file in ["a.jinja", "a.jinja2", "a.j2", "a.njk", "a.twig", "A.NJK"] {
            assert_eq!(
                advice(file, text, token),
                Some(TEMPLATE_COMMENT_CLAUSE),
                "{file}"
            );
        }
        for file in ["a.html", "a.liquid", "a.hbs"] {
            assert_eq!(advice(file, text, token), None, "{file}");
        }
        for text in [
            "{% raw %}<p class=\"{#more:checked~&}display:block\">x</p>{% endraw %}",
            "{%- raw -%}<p class=\"{#more:checked~&}display:block\">x</p>",
        ] {
            assert_eq!(advice("a.njk", text, token), None, "{text}");
        }
        assert_eq!(
            advice(
                "a.njk",
                "{% raw %}a{% endraw %}<p class=\"{#more:checked~&}display:block\">x</p>",
                token
            ),
            Some(TEMPLATE_COMMENT_CLAUSE)
        );
        assert_eq!(
            advice(
                "a.njk",
                "<p class=\"{:is(#more):checked~&}display:block\">",
                "{:is(#more):checked~&}display:block"
            ),
            None
        );
    }
}
