use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params})
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    request(
        id,
        "tools/call",
        json!({"name":name, "arguments":arguments}),
    )
}

fn handshake() -> Vec<Value> {
    vec![
        request(
            1,
            "initialize",
            json!({"protocolVersion":"2025-11-25", "capabilities":{}, "clientInfo":{"name":"fixture", "version":"1"}}),
        ),
        json!({"jsonrpc":"2.0", "method":"notifications/initialized"}),
    ]
}

fn exchange(temp: &TempDir, requests: Vec<Value>) -> Vec<Value> {
    exchange_raw(
        temp,
        &requests.iter().fold(String::new(), |mut wire, request| {
            wire.push_str(&request.to_string());
            wire.push('\n');
            wire
        }),
    )
}

fn exchange_raw(temp: &TempDir, frames: &str) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_skillroster"))
        .args([
            "--home",
            temp.path().join("home").to_str().unwrap(),
            "--state-dir",
            temp.path().join("state").to_str().unwrap(),
            "mcp",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(frames.as_bytes()).unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.stdout.contains(&27));
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).expect("stdout contains only JSON-RPC frames"))
        .collect()
}

fn fixture() -> TempDir {
    let temp = TempDir::new().unwrap();
    fs::create_dir_all(temp.path().join("home/.codex/skills/review")).unwrap();
    fs::write(
        temp.path().join("home/.codex/skills/review/SKILL.md"),
        "---\nname: review\ndescription: Review source changes\n---\nReview the exact source.\n",
    )
    .unwrap();
    temp
}

#[test]
fn stdio_initialize_list_inspect_load_and_eof_keep_stdout_protocol_only() {
    let temp = fixture();
    let requests = [
        handshake(),
        vec![
            request(2, "tools/list", json!({})),
            call(3, "inspect_skills", json!({})),
            call(
                4,
                "find_skill",
                json!({"task":"review", "hints":["review source changes"], "load":true, "limit":1}),
            ),
            request(5, "ping", json!({})),
        ],
    ]
    .concat();
    let responses = exchange(&temp, requests);
    assert_eq!(responses.len(), 5);
    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-11-25");
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(
        tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["find_skill", "inspect_skills"]
    );
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );
    let inspection = &responses[2]["result"]["structuredContent"];
    assert_eq!(inspection["result"]["scan_performed"], true);
    assert!(
        inspection["result"]["exposed_metadata_footprint"]["exposed_metadata_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
    let found = &responses[3]["result"]["structuredContent"];
    assert_eq!(found["ok"], true);
    assert_eq!(
        found["result"]["ranking_strategy"],
        "task_hint_reciprocal_rank_fusion"
    );
    assert_eq!(found["result"]["scan_performed"], false);
    assert_eq!(found["result"]["loaded_skill"]["content"]["complete"], true);
    assert_eq!(
        found["result"]["loaded_skill"]["content"]["text"],
        fs::read_to_string(temp.path().join("home/.codex/skills/review/SKILL.md")).unwrap()
    );
    let text: Value = serde_json::from_str(
        responses[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(&text, found);
    assert_eq!(responses[4]["result"], json!({}));
    let db = rusqlite::Connection::open(temp.path().join("state/skillroster.db")).unwrap();
    for table in ["plans", "receipts"] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                .get::<_, u64>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn same_name_loading_blocks_then_accepts_only_an_explicit_verified_variant() {
    let temp = fixture();
    fs::create_dir_all(temp.path().join("home/.claude/skills/review")).unwrap();
    fs::write(temp.path().join("home/.claude/skills/review/SKILL.md"), "---\nname: review\ndescription: Review source changes\n---\nDifferent review instructions.\n").unwrap();
    let responses = exchange(
        &temp,
        [
            handshake(),
            vec![
                call(2, "find_skill", json!({"task":"review", "load":true})),
                call(3, "find_skill", json!({"task":"review"})),
            ],
        ]
        .concat(),
    );
    assert_eq!(responses[1]["result"]["isError"], true);
    let blocked = &responses[1]["result"]["structuredContent"];
    assert_eq!(
        blocked["error"]["details"]["reason"],
        "same_name_variants_ambiguous"
    );
    assert!(blocked["result"].is_null());
    let found = &responses[2]["result"]["structuredContent"]["result"];
    let variants = found["matches"][0]["variants"].as_array().unwrap();
    assert_eq!(variants.len(), 2);
    let selected = &variants[0]["skill_id"];
    let exact = exchange(&temp, [handshake(), vec![call(2, "find_skill", json!({"task":"review", "load":true, "variant_skill_id":selected, "require_snapshot":found["snapshot_id"]}))]].concat());
    assert_eq!(exact[1]["result"]["isError"], false);
    assert_eq!(
        &exact[1]["result"]["structuredContent"]["result"]["loaded_skill"]["selection"]["skill_id"],
        selected
    );
}

#[test]
fn invalid_arguments_and_write_tools_are_refused_without_local_state() {
    let temp = fixture();
    let mut requests = handshake();
    for (index, (name, arguments)) in [
        ("apply", json!({"plan_id":"anything"})),
        ("find_skill", json!({"task":"review", "limit":0})),
        ("find_skill", json!({"task":"review", "load":"yes"})),
        (
            "find_skill",
            json!({"task":"review", "variant_skill_id":"arbitrary"}),
        ),
        ("find_skill", json!({"task":"review", "unexpected":true})),
        ("find_skill", json!({"task":"review", "project_root":12})),
        ("find_skill", json!({"task":"review", "project_root":""})),
        (
            "find_skill",
            json!({"task":"review", "require_project_digest":"bad"}),
        ),
        (
            "find_skill",
            json!({"task":"review", "project_root":".", "require_project_digest":"bad"}),
        ),
        ("find_skill", json!({"task":""})),
        ("inspect_skills", json!({"apply":true})),
    ]
    .into_iter()
    .enumerate()
    {
        requests.push(call(index as u64 + 2, name, arguments));
    }
    let responses = exchange(&temp, requests);
    assert!(responses[1..].iter().all(|r| r["error"]["code"] == -32602));
    assert!(!temp.path().join("state").exists());
    assert!(exchange(&temp, vec![]).is_empty());
    assert!(!temp.path().join("state").exists());
}

#[test]
fn preinitialize_requests_are_refused_and_notifications_never_get_replies() {
    let temp = fixture();
    let responses = exchange(
        &temp,
        vec![
            request(1, "tools/list", json!({})),
            json!({"jsonrpc":"2.0", "method":"notifications/cancelled", "params":{"requestId":1}}),
            json!([request(2, "ping", json!({}))]),
        ],
    );
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[0]["error"]["code"], -32600);
    assert_eq!(responses[1]["error"]["code"], -32600);
    assert!(responses[1]["id"].is_null());
    assert!(!temp.path().join("state").exists());
}

#[test]
fn malformed_json_recovers_and_oversized_frames_stop_without_state_or_logs() {
    let temp = fixture();
    let responses = exchange_raw(
        &temp,
        "{bad json}\n{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\n",
    );
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[0]["error"]["code"], -32700);
    assert_eq!(responses[1]["id"], 7);
    assert_eq!(responses[1]["result"], json!({}));
    let oversized = exchange_raw(&temp, &(" ".repeat(1024 * 1024 + 1) + "\n"));
    assert_eq!(oversized.len(), 1);
    assert_eq!(oversized[0]["error"]["code"], -32600);
    assert!(!temp.path().join("state").exists());
}

#[test]
fn sdk_nulls_and_whitespace_lines_are_accepted_without_extra_error_frames() {
    let temp = fixture();
    let requests = [
        handshake(),
        vec![
            request(2, "tools/list", json!({"cursor":null})),
            call(3, "inspect_skills", Value::Null),
            request(4, "tools/list", json!({"cursor":"unknown"})),
            call(5, "inspect_skills", json!([])),
        ],
    ]
    .concat();
    let wire = requests.iter().fold(String::new(), |mut wire, request| {
        wire.push_str(" \t\r\n");
        wire.push_str(&request.to_string());
        wire.push_str("\n\n\t \n");
        wire
    });
    let result = exchange_raw(&temp, &wire);
    assert_eq!(result.len(), 5);
    assert_eq!(result[1]["result"]["tools"].as_array().unwrap().len(), 2);
    assert_eq!(result[2]["result"]["isError"], false);
    assert_eq!(result[3]["error"]["code"], -32602);
    assert_eq!(result[4]["error"]["code"], -32602);
    assert!(result.iter().all(|r| !r["id"].is_null()));
}

#[test]
fn find_creates_only_the_needed_snapshot_and_never_requires_a_report() {
    let temp = fixture();
    let responses = exchange(
        &temp,
        [
            handshake(),
            vec![
                call(2, "find_skill", json!({"task":"review","load":true})),
                call(3, "find_skill", json!({"task":"review","load":true})),
            ],
        ]
        .concat(),
    );
    assert_eq!(
        responses[1]["result"]["structuredContent"]["result"]["scan_performed"],
        true
    );
    assert_eq!(
        responses[2]["result"]["structuredContent"]["result"]["scan_performed"],
        false
    );
    assert_eq!(responses[1]["result"]["isError"], false);
    assert_eq!(responses[2]["result"]["isError"], false);
    let db = rusqlite::Connection::open(temp.path().join("state/skillroster.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM scans", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM reports", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn required_snapshot_never_silently_scans_before_reading_or_reporting_drift() {
    let temp = fixture();
    let missing = exchange(
        &temp,
        [
            handshake(),
            vec![call(
                2,
                "find_skill",
                json!({"task":"review","load":true,"require_snapshot":"scan_missing"}),
            )],
        ]
        .concat(),
    );
    assert_eq!(
        missing[1]["result"]["structuredContent"]["error"]["code"],
        "snapshot_required"
    );
    let first = exchange(
        &temp,
        [
            handshake(),
            vec![call(2, "find_skill", json!({"task":"review","load":true}))],
        ]
        .concat(),
    );
    let id = first[1]["result"]["structuredContent"]["result"]["snapshot_id"].clone();
    fs::write(
        temp.path().join("home/.codex/config.toml"),
        "# changed observed configuration\n",
    )
    .unwrap();
    let guard = exchange(
        &temp,
        [
            handshake(),
            vec![call(
                2,
                "find_skill",
                json!({"task":"review","load":true,"require_snapshot":id}),
            )],
        ]
        .concat(),
    );
    assert_eq!(guard[1]["result"]["isError"], true);
    let db = rusqlite::Connection::open(temp.path().join("state/skillroster.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM scans", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM reports", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        0
    );
    let fresh = exchange(
        &temp,
        [
            handshake(),
            vec![
                call(2, "find_skill", json!({"task":"review","load":true})),
                call(
                    3,
                    "find_skill",
                    json!({"task":"review","load":true,"require_snapshot":id}),
                ),
            ],
        ]
        .concat(),
    );
    assert_eq!(
        fresh[1]["result"]["structuredContent"]["result"]["scan_performed"],
        true
    );
    assert_eq!(
        fresh[2]["result"]["structuredContent"]["error"]["code"],
        "find_snapshot_changed"
    );
}

#[test]
fn weak_find_load_retains_bounded_candidates_in_mcp_error_details() {
    let temp = fixture();
    let path = temp.path().join("home/.codex/skills/general-helper");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("SKILL.md"), "---\nname: general-helper\ndescription: Work with code and files for everyday tasks\n---\nPRIVATE_GENERIC_INSTRUCTIONS\n").unwrap();
    let responses = exchange(
        &temp,
        [
            handshake(),
            vec![call(
                2,
                "find_skill",
                json!({"task":"Please help me inspect files", "load":true}),
            )],
        ]
        .concat(),
    );
    let result = &responses[1]["result"];
    assert_eq!(result["isError"], true);
    let envelope = &result["structuredContent"];
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["code"], "verified_skill_load_blocked");
    assert_eq!(
        envelope["error"]["details"]["reason"],
        "direct_selection_evidence_required"
    );
    assert_eq!(
        envelope["error"]["details"]["retrieval"]["matches"][0]["name"],
        "general-helper"
    );
    assert!(envelope["error"]["details"]["retrieval"]["loaded_skill"].is_null());
    assert!(!result.to_string().contains("PRIVATE_GENERIC_INSTRUCTIONS"));
}

fn workspace_skill(temp: &TempDir, root: &str, name: &str, extra: &str, body: &str) -> String {
    let dir = temp.path().join(root).join(name);
    fs::create_dir_all(&dir).unwrap();
    let bytes = format!("---\nname: {name}\ndescription: {name} workflow\n{extra}---\n{body}\n");
    fs::write(dir.join("SKILL.md"), &bytes).unwrap();
    bytes
}

fn workspace_cli(temp: &TempDir, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_skillroster"))
        .current_dir(temp.path())
        .arg("--home")
        .arg(temp.path().join("home"))
        .arg("--state-dir")
        .arg(temp.path().join("state"))
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "{} / {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn replay_find(argv: &[Value]) -> Value {
    let output = Command::new(argv[0].as_str().unwrap())
        .args(argv[1..].iter().map(|v| v.as_str().unwrap()))
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn alternating_project_and_user_finds_share_one_user_snapshot_across_cli_and_stdio() {
    let temp = fixture();
    let a = workspace_skill(
        &temp,
        "repo A/.agents/skills",
        "quartz",
        "",
        "Project A instructions",
    );
    let b = workspace_skill(
        &temp,
        "repo B/.claude/skills",
        "quartz",
        "",
        "Project B instructions",
    );
    let user = fs::read_to_string(temp.path().join("home/.codex/skills/review/SKILL.md")).unwrap();
    let snapshot = workspace_cli(&temp, &["scan"])["result"]["snapshot_id"].clone();
    let db = rusqlite::Connection::open(temp.path().join("state/skillroster.db")).unwrap();
    let saved = || {
        db.query_row("SELECT payload_json FROM scan_payloads", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
    };
    let original = saved();
    let mut requests = handshake();
    requests.push(request(2, "tools/list", json!({})));
    for (i, (repo, name, body, scope, agent)) in [
        (Some("repo A"), "quartz", &a, "project", "codex"),
        (Some("repo B"), "quartz", &b, "project", "claude-code"),
        (None, "review", &user, "user", "codex"),
    ]
    .iter()
    .enumerate()
    {
        let mut args = vec!["find", "--load"];
        let mut input = json!({"task":name, "load":true});
        if let Some(repo) = repo {
            args.extend(["--project", repo]);
            input["project_root"] = json!(temp.path().join(repo));
        }
        args.extend(["--", name]);
        let cli = workspace_cli(&temp, &args);
        let result = &cli["result"];
        assert_eq!(result["scan_performed"], false, "{cli}");
        assert_eq!(result["snapshot_id"], snapshot);
        assert_eq!(result["loaded_skill"]["content"]["text"], body.as_str());
        let attribution = &result["matches"][0]["provenance"];
        assert_eq!(attribution[0]["scope"], *scope, "{attribution}");
        assert_eq!(attribution[0]["agent"], *agent);
        let source = &result["loaded_skill"]["provenance"];
        assert_eq!(source, &attribution[0]);
        assert_eq!(source["path"], result["loaded_skill"]["content"]["path"]);
        let root = std::path::Path::new(source["root"].as_str().unwrap());
        assert!(
            root.canonicalize().unwrap().starts_with(
                temp.path()
                    .join(repo.unwrap_or("home"))
                    .canonicalize()
                    .unwrap()
            )
        );
        if repo.is_some() {
            // The agent can keep the original Chinese request and supply the known capability name.
            input["task"] = json!("请运行石英分析流程");
            input["hints"] = json!([name]);
        }
        requests.push(call(i as u64 + 3, "find_skill", input));
    }
    let responses = exchange(&temp, requests);
    assert!(
        responses[0]["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("project_root")
    );
    assert_eq!(
        responses[1]["result"]["tools"][0]["inputSchema"]["properties"]["project_root"]["type"],
        "string"
    );
    for (response, expected) in responses[2..].iter().zip([&a, &b, &user]) {
        let result = &response["result"]["structuredContent"]["result"];
        assert_eq!(
            result["loaded_skill"]["content"]["text"],
            expected.as_str(),
            "{response}"
        );
        assert_eq!(result["scan_performed"], false);
        assert_eq!(result["snapshot_id"], snapshot);
        assert_eq!(
            result["loaded_skill"]["verification"]["entrypoint_digest_matches_snapshot"],
            true
        );
    }
    let absent = workspace_cli(&temp, &["find", "--", "quartz"]);
    assert_eq!(absent["result"]["matches"], json!([]));
    assert_eq!(saved(), original);
    for (table, count) in [
        ("scans", 1),
        ("skills_fts", 1),
        ("reports", 0),
        ("plans", 0),
        ("receipts", 0),
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, usize>(0))
                .unwrap(),
            count,
            "{table}"
        );
    }
}

#[test]
fn project_and_user_name_collisions_require_a_verified_choice_and_replay_in_scope() {
    let temp = fixture();
    let repo = temp.path().join("repo");
    let project = workspace_skill(
        &temp,
        "repo/.claude/skills",
        "review",
        "",
        "PROJECT_INSTRUCTIONS",
    );
    let snapshot = workspace_cli(&temp, &["scan"])["result"]["snapshot_id"].clone();
    let blocked = workspace_cli(&temp, &["find", "--project", "repo", "--load", "review"]);
    assert_eq!(
        blocked["error"]["details"]["reason"], "same_name_variants_ambiguous",
        "{blocked}"
    );
    assert!(!blocked.to_string().contains("PROJECT_INSTRUCTIONS"));
    let found = workspace_cli(&temp, &["find", "--project", "repo", "review"]);
    let variants = found["result"]["matches"][0]["variants"]
        .as_array()
        .unwrap();
    assert_eq!(variants.len(), 2);
    let variant = variants
        .iter()
        .find(|v| v["provenance"][0]["scope"] == "project")
        .unwrap();
    let id = &variant["skill_id"];
    let scoped_args = json!({"task":"review", "project_root":repo, "require_snapshot":snapshot,
        "load":true, "variant_skill_id":id, "require_project_digest":found["result"]["project_overlay"]["digest"]});
    let load = |args| {
        exchange(
            &temp,
            [handshake(), vec![call(2, "find_skill", args)]].concat(),
        )[1]["result"]["structuredContent"]
            .clone()
    };
    for guard in ["require_snapshot", "require_project_digest"] {
        let mut missing_guard = scoped_args.clone();
        missing_guard.as_object_mut().unwrap().remove(guard);
        let refused = load(missing_guard);
        assert_eq!(refused["ok"], false, "{guard}: {refused}");
        assert!(refused["result"].is_null());
    }
    let loaded = load(scoped_args.clone());
    assert_eq!(
        loaded["result"]["loaded_skill"]["content"]["text"], project,
        "{loaded}"
    );
    assert_eq!(
        loaded["result"]["loaded_skill"]["governance"]["governable"],
        false
    );
    let action = found["suggested_actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|action| action["argv"].as_array().unwrap())
        .find(|argv| {
            argv.windows(2)
                .any(|p| p[0] == "--variant-skill-id" && p[1] == *id)
        })
        .unwrap();
    let replayed = replay_find(action);
    assert_eq!(
        replayed["result"]["loaded_skill"]["content"]["text"], project,
        "{replayed}"
    );
    workspace_skill(
        &temp,
        "repo/.claude/skills",
        "review",
        "",
        "CHANGED_PRIVATE_INSTRUCTIONS",
    );
    let drift = load(scoped_args);
    assert_eq!(drift["ok"], false, "{drift}");
    assert!(!drift.to_string().contains("CHANGED_PRIVATE_INSTRUCTIONS"));
}

#[test]
fn declared_identity_across_scopes_preserves_both_content_choices() {
    let temp = fixture();
    let declaration = "source: github:example/maps\nversion: v1\n";
    for (root, body) in [
        ("home/.codex/skills", "user recipe"),
        ("repo/.agents/skills", "project recipe"),
    ] {
        workspace_skill(&temp, root, "cartography", declaration, body);
    }
    workspace_cli(&temp, &["scan"]);
    let blocked = workspace_cli(
        &temp,
        &["find", "--project", "repo", "--load", "cartography"],
    );
    assert_eq!(
        blocked["error"]["code"], "declared_identity_content_ambiguous",
        "{blocked}"
    );
    let found = workspace_cli(&temp, &["find", "--project", "repo", "cartography"]);
    assert_eq!(
        found["result"]["matches"][0]["content_choice"]["content_group_count"], 2,
        "{found}"
    );
    let mut exact_bodies = Vec::new();
    for argv in found["suggested_actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["argv"].as_array().unwrap())
        .filter(|args| args.contains(&json!("--variant-placement-id")))
    {
        let replay = replay_find(argv);
        assert_eq!(replay["ok"], true, "{replay}");
        exact_bodies.push(
            replay["result"]["loaded_skill"]["content"]["text"]
                .as_str()
                .unwrap()
                .lines()
                .last()
                .unwrap()
                .to_owned(),
        );
    }
    exact_bodies.sort();
    assert_eq!(exact_bodies, ["project recipe", "user recipe"]);

    // One declared identity can contain different named capabilities.
    let entrypoint = temp.path().join("repo/.agents/skills/cartography/SKILL.md");
    let content = fs::read_to_string(&entrypoint)
        .unwrap()
        .replace("cartography", "navigation");
    fs::write(&entrypoint, content).unwrap();
    let found = workspace_cli(&temp, &["find", "--project", "repo", "navigation"]);
    let matched = &found["result"]["matches"][0];
    assert_eq!(matched["name"], "navigation");
    let sources = matched["provenance"].as_array().unwrap();
    assert_eq!(sources.len(), 1, "{matched}");
    assert_eq!(sources[0]["scope"], "project");
}

#[test]
fn project_load_honors_the_existing_entrypoint_transport_bound() {
    let temp = fixture();
    workspace_cli(&temp, &["scan"]);
    workspace_skill(
        &temp,
        "repo/.agents/skills",
        "atlas",
        "",
        &"x".repeat(140_000),
    );
    let blocked = workspace_cli(&temp, &["find", "--project", "repo", "--load", "atlas"]);
    assert_eq!(blocked["ok"], false);
    assert!(blocked["result"].is_null());
    assert_eq!(
        blocked["error"]["details"]["reason"], "entrypoint_exceeds_content_limit",
        "{blocked}"
    );
    assert!(!blocked.to_string().contains(&"x".repeat(500)));

    // An uninspectable package could conflict with an otherwise loadable user Skill.
    let entry = temp.path().join("repo/.agents/skills/atlas/SKILL.md");
    fs::File::create(entry)
        .unwrap()
        .set_len(2 * 1024 * 1024 + 1)
        .unwrap();
    let partial = workspace_cli(&temp, &["find", "--project", "repo", "--load", "review"]);
    assert_eq!(
        partial["error"]["code"], "find_project_overlay_incomplete",
        "{partial}"
    );
}

#[cfg(unix)]
#[test]
fn project_discovery_and_load_refuse_linked_roots_packages_and_entrypoints_outside_the_project() {
    use std::os::unix::fs::symlink;
    let temp = fixture();
    workspace_cli(&temp, &["scan"]);
    workspace_skill(
        &temp,
        "external/.agents/skills",
        "review",
        "",
        "PRIVATE_EXTERNAL_TEXT",
    );
    let outside = temp.path().join("external/.agents");
    for (repo, link, target) in [
        ("ancestor", ".agents", outside.clone()),
        ("root", ".agents/skills", outside.join("skills")),
        (
            "package",
            ".agents/skills/review",
            outside.join("skills/review"),
        ),
        (
            "entry",
            ".agents/skills/review/SKILL.md",
            outside.join("skills/review/SKILL.md"),
        ),
    ] {
        let link = temp.path().join(repo).join(link);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&target, &link).unwrap();
        let result = workspace_cli(&temp, &["find", "--project", repo, "--load", "review"]);
        assert_eq!(result["ok"], false, "{result}");
        assert!(!result.to_string().contains("PRIVATE_EXTERNAL_TEXT"));
    }
}

#[test]
fn identical_project_and_user_packages_share_an_identity_and_keep_both_sources() {
    let temp = fixture();
    let original = temp.path().join("home/.codex/skills/review/SKILL.md");
    let copy = temp.path().join("repo/.agents/skills/review");
    fs::create_dir_all(&copy).unwrap();
    fs::copy(&original, copy.join("SKILL.md")).unwrap();
    workspace_cli(&temp, &["scan"]);
    let user = workspace_cli(&temp, &["find", "review"]);
    let combined = workspace_cli(&temp, &["find", "--project", "repo", "--load", "review"]);
    assert_eq!(combined["ok"], true, "{combined}");
    let found = &combined["result"]["matches"][0];
    assert_eq!(found["skill_id"], user["result"]["matches"][0]["skill_id"]);
    assert_eq!(found["variant_count"], 1);
    let mut scopes = found["provenance"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source["scope"].as_str().unwrap())
        .collect::<Vec<_>>();
    scopes.sort();
    assert_eq!(scopes, ["project", "user"]);
}
