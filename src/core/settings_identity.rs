//! Deterministic process-local hints. Never a persistent key or equality proof.
use super::ConfigFs;
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SettingsIdentity {
    config: u64,
    optimizer: Option<String>,
}

fn sorted_entries<K: Ord, V>(map: &HashMap<K, V>) -> Vec<(&K, &V)> {
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_unstable_by(|left, right| left.0.cmp(right.0));
    entries
}

impl SettingsIdentity {
    pub(crate) fn capture(config: &ConfigFs, optimizer: Option<String>) -> Self {
        let mut hash = DefaultHasher::new();
        (env!("CARGO_PKG_VERSION"), "parser-v2", "settings-v1").hash(&mut hash);
        config.variables.hash(&mut hash);
        config.scrolls.is_some().hash(&mut hash);
        if let Some(scrolls) = &config.scrolls {
            for (name, scroll) in sorted_entries(scrolls) {
                name.hash(&mut hash);
                scroll.spells.hash(&mut hash);
                scroll.spells_by_args.is_some().hash(&mut hash);
                if let Some(overloads) = &scroll.spells_by_args {
                    sorted_entries(overloads).hash(&mut hash);
                }
            }
        }
        config.names.hash(&mut hash);
        config.tokens.hash(&mut hash);
        config.css_tokens.hash(&mut hash);
        config.projects.hash(&mut hash);
        config.shared.hash(&mut hash);
        config.critical.hash(&mut hash);
        let mut shared: Vec<_> = config.shared_spells.iter().collect();
        shared.sort_unstable();
        shared.hash(&mut hash);
        config.lock.hash(&mut hash);
        config.optimize.hash(&mut hash);
        for (name, text) in sorted_entries(&config.custom_animations) {
            name.hash(&mut hash);
            text.as_str().hash(&mut hash);
        }
        Self {
            config: hash.finish(),
            optimizer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{CssOptimizer, ScrollDefinition};
    use crate::infrastructure::LightningCssOptimizer;

    #[test]
    fn unordered_settings_are_stable_and_effective_options_invalidate() {
        let scroll = ScrollDefinition {
            spells: vec!["color:red".into()],
            spells_by_args: Some(HashMap::from([
                ("1".into(), vec!["width:$0".into()]),
                ("0".into(), vec!["width:1px".into()]),
            ])),
            declared_property: false,
        };
        let mut config = ConfigFs {
            scrolls: Some(HashMap::from([
                ("a".into(), scroll.clone()),
                ("b".into(), scroll),
            ])),
            shared_spells: ["color:red".into(), "color:blue".into()].into(),
            ..ConfigFs::default()
        };
        let native = LightningCssOptimizer::new_from("chrome 100").unwrap();
        let identity = || native.settings_identity();
        let original = SettingsIdentity::capture(&config, identity());
        config.scrolls = config.scrolls.take().map(|scrolls| {
            scrolls
                .into_iter()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect()
        });
        config.shared_spells = ["color:blue".into(), "color:red".into()].into();
        assert_eq!(original, SettingsIdentity::capture(&config, identity()));
        config
            .scrolls
            .as_mut()
            .unwrap()
            .get_mut("a")
            .unwrap()
            .spells_by_args
            .as_mut()
            .unwrap()
            .get_mut("1")
            .unwrap()
            .push("height:1px".into());
        assert_ne!(original, SettingsIdentity::capture(&config, identity()));
        assert_ne!(
            identity(),
            LightningCssOptimizer::new_from("safari 12")
                .unwrap()
                .settings_identity()
        );
        assert_ne!(
            SettingsIdentity::capture(&config, identity()),
            SettingsIdentity::capture(&config, None)
        );
        let before = SettingsIdentity::capture(&config, identity());
        config.lock = Some(true);
        assert_ne!(before, SettingsIdentity::capture(&config, identity()));
    }
}
