//! Schema-scoped count admission before JSON definition collections grow.
use crate::core::{GrimoireCssError, input_limits::exceeded};
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::fmt;

#[derive(Default)]
pub(super) struct DefinitionCounts {
    definitions: usize,
    spells: usize,
    fault: Option<(&'static str, usize)>,
}

#[derive(Clone, Copy)]
enum Kind {
    Config,
    Scrolls,
    Scroll,
    Overloads,
    Spells,
    Spell,
}

struct Count<'a> {
    counts: &'a mut DefinitionCounts,
    kind: Kind,
}

impl DefinitionCounts {
    fn charge<E: serde::de::Error>(&mut self, definition: bool) -> Result<(), E> {
        let (value, resource, limit) = if definition {
            (&mut self.definitions, "config scroll definitions", 4096)
        } else {
            (&mut self.spells, "config spells", 100_000)
        };
        if *value >= limit {
            self.fault = Some((resource, limit));
            return Err(E::custom("config definition count exceeds resource limit"));
        }
        *value += 1;
        Ok(())
    }

    pub(super) fn check_json(&mut self, text: &str) -> Result<(), GrimoireCssError> {
        self.fault = None;
        let mut decoder = serde_json::Deserializer::from_str(text);
        let result = Count {
            counts: self,
            kind: Kind::Config,
        }
        .deserialize(&mut decoder)
        .and_then(|()| decoder.end());
        if let Some((resource, limit)) = self.fault {
            return Err(exceeded(resource, limit, (0, 0)));
        }
        result.map_err(GrimoireCssError::from)
    }
}

impl<'de> DeserializeSeed<'de> for Count<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, decoder: D) -> Result<(), D::Error> {
        decoder.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Count<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("config JSON")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        if matches!(self.kind, Kind::Scroll) {
            self.counts.charge::<A::Error>(true)?;
        }
        while let Some(key) = map.next_key::<String>()? {
            let next = match (self.kind, key.as_str()) {
                (Kind::Config, "scrolls") => Some(Kind::Scrolls),
                (Kind::Scroll, "spells") => Some(Kind::Spells),
                (Kind::Scroll, "spellsByArgs") => Some(Kind::Overloads),
                (Kind::Overloads, _) => Some(Kind::Spells),
                _ => None,
            };
            if let Some(kind) = next {
                map.next_value_seed(Count {
                    counts: self.counts,
                    kind,
                })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        if matches!(self.kind, Kind::Config) {
            return Err(serde::de::Error::custom("expected config JSON object"));
        }
        let next = match self.kind {
            Kind::Scrolls => Some(Kind::Scroll),
            Kind::Spells => Some(Kind::Spell),
            _ => None,
        };
        if let Some(kind) = next {
            while seq
                .next_element_seed(Count {
                    counts: self.counts,
                    kind,
                })?
                .is_some()
            {}
        } else {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
        }
        Ok(())
    }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<(), E> {
        if matches!(self.kind, Kind::Spell) {
            self.counts.charge::<E>(false)?;
        }
        Ok(())
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_counts_apply_across_documents_and_precede_the_next_definition_body() {
        let definitions = std::iter::repeat_n(r#"{"name":"x","spells":[]}"#, 4096)
            .collect::<Vec<_>>()
            .join(",");
        let mut counts = DefinitionCounts::default();
        assert!(DefinitionCounts::default().check_json("[]").is_err());
        counts
            .check_json(&format!("{{\"scrolls\":[{definitions}]}} "))
            .unwrap();
        assert!(matches!(
            counts.check_json(r#"{"scrolls":[{"name":"extra","spells":[]}]}"#),
            Err(GrimoireCssError::ResourceLimit {
                resource: "config scroll definitions",
                limit: 4096,
                ..
            })
        ));
        // The4097th body is invalid/truncated: count admission must reject it
        // before that body is decoded into any retained definition collection.
        let text = format!("{{\"scrolls\":[{definitions},{{");
        assert!(matches!(
            DefinitionCounts::default().check_json(&text),
            Err(GrimoireCssError::ResourceLimit {
                resource: "config scroll definitions",
                ..
            })
        ));
    }

    #[test]
    fn spell_and_overload_counts_ignore_unrelated_user_metadata() {
        let spells = std::iter::repeat_n(r#""color:red""#, 100_000)
            .collect::<Vec<_>>()
            .join(",");
        DefinitionCounts::default()
            .check_json(&format!(
                "{{\"scrolls\":[{{\"name\":\"x\",\"spells\":[{spells}]}}]}} "
            ))
            .unwrap();
        let text = format!(
            "{{\"scrolls\":[{{\"name\":\"x\",\"spells\":[{spells}],\"spellsByArgs\":{{\"1\":[\"width:$1\"]}}}}]}}"
        );
        assert!(matches!(
            DefinitionCounts::default().check_json(&text),
            Err(GrimoireCssError::ResourceLimit {
                resource: "config spells",
                limit: 100_000,
                ..
            })
        ));
        DefinitionCounts::default()
            .check_json(&format!(
                "{{\"user\":{{\"scrolls\":[{{\"spells\":[{spells},\"extra\"]}}]}}}} "
            ))
            .unwrap();
    }
}
