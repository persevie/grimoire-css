//! Configure how builds report color and length literals in spells.

use serde::{Deserialize, Serialize};

use crate::core::{GrimoireCssError, component::full_property_names};

/// What a literal color or length in a spell does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TokenLevel {
    /// The mode is off: no check. The default.
    #[default]
    Off,
    /// A warning in `build` and `lint`.
    Warn,
    /// The build stops; `lint` reports an error.
    Error,
}

impl TokenLevel {
    fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

/// The token mode of a project.
///
/// A color literal is checked in every property. A length literal is checked in the spacing,
/// font-size and radius properties and in the properties of `also`. A property of `except`
/// is not checked. A name that ends with `*` is a prefix.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TokenPolicy {
    pub level: TokenLevel,
    /// More properties whose lengths are checked.
    pub also: Vec<String>,
    /// Properties that are not checked.
    pub except: Vec<String>,
}

/// The JSON form: `"warn"` or `{"level": "error", "also": [...], "except": [...]}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TokenPolicyJSON {
    Level(String),
    Detail(TokenPolicyDetailJSON),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenPolicyDetailJSON {
    pub level: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except: Vec<String>,
}

impl TokenPolicy {
    pub fn is_off(&self) -> bool {
        self.level == TokenLevel::Off
    }

    /// Reads and checks the config value.
    pub fn from_json(json: Option<TokenPolicyJSON>) -> Result<Self, GrimoireCssError> {
        let (level, also, except) = match json {
            None => return Ok(Self::default()),
            Some(TokenPolicyJSON::Level(level)) => (level, Vec::new(), Vec::new()),
            Some(TokenPolicyJSON::Detail(detail)) => (detail.level, detail.also, detail.except),
        };
        let policy = Self {
            level: match level.as_str() {
                "off" => TokenLevel::Off,
                "warn" => TokenLevel::Warn,
                "error" => TokenLevel::Error,
                other => {
                    return Err(GrimoireCssError::InvalidInput(format!(
                        "Config key \"tokens\": '{other}' is not a level. Use \"off\", \"warn\" or \"error\"."
                    )));
                }
            },
            also,
            except,
        };
        policy.check()?;
        Ok(policy)
    }

    /// Checks the property names of `also` and `except`. A policy that is built in
    /// code is checked by the builder with the same rule.
    pub fn check(&self) -> Result<(), GrimoireCssError> {
        for (key, names) in [("also", &self.also), ("except", &self.except)] {
            for name in names {
                let known = match name.strip_suffix('*') {
                    Some(prefix) => {
                        !prefix.is_empty()
                            && full_property_names().any(|property| property.starts_with(prefix))
                    }
                    None => full_property_names().any(|property| property == name),
                };
                if !known {
                    return Err(GrimoireCssError::InvalidInput(format!(
                        "Config key \"tokens.{key}\": '{name}' is not a CSS property that the engine lists. Write a full property name, or a name start with '*' at the end."
                    )));
                }
            }
        }
        Ok(())
    }

    /// The JSON value for a saved config; `None` when the mode is off without lists.
    pub fn to_json(&self) -> Option<TokenPolicyJSON> {
        if self.also.is_empty() && self.except.is_empty() {
            return (!self.is_off()).then(|| TokenPolicyJSON::Level(self.level.name().into()));
        }
        Some(TokenPolicyJSON::Detail(TokenPolicyDetailJSON {
            level: self.level.name().into(),
            also: self.also.clone(),
            except: self.except.clone(),
        }))
    }

    /// Whether `property` is in a list of names and name starts.
    pub(crate) fn lists(names: &[String], property: &str) -> bool {
        names.iter().any(|name| match name.strip_suffix('*') {
            Some(prefix) => property.starts_with(prefix),
            None => name == property,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<TokenPolicy, String> {
        let json: Option<TokenPolicyJSON> =
            serde_json::from_str(json).map_err(|error| error.to_string())?;
        TokenPolicy::from_json(json).map_err(|error| error.to_string())
    }

    #[test]
    fn both_forms_load_and_the_default_is_off() {
        assert!(parse("null").unwrap().is_off());
        assert!(parse("\"off\"").unwrap().is_off());
        assert_eq!(parse("\"warn\"").unwrap().level, TokenLevel::Warn);
        let policy =
            parse(r#"{"level":"error","also":["width","inset*"],"except":["font-size"]}"#).unwrap();
        assert_eq!(policy.level, TokenLevel::Error);
        assert_eq!(policy.also, ["width", "inset*"]);
        assert_eq!(policy.except, ["font-size"]);
    }

    #[test]
    fn a_wrong_level_property_or_key_is_an_error() {
        assert!(
            parse("\"strict\"")
                .unwrap_err()
                .contains("'strict' is not a level")
        );
        let error = parse(r#"{"level":"warn","also":["widht"]}"#).unwrap_err();
        assert!(error.contains("\"tokens.also\": 'widht'"), "{error}");
        let error = parse(r#"{"level":"warn","except":["zz*"]}"#).unwrap_err();
        assert!(error.contains("\"tokens.except\": 'zz*'"), "{error}");
        assert!(parse(r#"{"level":"warn","only":["width"]}"#).is_err());
        assert!(parse(r#"{"also":["width"]}"#).is_err());
    }

    #[test]
    fn a_policy_saves_in_the_short_form_when_it_has_no_lists() {
        let text = |policy: &TokenPolicy| serde_json::to_string(&policy.to_json()).unwrap();
        assert_eq!(text(&TokenPolicy::default()), "null");
        assert_eq!(text(&parse("\"warn\"").unwrap()), "\"warn\"");
        assert_eq!(
            text(&parse(r#"{"level":"error","except":["font-size"]}"#).unwrap()),
            r#"{"level":"error","except":["font-size"]}"#
        );
    }
}
