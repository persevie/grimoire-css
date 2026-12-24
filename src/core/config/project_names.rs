//! The names that a project gives to areas and clauses.

use std::collections::{BTreeMap, HashSet};

use crate::core::{GrimoireCssError, spell::Spell};

/// The config keys `areas` and `clauses`: a name and the text that a spell gets for it.
///
/// `tablet__gap:8px` with the area `tablet` = `(width>=900px)` is `(width>=900px)__gap:8px` with
/// the class of the written token. `{$dark}color:white` with the clause `dark` =
/// `[data-theme=dark]_&` is `{[data-theme=dark]_&}color:white`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ProjectNames {
    /// Area name to an area: a media query, a media type, an at-rule or a chain of them.
    pub areas: BTreeMap<String, String>,
    /// Clause name to the text of a clause without braces.
    pub clauses: BTreeMap<String, String>,
}

/// A value is checked as a spell without project names, so that it is never expanded again.
static NO_NAMES: ProjectNames = ProjectNames {
    areas: BTreeMap::new(),
    clauses: BTreeMap::new(),
};

impl ProjectNames {
    /// The names of a project without the keys `areas` and `clauses`.
    pub fn none() -> &'static Self {
        &NO_NAMES
    }

    pub fn is_empty(&self) -> bool {
        self.areas.is_empty() && self.clauses.is_empty()
    }

    /// Checks every name and value. The CSS of a value is checked by the builder.
    pub fn check(&self) -> Result<(), GrimoireCssError> {
        for (name, value) in &self.areas {
            Self::check_area(name, value).map_err(|reason| {
                GrimoireCssError::InvalidInput(format!("Config key \"areas.{name}\": {reason}"))
            })?;
        }
        for (name, value) in &self.clauses {
            Self::check_clause(name, value).map_err(|reason| {
                GrimoireCssError::InvalidInput(format!("Config key \"clauses.{name}\": {reason}"))
            })?;
        }
        Ok(())
    }

    /// A spell that has only this area or clause; the builder compiles it to check the CSS.
    pub(crate) fn probes(&self) -> impl Iterator<Item = (String, String)> + '_ {
        let areas = self
            .areas
            .iter()
            .map(|(name, value)| (format!("areas.{name}"), format!("{value}__color:red")));
        let clauses = self
            .clauses
            .iter()
            .map(|(name, value)| (format!("clauses.{name}"), format!("{{{value}}}color:red")));
        areas.chain(clauses)
    }

    fn check_area(name: &str, value: &str) -> Result<(), String> {
        let first_is_valid = name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
        if !first_is_valid
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(
                "an area name has lowercase letters, digits and '-', and starts with a letter or a digit."
                    .into(),
            );
        }
        if Spell::is_media_word(name) {
            return Err(format!(
                "'{name}' is a word of CSS media queries. Use another name."
            ));
        }
        Self::check_value(value, "(width>=900px)")?;
        for part in Spell::area_parts(value) {
            if crate::core::spell::built_in_area_width(part).is_some() {
                return Err(format!(
                    "the value has the area name '{part}'. Write the media query, for example (width>=768px)."
                ));
            }
        }
        match Self::probe(&format!("{value}__color:red")) {
            Ok(Some(spell)) if spell.area() == value => Ok(()),
            Ok(_) => Err(format!(
                "'{value}' is not an area. Write a media query in parentheses, a media type or an at-rule, \
for example (width>=900px)."
            )),
            Err(error) => Err(first_line(&error)),
        }
    }

    fn check_clause(name: &str, value: &str) -> Result<(), String> {
        if !name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase())
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(
                "a clause name has lowercase letters, digits and '-', and starts with a letter."
                    .into(),
            );
        }
        Self::check_value(value, "[data-theme=dark]_&")?;
        if value.contains('$') {
            return Err("the value has '$'. A clause value does not use other names.".into());
        }
        match Self::probe(&format!("{{{value}}}color:red")) {
            Ok(Some(spell)) if spell.clause() == value => Ok(()),
            Ok(_) => Err(format!(
                "'{value}' is not the text of a clause. Write it without braces, for example [data-theme=dark]_&."
            )),
            Err(error) => Err(first_line(&error)),
        }
    }

    fn check_value(value: &str, example: &str) -> Result<(), String> {
        if value.is_empty() {
            return Err(format!("the value is empty. Example: {example}"));
        }
        if value.contains(char::is_whitespace) {
            return Err(format!(
                "the value has a space. Write '_' for a space, as in a spell. Example: {example}"
            ));
        }
        Ok(())
    }

    fn probe(token: &str) -> Result<Option<Spell>, GrimoireCssError> {
        Spell::new(token, &HashSet::new(), &None, (0, token.len()), None)
    }
}

fn first_line(error: &GrimoireCssError) -> String {
    let text = error.to_string();
    let text = text.strip_prefix("Invalid input: ").unwrap_or(&text);
    text.lines().next().unwrap_or_default().to_string()
}
