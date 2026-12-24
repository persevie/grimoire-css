//! Local JSONL transport around public Grimoire APIs; no project file I/O.
use grimoire_css_lib::color::Color;
use grimoire_css_lib::config::{ConfigInMemory, ConfigInMemoryEntry};
use grimoire_css_lib::{BuildSession, Cancellation, Change, ChangeSet, SessionOptions};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn theme(input: &str) -> Result<Value, String> {
    let color = Color::try_from_str(input).ok_or("Invalid CSS brand color")?;
    if color.alpha() != 1.0 {
        return Err("Brand must be opaque".into());
    }
    let channels = [color.red(), color.green(), color.blue()];
    let luminance: f64 = channels
        .into_iter()
        .zip([0.2126, 0.7152, 0.0722])
        .map(|(c, w)| {
            let c = f64::from(c) / 255.0;
            w * if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
        .sum();
    let white = 1.05 / (luminance + 0.05);
    let black = (luminance + 0.05) / 0.05;
    Ok(
        json!({"base":color.to_hex_string(),"complement":color.complement().to_hex_string(),
        "onAccent":if white >= black {"#ffffff"} else {"#000000"},
        "contrast":white.max(black),"hsl":color.to_hsl()}),
    )
}

fn handle(
    request: &Value,
    session: &mut BuildSession,
    versions: &mut [u64; 10],
) -> Result<Value, String> {
    match request["op"].as_str() {
        Some("theme") => theme(request["color"].as_str().ok_or("Missing color")?),
        Some("snapshot") => {
            let report = session
                .build(&Cancellation::default())
                .map_err(|e| e.to_string())?;
            Ok(serde_json::Value::Object(
                report
                    .compiled_outputs
                    .iter()
                    .map(|o| (o.name.clone(), json!(o.content.as_str())))
                    .collect(),
            ))
        }
        Some("compile") => {
            let project = request["project"]
                .as_u64()
                .filter(|n| *n < 10)
                .ok_or("Invalid project")? as usize;
            let text = request["html"].as_str().ok_or("Missing document")?;
            versions[project] += 1;
            let started = std::time::Instant::now();
            let report = session
                .apply(
                    ChangeSet {
                        changes: vec![Change::DocumentChanged {
                            uri: format!("memory:{project}/0"),
                            version: versions[project],
                            text: text.to_owned(),
                        }],
                    },
                    &Cancellation::default(),
                )
                .map_err(|e| e.to_string())?;
            let output = report
                .compiled_outputs
                .iter()
                .find(|o| o.name == project.to_string())
                .ok_or("Missing output")?;
            Ok(
                json!({"css":output.content.as_str(),"engineMs":started.elapsed().as_secs_f64()*1000.0,
                "snapshot":report.snapshot_id,"extracted":report.counters.extracted_sources,
                "prepared":report.counters.prepared_projects,"optimized":report.counters.optimizer_calls}),
            )
        }
        _ => Err("Unknown operation".into()),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = ConfigInMemory {
        projects: (0..10)
            .map(|i| ConfigInMemoryEntry {
                name: i.to_string(),
                content: vec![String::new()],
            })
            .collect(),
        variables: None,
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: Some("Safari >= 16.4, Chrome >= 111, Firefox >= 128".into()),
        names: Default::default(),
        tokens: Default::default(),
        css_tokens: Default::default(),
    };
    let mut session = BuildSession::open_in_memory(config, SessionOptions::default())?;
    session.build(&Cancellation::default())?;
    let mut versions = [0; 10];
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let response = serde_json::from_str::<Value>(&line?)
            .map_err(|e| e.to_string())
            .and_then(|r| handle(&r, &mut session, &mut versions));
        let response = match response {
            Ok(value) => json!({"ok":true,"value":value}),
            Err(error) => json!({"ok":false,"error":error}),
        };
        writeln!(stdout, "{response}")?;
        stdout.flush()?;
    }
    session.close();
    Ok(())
}
