use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use rusqlite::Connection;
use serde_json::{Value, json};

fn cli(home: &Path, state: &Path, arguments: &[&str]) -> Value {
    cli_with_input(home, state, arguments, None)
}

fn cli_with_input(home: &Path, state: &Path, arguments: &[&str], input: Option<Value>) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_skillroster"))
        .args([
            "--home",
            home.to_str().unwrap(),
            "--state-dir",
            state.to_str().unwrap(),
            "--json",
        ])
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(input) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

fn integer(database: &Connection, query: &str) -> i64 {
    database.query_row(query, [], |row| row.get(0)).unwrap()
}

fn finding<'a>(report: &'a Value, kind: &str) -> &'a str {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["kind"] == kind)
        .unwrap()["id"]
        .as_str()
        .unwrap()
}

#[test]
fn repeated_scans_reuse_indexed_bodies_and_retire_comparable_history() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let state = temp.path().join("state");
    let skills = home.join(".codex/skills");
    let names = (0..80)
        .map(|index| format!("utility-{index:03}"))
        .collect::<Vec<_>>();
    for name in &names {
        let directory = skills.join(name);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: General utility helper\n---\n{}",
                format!("Execute the complete workflow associated with {name}.\n").repeat(160)
            ),
        )
        .unwrap();
    }
    let sessions = home.join(".codex/sessions");
    fs::create_dir_all(&sessions).unwrap();
    for index in 0..4 {
        fs::write(sessions.join(format!("{index}.jsonl")), format!("{}\n", json!({
            "timestamp": "2020-01-01T01:00:00Z",
            "type": "function_call_output", "output": format!("SKILL.md {}", names.join(" "))
        }))).unwrap();
    }

    let mut snapshots = Vec::new();
    let mut reports = Vec::new();
    let mut page_counts = Vec::new();
    let mut fts_changes = None;
    for generation in 0..8 {
        if generation == 7 {
            // An integrity-bearing file changes the package fingerprint while leaving search text intact.
            fs::write(skills.join("utility-000/.gitignore"), "*.tmp\n").unwrap();
        }
        let scan = cli(&home, &state, &["scan", "--summary"]);
        snapshots.push(scan["snapshot_id"].as_str().unwrap().to_owned());
        reports.push(cli(&home, &state, &["report", "--full"]));
        let database = Connection::open(state.join("skillroster.db")).unwrap();
        let retained = (generation + 1).min(2);
        assert_eq!(
            integer(&database, "SELECT COUNT(*) FROM scan_payloads"),
            retained
        );
        assert_eq!(integer(&database, "SELECT COUNT(*) FROM reports"), retained);
        assert_eq!(integer(&database, "SELECT COUNT(*) FROM skill_bodies"), 80);
        assert_eq!(integer(&database, "SELECT COUNT(*) FROM skills_fts"), 80);
        assert_eq!(
            integer(
                &database,
                "SELECT COUNT(*) FROM usage_events WHERE stage = 'exposed'"
            ),
            320
        );
        assert_eq!(
            integer(
                &database,
                "SELECT COUNT(*) FROM evidence WHERE json_extract(details_json, '$.stage') = 'exposed'"
            ),
            320
        );
        let current_fts_changes = integer(&database, "SELECT COUNT(*) FROM skills_fts_data");
        assert_eq!(
            current_fts_changes,
            *fts_changes.get_or_insert(current_fts_changes)
        );
        page_counts.push(integer(&database, "PRAGMA page_count"));
    }
    let database = Connection::open(state.join("skillroster.db")).unwrap();
    assert_eq!(integer(&database, "SELECT COUNT(*) FROM scan_payloads"), 2);
    assert_eq!(integer(&database, "SELECT COUNT(*) FROM reports"), 2);
    assert_eq!(
        integer(
            &database,
            "SELECT COUNT(*) FROM reports r, json_each(r.summary_json, '$.findings') f WHERE json_extract(f.value, '$._stored_finding_id') IS NULL"
        ),
        0
    );
    assert!(page_counts[7] <= page_counts[4] + 12, "{page_counts:?}");
    let checked = cli(&home, &state, &["check"]);
    assert_eq!(checked["scan_performed"], false);
    assert_eq!(checked["snapshot_id"], snapshots[7]);
    let changes = &checked["changes_since_previous"];
    assert_eq!(changes["baseline_snapshot_id"], snapshots[6]);
    assert_eq!(changes["counts"]["fingerprints_changed"], 1);

    let previous_usage = finding(&reports[6], "five_stage_usage_evidence");
    let history = cli(
        &home,
        &state,
        &[
            "report",
            "--finding",
            previous_usage,
            "--full",
            "--limit",
            "100",
        ],
    );
    let inferred = history["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["details"]["stage"] == "exposed")
        .unwrap();
    assert_eq!(inferred["quality"], "inferred");
    assert_eq!(inferred["scan_id"], snapshots[6]);
    assert!(
        reports[6]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|finding| finding["id"] == previous_usage)
            .unwrap()["evidence_ids"]
            .as_array()
            .unwrap()
            .contains(&inferred["id"])
    );

    let cached = cli(&home, &state, &["report", "--full"]);
    assert_eq!(cached["findings"], reports[7]["findings"]);
    let old: bool = database
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM scan_payloads WHERE scan_id = ?1)",
            [&snapshots[0]],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!old);
    assert_eq!(
        integer(&database, "SELECT COUNT(*) FROM pragma_foreign_key_check"),
        0
    );

    cli(&home, &state, &["lifecycle", "purge", "--raw-days", "1"]);
    assert_eq!(integer(&database, "SELECT COUNT(*) FROM usage_events"), 0);
    assert_eq!(
        integer(
            &database,
            "SELECT COUNT(*) FROM usage_monthly_sources WHERE stage = 'exposed' AND max_observed_event_count = 1"
        ),
        320
    );
    let purged = cli(
        &home,
        &state,
        &["report", "--finding", previous_usage, "--full"],
    );
    assert!(
        purged["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["details"]["stage"] != "exposed")
    );
}

#[test]
fn applied_plan_and_receipt_remain_usable_past_snapshot_retention() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let state = temp.path().join("state");
    let skill = home.join(".codex/skills/receipt-fixture/SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    let original = "---
name: receipt-fixture
---
Verify applied Snapshot history after ordinary retirement.
";
    fs::write(&skill, original).unwrap();

    let scan = cli(&home, &state, &["scan", "--summary"]);
    let snapshot = scan["snapshot_id"].as_str().unwrap();
    let report = cli(&home, &state, &["report", "--full"]);
    let usage_finding = finding(&report, "five_stage_usage_evidence");
    let database = Connection::open(state.join("skillroster.db")).unwrap();
    let (evidence, skill_id): (String, String) = database.query_row(
        "SELECT id, subject_id FROM evidence WHERE scan_id = ?1 AND subject_type = 'skill' LIMIT 1",
        [snapshot], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    let plan = cli_with_input(
        &home,
        &state,
        &["plan", "--stdin"],
        Some(json!({
            "schema_version": 1,
            "scan_id": snapshot,
            "evidence_ids": [evidence],
            "roster_changes": [{"agent":"codex", "skill_id":skill_id, "state":"on_demand"}]
        })),
    );
    let plan_id = plan["plan_id"].as_str().unwrap();
    let applied = cli(&home, &state, &["apply", plan_id]);
    assert_eq!(applied["verification"], "passed");
    assert!(!skill.exists());

    for _ in 0..4 {
        cli(&home, &state, &["scan", "--summary"]);
        cli(&home, &state, &["report", "--summary"]);
    }
    let kept: bool = database
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM scan_payloads WHERE scan_id = ?1)",
            [snapshot],
            |row| row.get(0),
        )
        .unwrap();
    assert!(kept);
    assert_eq!(
        cli(&home, &state, &["report", "--finding", usage_finding])["id"],
        usage_finding
    );
    assert_eq!(
        cli(&home, &state, &["plan", "--show", plan_id])["plan_id"],
        plan_id
    );

    let receipt = applied["receipt_id"].as_str().unwrap();
    let undone = cli(&home, &state, &["undo", receipt]);
    assert_eq!(undone["verification"], "passed");
    assert_eq!(fs::read_to_string(skill).unwrap(), original);
}

#[test]
fn permission_keeps_its_snapshot_report_and_finding() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let state = temp.path().join("state");
    fs::create_dir_all(home.join(".codex/skills")).unwrap();
    let scan = cli(&home, &state, &["scan", "--summary"]);
    let snapshot = scan["snapshot_id"].as_str().unwrap();
    let report = cli(&home, &state, &["report", "--full"]);
    let finding_id = finding(&report, "five_stage_usage_evidence");
    let db = Connection::open(state.join("skillroster.db")).unwrap();
    db.execute(
        "INSERT INTO source_root_permissions (id, canonical_path, finding_id, snapshot_id, identity_json, granted_at) VALUES ('sroot_fixture', '/fixture', ?1, ?2, '\"Unavailable\"', 0)",
        [finding_id, snapshot],
    ).unwrap();
    for _ in 0..4 {
        cli(&home, &state, &["scan", "--summary"]);
        cli(&home, &state, &["report", "--summary"]);
    }
    assert_eq!(
        integer(&db, "SELECT COUNT(*) FROM source_root_permissions"),
        1
    );
    assert_eq!(integer(&db, "SELECT COUNT(*) FROM scan_payloads"), 3);
    assert_eq!(integer(&db, "SELECT COUNT(*) FROM reports"), 3);
    assert_eq!(
        cli(&home, &state, &["report", "--finding", finding_id])["id"],
        finding_id
    );
    assert_eq!(
        integer(&db, "SELECT COUNT(*) FROM pragma_foreign_key_check"),
        0
    );
}

#[test]
fn directory_refreshes_preserve_the_last_two_session_samples() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let state = temp.path().join("state");
    let root = home.join(".codex/skills");
    fs::create_dir_all(&root).unwrap();
    let samples = [cli(&home, &state, &["scan"]), cli(&home, &state, &["scan"])];
    for index in 0..4 {
        let name = format!("new-{index}");
        let dir = root.join(&name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
        assert_eq!(
            cli(&home, &state, &["find", "--refresh", &name])["scan_performed"],
            true
        );
    }
    let db = Connection::open(state.join("skillroster.db")).unwrap();
    for sample in samples {
        let id = sample["snapshot_id"].as_str().unwrap();
        assert!(
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM scan_payloads WHERE scan_id = ?1)",
                [id],
                |row| row.get::<_, bool>(0)
            )
            .unwrap()
        );
    }
    assert_eq!(integer(&db, "SELECT count(*) FROM scan_payloads"), 4);
}
