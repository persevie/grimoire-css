use grimoire_css_lib::color::Color;
use grimoire_css_lib::config::{ConfigInMemory, ConfigInMemoryEntry};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn compile(html: String, browserslist: Option<String>) -> Result<String, JsValue> {
    let outputs = grimoire_css_lib::build_in_memory(&ConfigInMemory {
        projects: vec![ConfigInMemoryEntry {
            name: "browser".into(),
            content: vec![html],
        }],
        variables: None,
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: browserslist,
        names: Default::default(),
        tokens: Default::default(),
        css_tokens: Default::default(),
    })
    .map_err(|e| JsValue::from_str(&e.to_string()))?;
    Ok(outputs.into_iter().map(|output| output.content).collect())
}

/// Retained editor compiler. One source slot is replaced completely on each call.
/// Owns the engine's bounded generation cache and optimizer for fixed targets.
#[wasm_bindgen]
pub struct Compiler {
    session: grimoire_css_lib::BuildSession,
    version: u64,
}

#[wasm_bindgen]
impl Compiler {
    #[wasm_bindgen(constructor)]
    pub fn new(browserslist: Option<String>) -> Result<Compiler, JsValue> {
        let session = grimoire_css_lib::BuildSession::open_in_memory(
            ConfigInMemory {
                projects: vec![ConfigInMemoryEntry {
                    name: "browser".into(),
                    content: vec![String::new()],
                }],
                variables: None,
                scrolls: None,
                custom_animations: Default::default(),
                browserslist_content: browserslist,
                names: Default::default(),
                tokens: Default::default(),
                css_tokens: Default::default(),
            },
            grimoire_css_lib::SessionOptions::default(),
        )
        .map_err(|e| JsValue::from_str(&e.to_string()))?;
        Ok(Self {
            session,
            version: 0,
        })
    }

    pub fn compile(&mut self, html: String) -> Result<String, JsValue> {
        self.version = self
            .version
            .checked_add(1)
            .ok_or_else(|| JsValue::from_str("Document version exhausted"))?;
        let report = self
            .session
            .apply(
                grimoire_css_lib::ChangeSet {
                    changes: vec![grimoire_css_lib::Change::DocumentChanged {
                        uri: "memory:0/0".into(),
                        version: self.version,
                        text: html,
                    }],
                },
                &grimoire_css_lib::Cancellation::default(),
            )
            .map_err(|e| JsValue::from_str(&e.to_string()))?;
        Ok(report
            .compiled_outputs
            .iter()
            .map(|o| o.content.as_str())
            .collect())
    }
}

#[wasm_bindgen]
pub fn theme(input: &str) -> Result<String, JsValue> {
    let c =
        Color::try_from_str(input).ok_or_else(|| JsValue::from_str("Invalid CSS brand color"))?;
    if c.alpha() != 1.0 {
        return Err(JsValue::from_str("Brand must be opaque"));
    }
    let l: f64 = [c.red(), c.green(), c.blue()]
        .into_iter()
        .zip([0.2126, 0.7152, 0.0722])
        .map(|(x, w)| {
            let x = f64::from(x) / 255.0;
            w * if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        })
        .sum();
    let white = 1.05 / (l + 0.05);
    let black = (l + 0.05) / 0.05;
    Ok(
        serde_json::json!({"base":c.to_hex_string(),"complement":c.complement().to_hex_string(),
        "onAccent":if white>=black {"#ffffff"} else {"#000000"},"contrast":white.max(black)})
        .to_string(),
    )
}
