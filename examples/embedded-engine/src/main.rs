//! A host application using only the public Grimoire API.
use grimoire_css_lib::{
    BuildReport, BuildSession, Cancellation, Change, ChangeSet, GrimoireCssError, MemorySettings,
    SessionDiagnostic, SessionOptions, build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry, ScrollDefinition},
};
use std::{
    collections::HashMap,
    sync::{Arc, Barrier},
    thread,
};

fn markup(classes: &str) -> String {
    format!("<article class=\"{classes}\">Preview</article>")
}

fn scrolls() -> HashMap<String, ScrollDefinition> {
    HashMap::from([(
        "card".into(),
        ScrollDefinition {
            spells: vec!["width:$".into()],
            spells_by_args: None,
            declared_property: false,
        },
    )])
}

fn config(classes: &str, wide: usize) -> ConfigInMemory {
    ConfigInMemory {
        names: Default::default(),
        tokens: Default::default(),
        css_tokens: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "preview".into(),
            content: vec![markup(classes)],
        }],
        variables: Some(vec![("wide".into(), format!("{wide}px"))]),
        scrolls: Some(scrolls()),
        custom_animations: Default::default(),
        // No implicit browser targets. Use Some("defaults".into()) when required.
        browserslist_content: None,
    }
}

fn settings(wide: usize) -> MemorySettings {
    // Settings replace the whole configuration, so retain the Scroll definitions.
    MemorySettings {
        variables: Some(vec![("wide".into(), format!("{wide}px"))]),
        scrolls: Some(scrolls()),
        ..Default::default()
    }
}

fn document(version: u64, text: String) -> Change {
    Change::DocumentChanged {
        // Initial content[0] of projects[0]. Host names need their own mapping.
        uri: "memory:0/0".into(),
        version,
        text,
    }
}

fn apply(session: &mut BuildSession, change: Change) -> Result<BuildReport, GrimoireCssError> {
    session.apply(
        ChangeSet {
            changes: vec![change],
        },
        &Cancellation::default(),
    )
}

fn check(
    report: &BuildReport,
    accepted: &ConfigInMemory,
    expected: &str,
) -> Result<(), GrimoireCssError> {
    assert_eq!(report.compiled_outputs.len(), 1);
    assert_eq!(report.compiled_outputs[0].name, "preview");
    assert_eq!(report.compiled_outputs[0].content.as_str(), expected);
    // Inferred one-shot output is mapped to host data; no private type import.
    let fresh = build_in_memory(accepted)?;
    let fresh: Vec<_> = fresh
        .into_iter()
        .map(|item| (item.name, item.content))
        .collect();
    assert_eq!(fresh, vec![("preview".into(), expected.into())]);
    Ok(())
}

fn lifecycle() -> Result<(), GrimoireCssError> {
    let cancel = Cancellation::default();
    let mut accepted = config("card:$wide user-select:none", 2);
    let mut session = BuildSession::open_in_memory(accepted.clone(), SessionOptions::default())?;
    let initial = session.build(&cancel)?;
    check(
        &initial,
        &accepted,
        ".card\\:\\$wide{width:2px}.user-select\\:none{user-select:none}",
    )?;
    let retained = initial.compiled_outputs[0].content.clone();
    println!("CSS {}", retained.as_str());

    accepted.projects[0].content[0] = markup("card:$wide height:1px");
    let edited = apply(
        &mut session,
        document(1, accepted.projects[0].content[0].clone()),
    )?;
    check(
        &edited,
        &accepted,
        ".card\\:\\$wide{width:2px}.height\\:1px{height:1px}",
    )?;
    let themed = apply(&mut session, Change::ConfigChanged(Some(settings(4))))?;
    accepted.variables = settings(4).variables;
    check(
        &themed,
        &accepted,
        ".card\\:\\$wide{width:4px}.height\\:1px{height:1px}",
    )?;

    let deleted = apply(
        &mut session,
        Change::DocumentClosed {
            uri: "memory:0/0".into(),
        },
    )?;
    accepted.projects[0].content[0].clear();
    check(&deleted, &accepted, "")?;
    let stale = apply(&mut session, document(1, markup("width:999px")))?;
    check(&stale, &accepted, "")?;
    assert_eq!(
        stale.diagnostics,
        vec![SessionDiagnostic::StaleDocuments(1)]
    );
    accepted.projects[0].content[0] = markup("card:$wide");
    let restored = apply(
        &mut session,
        document(2, accepted.projects[0].content[0].clone()),
    )?;
    check(&restored, &accepted, ".card\\:\\$wide{width:4px}")?;

    let error = apply(&mut session, document(3, "<p class='color:red]'>".into())).unwrap_err();
    assert!(matches!(
        error,
        GrimoireCssError::InvalidSpellFormat { .. } | GrimoireCssError::CompileError { .. }
    ));
    assert_eq!(error.source().unwrap().name(), "memory:0/0");
    check(&restored, &accepted, ".card\\:\\$wide{width:4px}")?;
    let recovered = apply(
        &mut session,
        document(4, accepted.projects[0].content[0].clone()),
    )?;
    check(&recovered, &accepted, ".card\\:\\$wide{width:4px}")?;

    let oversized_token = format!("w={}", "1".repeat(65_535));
    let error = apply(&mut session, document(5, markup(&oversized_token))).unwrap_err();
    assert!(matches!(
        error,
        GrimoireCssError::ResourceLimit {
            resource: "token bytes",
            limit: 65_536,
            ..
        }
    ));
    check(&recovered, &accepted, ".card\\:\\$wide{width:4px}")?;
    let repaired = apply(
        &mut session,
        document(6, accepted.projects[0].content[0].clone()),
    )?;
    check(&repaired, &accepted, ".card\\:\\$wide{width:4px}")?;

    // A host may cancel queued work from another thread before it starts.
    let cancelled = Cancellation::default();
    let other_thread = cancelled.clone();
    thread::spawn(move || other_thread.cancel()).join().unwrap();
    assert!(matches!(
        session.apply(
            ChangeSet {
                changes: vec![document(7, markup("width:999px"))]
            },
            &cancelled
        ),
        Err(GrimoireCssError::Cancelled)
    ));
    check(
        &session.build(&Cancellation::default())?,
        &accepted,
        ".card\\:\\$wide{width:4px}",
    )?;
    session.close();
    assert_eq!(
        retained.as_str(),
        ".card\\:\\$wide{width:2px}.user-select\\:none{user-select:none}"
    );
    println!("PASS lifecycle: edit/theme/delete/stale/recreate/error/quota/cancel/close");
    Ok(())
}

fn independent_workers() -> Result<(), GrimoireCssError> {
    let mut workers = Vec::new();
    let ready = Arc::new(Barrier::new(2));
    for base in [2, 20] {
        let mut accepted = config("card:$wide", base);
        let mut session =
            BuildSession::open_in_memory(accepted.clone(), SessionOptions::default())?;
        let ready = ready.clone();
        workers.push(thread::spawn(move || -> Result<(), GrimoireCssError> {
            ready.wait();
            check(
                &session.build(&Cancellation::default())?,
                &accepted,
                &format!(".card\\:\\$wide{{width:{base}px}}"),
            )?;
            let mut wide = base;
            for step in 0..12 {
                let changes = if step % 3 == 1 {
                    accepted.projects[0].content[0].clear();
                    vec![Change::DocumentClosed {
                        uri: "memory:0/0".into(),
                    }]
                } else {
                    let mut changes = Vec::new();
                    if step % 3 == 0 {
                        wide = base + step;
                        changes.push(Change::ConfigChanged(Some(settings(wide))));
                        accepted.variables = settings(wide).variables;
                    }
                    accepted.projects[0].content[0] =
                        markup(&format!("card:$wide height:{}px", step + 1));
                    changes.push(document(
                        (step + 1) as u64,
                        accepted.projects[0].content[0].clone(),
                    ));
                    changes
                };
                let report = session.apply(ChangeSet { changes }, &Cancellation::default())?;
                let expected = if step % 3 == 1 {
                    String::new()
                } else {
                    format!(
                        ".card\\:\\$wide{{width:{wide}px}}.height\\:{}px{{height:{}px}}",
                        step + 1,
                        step + 1
                    )
                };
                check(&report, &accepted, &expected)?;
            }
            session.close();
            Ok(())
        }));
    }
    for worker in workers {
        worker.join().expect("reference worker panicked")?;
    }
    println!(
        "PASS isolation: two worker-owned sessions, identical names, different themes, 24 transitions"
    );
    Ok(())
}

fn admission() -> Result<(), GrimoireCssError> {
    let mut sessions = Vec::new();
    for _ in 0..4 {
        sessions.push(BuildSession::open_in_memory(
            config("card:$wide", 2),
            SessionOptions::default(),
        )?);
    }
    assert!(matches!(
        BuildSession::open_in_memory(config("card:$wide", 2), SessionOptions::default()),
        Err(GrimoireCssError::ServerBusy)
    ));
    sessions.pop().unwrap().close();
    BuildSession::open_in_memory(config("card:$wide", 2), SessionOptions::default())?.close();
    drop(sessions);
    println!("PASS admission: fifth root rejected, close/drop release slots");
    Ok(())
}

fn main() -> Result<(), GrimoireCssError> {
    lifecycle()?;
    independent_workers()?;
    admission()?;
    println!("PASS reference: all public contracts");
    Ok(())
}
