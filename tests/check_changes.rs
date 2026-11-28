use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    temp: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        fs::create_dir(temp.path().join("home")).unwrap();
        Self { temp }
    }

    fn home(&self, path: &str) -> std::path::PathBuf {
        self.temp.path().join("home").join(path)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_skillroster"));
        command
            .current_dir(self.temp.path())
            .arg("--home")
            .arg(self.home(""))
            .arg("--state-dir")
            .arg(self.temp.path().join("state"));
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.command().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
    }

    fn check(&self) -> Value {
        self.json(&["check", "--json"])
    }

    fn skill(&self, directory: &str, name: &str, body: &str) {
        write_skill(&self.home(directory), name, body);
    }

    fn inspect(&self) -> Value {
        let mut child = self
            .command()
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let frames = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"inspect_skills","arguments":{}}}),
        ];
        let mut stdin = child.stdin.take().unwrap();
        for frame in frames {
            writeln!(stdin, "{frame}").unwrap();
        }
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let response: Value = serde_json::from_str(
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .last()
                .unwrap(),
        )
        .unwrap();
        let envelope = &response["result"]["structuredContent"];
        assert_eq!(envelope["ok"], true, "{response}");
        envelope["result"].clone()
    }
}

fn write_skill(directory: &Path, name: &str, body: &str) {
    fs::create_dir_all(directory).unwrap();
    fs::write(
        directory.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Review changed files\n---\n{body}\n"),
    )
    .unwrap();
}

#[test]
fn check_reports_named_cross_agent_changes_and_reuses_the_comparison() {
    let fixture = Fixture::new();
    fixture.skill(".codex/skills/evolve", "evolve", "Alpha");
    fixture.skill(".claude/skills/remove", "remove", "Remove this");
    let first = fixture.check();
    assert_eq!(first["changes_since_previous"]["state"], "first_snapshot");

    fixture.skill(".codex/skills/evolve", "evolve", "Bravo");
    fs::remove_dir_all(fixture.home(".claude/skills/remove")).unwrap();
    fixture.skill(".codex/skills/shared-review", "shared-review", "Shared");
    fixture.skill(".claude/skills/shared-review", "shared-review", "Shared");
    fs::write(
        fixture.home(".codex/config.toml"),
        "[[skills.config]]\nname='evolve'\nenabled=false\n",
    )
    .unwrap();
    let current = fixture.check();
    let changes = &current["changes_since_previous"];
    assert_eq!(changes["state"], "compared", "{changes}");
    assert_eq!(changes["baseline_snapshot_id"], first["snapshot_id"]);
    assert_eq!(changes["counts"]["skills_added"], 1);
    assert_eq!(changes["counts"]["skills_removed"], 1);
    assert_eq!(changes["counts"]["placements_added"], 2);
    assert_eq!(changes["counts"]["placements_removed"], 1);
    assert_eq!(changes["counts"]["fingerprints_changed"], 1);
    assert_eq!(changes["counts"]["default_exposure_changed"], 1);
    assert_eq!(changes["default_exposure"], json!({"before":2, "after":2}));
    assert_eq!(changes["by_agent"]["codex"], json!({"before":1, "after":1}));
    assert_eq!(
        changes["by_agent"]["claude-code"],
        json!({"before":1, "after":1})
    );
    let examples = changes["examples"].as_array().unwrap();
    assert_eq!(examples.len(), 4);
    let added = examples
        .iter()
        .find(|example| {
            example["kinds"]
                .as_array()
                .unwrap()
                .contains(&json!("skill_added"))
        })
        .unwrap();
    assert_eq!(added["after"]["skill"]["name"], "shared-review");
    assert_eq!(
        added["after"]["skill"]["default_exposed_agents"],
        json!(["claude-code", "codex"])
    );
    let edited = examples
        .iter()
        .find(|example| {
            example["kinds"]
                .as_array()
                .unwrap()
                .contains(&json!("fingerprint_changed"))
        })
        .unwrap();
    assert_eq!(edited["before"]["skill"]["name"], "evolve");
    assert_ne!(
        edited["before"]["fingerprint"],
        edited["after"]["fingerprint"]
    );
    assert_eq!(fixture.check()["changes_since_previous"], *changes);
    let terminal = fixture.command().arg("check").output().unwrap();
    assert!(terminal.status.success());
    let terminal = String::from_utf8(terminal.stdout).unwrap();
    for expected in ["Since previous", "fingerprint change", "+ shared-review"] {
        assert!(terminal.contains(expected), "{terminal}");
    }
}

#[test]
fn check_counts_a_shared_content_update_once_across_two_agents() {
    let fixture = Fixture::new();
    let placements = [
        ".codex/skills/shared-review",
        ".claude/skills/shared-review",
    ];
    for placement in placements {
        fixture.skill(placement, "shared-review", "Original");
    }
    fixture.check();
    for placement in placements {
        fixture.skill(placement, "shared-review", "Updated");
    }
    let checked = fixture.check();
    let changes = &checked["changes_since_previous"];
    let counts = &changes["counts"];
    assert_eq!(changes["state"], "compared", "{changes}");
    assert_eq!(counts["skills_updated"], 1);
    assert_eq!(counts["fingerprints_changed"], 2);
    assert_eq!(counts["skills_added"], 0);
    assert_eq!(counts["skills_removed"], 0);
    assert_eq!(fixture.inspect()["changes_since_previous"], *changes);
    let terminal = fixture.command().arg("check").output().unwrap();
    assert!(terminal.status.success());
    let terminal = String::from_utf8(terminal.stdout).unwrap();
    for expected in ["1 Skill updated", "2 fingerprint changes"] {
        assert!(terminal.contains(expected), "{terminal}");
    }
}

#[test]
fn inspect_compares_against_the_last_non_deferred_snapshot_and_bounds_examples() {
    let fixture = Fixture::new();
    fixture.skill(".codex/skills/review", "review", "Keep this");
    let first = fixture.check();
    for index in 0..8 {
        let name = format!("added-{index}");
        fixture.skill(&format!(".codex/skills/{name}"), &name, &name);
        let find = fixture.json(&["find", "--refresh", "--json", "--", "review"]);
        assert_eq!(find["session_sampling_deferred"], true);
    }
    let inspected = fixture.inspect();
    let changes = &inspected["changes_since_previous"];
    assert_eq!(changes["state"], "compared", "{changes}");
    assert_eq!(changes["baseline_snapshot_id"], first["snapshot_id"]);
    assert_eq!(changes["counts"]["skills_added"], 8);
    assert_eq!(changes["counts"]["placements_added"], 8);
    assert_eq!(changes["examples"].as_array().unwrap().len(), 5);
    assert_eq!(changes["examples"][0]["after"]["skill"]["name"], "added-0");
    assert_eq!(changes["by_agent"]["codex"], json!({"before":1, "after":9}));
    assert_eq!(fixture.check()["changes_since_previous"], *changes);
}

#[test]
fn check_reports_scope_changes_and_incomplete_coverage_without_claiming_removals() {
    let fixture = Fixture::new();
    fixture.skill(".codex/skills/normal", "normal", "Keep this");
    fixture.check();
    let extra = fixture.temp.path().join("extra");
    write_skill(&extra.join("extra"), "extra", "Only in the selected root");
    let root = format!("codex={}", extra.display());
    let selected = fixture.json(&["--root", &root, "check", "--json"]);
    assert_eq!(selected["changes_since_previous"]["state"], "scope_changed");
    let unselected = fixture.check();
    assert_eq!(
        unselected["changes_since_previous"]["state"],
        "scope_changed"
    );

    let nested = fixture.home(".codex/skills/one/two/three/four/five/six");
    write_skill(&nested, "too-deep", "Exceeds the Skill discovery depth");
    let bounded = fixture.check();
    assert_eq!(
        bounded["changes_since_previous"]["state"],
        "incomplete_coverage"
    );
    assert!(bounded["changes_since_previous"]["counts"].is_null());
    fs::remove_dir_all(fixture.home(".codex/skills/one")).unwrap();
    let after = fixture.check();
    assert_eq!(
        after["changes_since_previous"]["state"],
        "incomplete_coverage"
    );
}

#[cfg(unix)]
#[test]
fn check_reports_introduced_and_cleared_broken_and_escaping_links() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let root = fixture.home(".codex/skills");
    let first = fixture.check();
    fs::create_dir_all(&root).unwrap();
    let outside = fixture.temp.path().join("outside");
    write_skill(&outside, "outside", "The external contents stay unread");
    symlink("missing", root.join("broken")).unwrap();
    symlink(&outside, root.join("escaping")).unwrap();
    let introduced = fixture.check();
    let changes = &introduced["changes_since_previous"];
    assert_eq!(
        changes["baseline_snapshot_id"], first["snapshot_id"],
        "{changes}"
    );
    assert_eq!(changes["counts"]["broken_links_introduced"], 1);
    assert_eq!(changes["counts"]["escaping_links_introduced"], 1);
    assert_eq!(changes["counts"]["skills_added"], 0);
    assert_eq!(changes["counts"]["placements_added"], 2);
    fs::remove_file(root.join("escaping")).unwrap();
    fixture.skill(
        ".codex/skills/missing",
        "missing",
        "Repairs the previous broken link",
    );
    let cleared = fixture.check();
    let changes = &cleared["changes_since_previous"];
    assert_eq!(changes["counts"]["broken_links_cleared"], 1, "{changes}");
    assert_eq!(changes["counts"]["escaping_links_cleared"], 1);
    assert_eq!(changes["counts"]["skills_removed"], 0);
}

#[test]
fn change_examples_use_the_name_observed_at_each_changed_placement() {
    let fixture = Fixture::new();
    fixture.check();
    for (root, name) in [(".codex", "writer"), (".claude", "editor")] {
        let dir = fixture.home(root).join("skills").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\nsource: example/words\nversion: v1\n---\n{name}\n"),
        )
        .unwrap();
    }
    let checked = fixture.check();
    let summary = &checked["changes_since_previous"];
    assert_eq!(summary["counts"]["skills_added"], 1);
    let mut names = summary["examples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|example| example["after"]["skill"]["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["editor", "writer"]);
}

#[test]
fn named_groups_survive_compact_findings_and_legacy_report_backfill() {
    let fixture = Fixture::new();
    for (agent, body) in [("codex", "FORK_LEFT_BODY"), ("claude", "FORK_RIGHT_BODY")] {
        fixture.skill(&format!(".{agent}/skills/fork"), "fork", body);
        fixture.skill(&format!(".{agent}/skills/copy"), "copy", "DUPLICATE_BODY");
    }
    for n in 0..53 {
        let name = format!("skill-{n:02}");
        fixture.skill(&format!(".codex/skills/{name}"), &name, &name);
    }
    #[cfg(unix)]
    {
        let external = fixture.temp.path().join("external");
        write_skill(&external, "external", "EXTERNAL_BODY");
        std::os::unix::fs::symlink(external, fixture.home(".codex/skills/external")).unwrap();
    }
    let first = fixture.check();
    let review = &first["group_review"];
    assert_eq!(review["same_name_group_count"], 1);
    assert_eq!(review["exact_duplicate_group_count"], 1);
    assert_eq!(review["truncated"], false);
    assert_eq!(review["items"][0]["name"], "fork");
    assert_eq!(
        review["items"][0]["affected_agents"],
        json!(["claude-code", "codex"])
    );
    assert_eq!(review["items"][0]["difference_scope"], "entrypoint_content");
    assert_eq!(review["items"][1]["name"], "copy");
    assert_eq!(review["items"][1]["physical_source_count"], 2);
    assert_eq!(review["items"][1]["placement_count"], 2);
    let detail = review["items"][0]["detail_argv"].as_array().unwrap();
    assert_eq!(detail[0], env!("CARGO_BIN_EXE_skillroster"));
    assert!(detail.contains(&json!(fixture.home(""))));
    assert_eq!(detail[detail.len() - 1], review["items"][0]["finding_id"]);
    assert!(!first.to_string().contains("FORK_LEFT_BODY"));
    assert!(!first.to_string().contains("DUPLICATE_BODY"));

    let db = rusqlite::Connection::open(fixture.temp.path().join("state/skillroster.db")).unwrap();
    let count_scans = || {
        db.query_row("SELECT count(*) FROM scans", [], |row| {
            row.get::<_, usize>(0)
        })
        .unwrap()
    };
    let before_scans = count_scans();
    db.execute(
        "UPDATE reports SET summary_json = json_remove(summary_json, '$.group_review')",
        [],
    )
    .unwrap();
    let second = fixture.inspect();
    assert_eq!(second["scan_performed"], false);
    for key in [
        "snapshot_id",
        "report_id",
        "group_review",
        "changes_since_previous",
    ] {
        assert_eq!(first[key], second[key], "{key}");
    }
    assert_eq!(fixture.check(), second);
    assert_eq!(count_scans(), before_scans);
    let persisted: String = db
        .query_row(
            "SELECT json_type(summary_json, '$.group_review') FROM reports",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(persisted, "object");

    for width in ["60", "80", "120"] {
        let render = fixture
            .command()
            .args(["check"])
            .env("NO_COLOR", "1")
            .env("COLUMNS", width)
            .output()
            .unwrap();
        assert!(render.status.success());
        let render = String::from_utf8(render.stdout).unwrap();
        assert!(!render.contains('\x1b'));
        assert!(
            render.find("Since previous").unwrap() < render.find("Skill groups").unwrap(),
            "{render}"
        );
        for item in [
            "fork",
            "copy",
            "SKILL.md differs",
            "plan available",
            "Next:",
            "--finding",
        ] {
            assert!(render.contains(item), "{width} columns: {render}");
        }
        #[cfg(unix)]
        {
            let (_, command) = render.split_once("Next:").unwrap();
            let output = Command::new("sh")
                .args(["-c", &format!("{} --json", command.trim())])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let opened: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(opened["result"]["id"], review["items"][0]["finding_id"]);
        }
        #[cfg(unix)]
        assert!(
            render.contains("External") || render.contains("external"),
            "{render}"
        );
        assert!(
            render
                .lines()
                .all(|line| line.chars().count() <= width.parse().unwrap()),
            "{width} columns: {render}"
        );
    }
}

#[test]
fn group_review_is_empty_without_groups() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.check()["group_review"],
        json!({
            "same_name_group_count": 0, "exact_duplicate_group_count": 0, "truncated": false, "items": []
        })
    );
}

fn finding_id<'a>(result: &'a Value, name: &str) -> &'a str {
    result["group_review"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == name)
        .unwrap_or_else(|| panic!("missing group {name} in {result}"))["finding_id"]
        .as_str()
        .unwrap()
}

fn placement_ids(detail: &Value) -> Vec<&str> {
    detail["resolution"]["variants"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|variant| variant["observations"].as_array().unwrap())
        .map(|placement| placement["placement_id"].as_str().unwrap())
        .collect()
}

fn fork(fixture: &Fixture, name: &str, left: &str, right: &str) {
    fixture.skill(&format!(".codex/skills/{name}"), name, left);
    fixture.skill(&format!(".claude/skills/{name}"), name, right);
}

#[test]
fn report_compares_only_explicit_placement_bytes_and_numbers_each_side() {
    let fixture = Fixture::new();
    fork(
        &fixture,
        "fork",
        "LEFT_PRIVATE\nstable\nremove me",
        "RIGHT_PRIVATE\nstable\nadd me",
    );
    let check = fixture.check();
    let id = finding_id(&check, "fork");
    let detail = fixture.json(&["report", "--finding", id, "--json"]);
    assert!(!detail.to_string().contains("LEFT_PRIVATE"));
    assert!(!detail.to_string().contains("RIGHT_PRIVATE"));
    let argv = detail["resolution"]["diff_argv"].as_array().unwrap();
    let left = argv[argv.len() - 2].as_str().unwrap();
    let right = argv[argv.len() - 1].as_str().unwrap();
    let compared = fixture.json(&["report", "--finding", id, "--diff", left, right, "--json"]);
    let diff = &compared["entrypoint_diff"];
    assert_eq!(diff["left_placement_id"], left);
    assert_eq!(diff["right_placement_id"], right);
    let swapped = fixture.json(&["report", "--finding", id, "--diff", right, left, "--json"]);
    let reverse = &swapped["entrypoint_diff"];
    assert_eq!(reverse["left"], diff["right"]);
    assert_eq!(reverse["right"], diff["left"]);
    assert_eq!(reverse["left_placement_id"], right);
    assert_eq!(reverse["right_placement_id"], left);
    for side in ["left", "right"] {
        let expected = if diff[side]["agent"] == "codex" {
            fixture.home(".codex/skills/fork/SKILL.md")
        } else {
            assert_eq!(diff[side]["agent"], "claude-code");
            fixture.home(".claude/skills/fork/SKILL.md")
        };
        let entrypoint = diff[side]["entrypoint"].as_str().unwrap();
        assert_eq!(Path::new(entrypoint), expected);
    }
    for line in reverse["hunks"][0]["lines"].as_array().unwrap() {
        let forward = diff["hunks"][0]["lines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|forward| forward["text"] == line["text"])
            .unwrap();
        assert_ne!(line["marker"], forward["marker"]);
    }
    assert_eq!(diff["state"], "entrypoint_content");
    assert_eq!(diff["truncated"], false);
    assert_eq!(diff["hunks"][0]["left_start_line"], 5);
    assert_eq!(diff["hunks"][1]["right_start_line"], 7);
    assert_eq!(diff["hunks"][0]["lines"][0]["marker"], "-");
    assert_eq!(diff["hunks"][0]["lines"][1]["marker"], "+");
    let changed = diff["hunks"][0]["lines"].to_string();
    assert!(changed.contains("LEFT_PRIVATE") && changed.contains("RIGHT_PRIVATE"));
    let output = fixture
        .command()
        .args(["report", "--finding", id, "--diff", left, right])
        .output()
        .unwrap();
    assert!(output.status.success());
    let human = String::from_utf8(output.stdout).unwrap();
    assert!(
        human.contains("-    5") && human.contains("+    5"),
        "{human}"
    );
    assert!(!human.contains("Review changed files"), "{human}");
}

#[test]
fn report_identifies_supporting_file_differences_and_never_chooses_from_three_variants() {
    let fixture = Fixture::new();
    fork(&fixture, "fork", "SAME_PRIVATE_BODY", "SAME_PRIVATE_BODY");
    for (agent, support) in [("codex", "a"), ("claude", "b")] {
        fs::write(
            fixture.home(&format!(".{agent}/skills/fork/guide.txt")),
            support,
        )
        .unwrap();
    }
    let check = fixture.check();
    let group = &check["group_review"]["items"][0];
    assert_eq!(group["difference_scope"], "supporting_package_files");
    assert_eq!(
        group["entrypoint_comparison"]["state"],
        "identical_across_variants"
    );
    let id = finding_id(&check, "fork");
    let detail = fixture.json(&["report", "--finding", id, "--json"]);
    assert!(detail["resolution"]["diff_argv"].is_null());
    let ids = placement_ids(&detail);
    let args = ["report", "--finding", id, "--diff", ids[0], ids[1]];
    let diff = fixture.json(&[args.as_slice(), &["--json"]].concat());
    assert_eq!(diff["entrypoint_diff"]["state"], "supporting_package_files");
    assert_eq!(diff["entrypoint_diff"]["hunks"], json!([]));
    assert!(!diff.to_string().contains("SAME_PRIVATE_BODY"));
    let human = fixture.command().args(args).output().unwrap();
    assert!(
        String::from_utf8(human.stdout)
            .unwrap()
            .contains("supporting files differ")
    );

    fixture.skill(".agents/skills/fork", "fork", "THIRD_PRIVATE_BODY");
    let check = fixture.check();
    let id = finding_id(&check, "fork");
    let detail = fixture.json(&["report", "--finding", id, "--json"]);
    assert_eq!(detail["resolution"]["variant_count"], 3);
    assert!(detail["resolution"]["diff_argv"].is_null());
    let human = fixture
        .command()
        .args(["report", "--finding", id])
        .output()
        .unwrap();
    let human = String::from_utf8(human.stdout).unwrap();
    for placement in placement_ids(&detail) {
        assert!(human.contains(placement), "{human}");
    }
    assert!(!human.contains("--diff"), "{human}");
}

fn assert_diff_refuses(fixture: &Fixture, id: &str, left: &str, right: &str, message: &str) {
    for json_mode in [false, true] {
        let mut command = fixture.command();
        command.args(["report", "--finding", id, "--diff", left, right]);
        if json_mode {
            command.arg("--json");
        }
        let output = command.output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        let output = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert!(output.contains(message), "{output}");
        for private in [
            "LEFT_PRIVATE",
            "RIGHT_PRIVATE",
            "EXTERNAL_PRIVATE",
            "entrypoint_diff",
        ] {
            assert!(!output.contains(private), "{output}");
        }
    }
}

#[test]
fn report_refuses_cross_group_drift_unreadable_and_oversized_placement_content() {
    let fixture = Fixture::new();
    fork(&fixture, "fork", "LEFT_PRIVATE", "RIGHT_PRIVATE");
    fork(&fixture, "other", "Other a", "Other b");
    let review = fixture.check();
    let id = finding_id(&review, "fork");
    let detail = fixture.json(&["report", "--finding", id, "--json"]);
    let other = fixture.json(&[
        "report",
        "--finding",
        finding_id(&review, "other"),
        "--json",
    ]);
    let [left, right] = placement_ids(&detail).try_into().unwrap();
    assert_diff_refuses(
        &fixture,
        id,
        left,
        placement_ids(&other)[0],
        "does not belong",
    );
    let right_path = detail["resolution"]["variants"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|variant| variant["observations"].as_array().unwrap())
        .find(|placement| placement["placement_id"] == right)
        .unwrap()["path"]
        .as_str()
        .unwrap();
    let right_path = Path::new(right_path);
    let before = fs::read(right_path).unwrap();
    fs::write(
        right_path.parent().unwrap().join("drift.txt"),
        "package drift",
    )
    .unwrap();
    assert_diff_refuses(&fixture, id, left, right, "package_identity_drift");
    fs::remove_file(right_path.parent().unwrap().join("drift.txt")).unwrap();
    fs::write(right_path, "changed entrypoint").unwrap();
    assert_diff_refuses(&fixture, id, left, right, "entrypoint_content_drift");
    fs::write(right_path, vec![b'x'; 128 * 1024 + 1]).unwrap();
    assert_diff_refuses(
        &fixture,
        id,
        left,
        right,
        "entrypoint_exceeds_content_limit",
    );
    fs::remove_file(right_path).unwrap();
    assert_diff_refuses(&fixture, id, left, right, "entrypoint_unreadable");
    #[cfg(unix)]
    {
        let outside = fixture.temp.path().join("external.md");
        fs::write(&outside, "EXTERNAL_PRIVATE").unwrap();
        std::os::unix::fs::symlink(outside, right_path).unwrap();
        assert_diff_refuses(
            &fixture,
            id,
            left,
            right,
            "entrypoint_escapes_approved_roots",
        );
        fs::remove_file(right_path).unwrap();
    }
    fs::write(right_path, before).unwrap();
}

#[test]
fn report_diff_enforces_each_transport_limit() {
    for (left, right, max_hunks, max_lines) in [
        (
            (0..5)
                .map(|i| format!("left {i}\nanchor {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
            (0..5)
                .map(|i| format!("right {i}\nanchor {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
            3,
            6,
        ),
        ("left\n".repeat(50), "right\n".repeat(50), 1, 40),
        (
            "a".repeat(3800) + "\n" + &"b".repeat(3800),
            "c".repeat(3800),
            1,
            2,
        ),
    ] {
        let fixture = Fixture::new();
        fork(&fixture, "fork", &left, &right);
        let check = fixture.check();
        let id = finding_id(&check, "fork");
        let detail = fixture.json(&["report", "--finding", id, "--json"]);
        let ids = placement_ids(&detail);
        let result = fixture.json(&[
            "report",
            "--finding",
            id,
            "--diff",
            ids[0],
            ids[1],
            "--json",
        ]);
        let diff = &result["entrypoint_diff"];
        assert_eq!(diff["truncated"], true);
        let hunks = diff["hunks"].as_array().unwrap();
        assert_eq!(hunks.len(), max_hunks);
        assert_eq!(
            hunks
                .iter()
                .map(|hunk| hunk["lines"].as_array().unwrap().len())
                .sum::<usize>(),
            max_lines
        );
        let mut preview = diff.as_object().unwrap().clone();
        preview.remove("left");
        preview.remove("right");
        assert!(serde_json::to_vec(&preview).unwrap().len() <= 8 * 1024);
    }
}

#[test]
fn report_and_plan_options_require_an_unambiguous_selector() {
    let fixture = Fixture::new();
    for args in [
        vec![
            "report",
            "--routing-overlap",
            "report",
            "1",
            "--finding",
            "id",
        ],
        vec!["report", "--routing-overlap", "report", "1", "--summary"],
        vec!["report", "--routing-overlap", "report", "1", "--findings"],
        vec!["report", "--routing-overlap", "report", "1", "--full"],
        vec!["report", "--routing-overlap", "report", "1", "--limit", "1"],
        vec![
            "report",
            "--routing-overlap",
            "report",
            "1",
            "--offset",
            "0",
        ],
        vec!["report", "--diff", "one", "two"],
        vec!["report", "--finding", "id", "--diff", "one"],
        vec![
            "report",
            "--finding",
            "id",
            "--diff",
            "one",
            "two",
            "--full",
        ],
        vec![
            "report",
            "--finding",
            "id",
            "--diff",
            "one",
            "two",
            "--findings",
        ],
        vec!["plan", "--keep-placement", "one"],
        vec![
            "plan",
            "--finding",
            "id",
            "--keep-placement",
            "one",
            "--core-limit",
            "10",
        ],
        vec![
            "plan",
            "--finding",
            "id",
            "--keep-placement",
            "one",
            "--adopt-shared",
        ],
        vec![
            "plan",
            "--finding",
            "id",
            "--keep-placement",
            "one",
            "--show",
            "other",
        ],
        vec![
            "plan",
            "--finding",
            "id",
            "--keep-placement",
            "one",
            "--stdin",
        ],
    ] {
        let output = fixture.command().args(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    }
    assert!(!fixture.temp.path().join("state").exists());
}

#[test]
fn keep_placement_rejects_provider_managed_duplicates() {
    let fixture = Fixture::new();
    let plugin = ".codex/plugins/cache/market/reviewer";
    fixture.skill(&format!("{plugin}/1.0/skills/review"), "review", "same");
    fixture.skill(".claude/skills/review", "review", "same");
    fs::write(
        fixture.home(&format!("{plugin}/.codex-remote-plugin-install.json")),
        r#"{"schema_version":1,"remote_plugin_id":"reviewer_market"}"#,
    )
    .unwrap();
    assert_readonly_duplicate_refused(&fixture, "provider_read_only");
}

#[cfg(unix)]
#[test]
fn keep_placement_rejects_shared_duplicates() {
    let fixture = Fixture::new();
    fixture.skill(".agents_skills/review", "review", "same");
    fixture.skill(".claude/skills/review", "review", "same");
    for agent in [".codex", ".agents"] {
        fs::create_dir_all(fixture.home(agent)).unwrap();
        std::os::unix::fs::symlink(
            "../.agents_skills",
            fixture.home(&format!("{agent}/skills")),
        )
        .unwrap();
    }
    assert_readonly_duplicate_refused(&fixture, "shared_read_only");
}

fn assert_readonly_duplicate_refused(fixture: &Fixture, scope: &str) {
    let check = fixture.check();
    let id = finding_id(&check, "review");
    assert_eq!(
        check["group_review"]["items"][0]["actionability"],
        "blocked"
    );
    let detail = fixture.json(&["report", "--finding", id, "--full", "--json"]);
    assert_eq!(detail["planning"]["supported"], false);
    assert!(
        detail["planning"]["mutation_scopes"]
            .as_array()
            .unwrap()
            .contains(&json!(scope))
    );
    assert!(detail["planning"]["keep_placement_choices"].is_null());
    let placement = detail["affected_placement_ids"][0].as_str().unwrap();
    let output = fixture
        .command()
        .args([
            "plan",
            "--finding",
            id,
            "--keep-placement",
            placement,
            "--json",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stdout).unwrap().contains(scope));
    assert_eq!(fixture.json(&["status", "--json"])["pending_plan_count"], 0);
}

#[cfg(unix)]
#[test]
fn keep_placement_refuses_a_link_and_a_non_duplicate_finding() {
    let fixture = Fixture::new();
    fork(&fixture, "fork", "one", "two");
    fork(&fixture, "repeat", "same", "same");
    std::os::unix::fs::symlink("repeat", fixture.home(".codex/skills/alias")).unwrap();
    let check = fixture.check();
    let id = finding_id(&check, "repeat");
    let group = &check["group_review"]["items"][1];
    assert_eq!(group["physical_source_count"], 2);
    assert_eq!(group["placement_count"], 3);
    let detail = fixture.json(&["report", "--finding", id, "--full", "--json"]);
    let choices = detail["planning"]["keep_placement_choices"]
        .as_array()
        .unwrap();
    assert_eq!(choices.len(), 2);
    let alias_id = detail["affected_placement_ids"]
        .as_array()
        .unwrap()
        .iter()
        .find(|id| choices.iter().all(|choice| choice["placement_id"] != **id))
        .unwrap()
        .as_str()
        .unwrap();
    let fork_id = finding_id(&check, "fork");
    for (finding, placement, message) in [
        (id, alias_id, "owned real directory"),
        (
            fork_id,
            choices[0]["placement_id"].as_str().unwrap(),
            "not an exact-duplicate Finding",
        ),
    ] {
        let output = fixture
            .command()
            .args([
                "plan",
                "--finding",
                finding,
                "--keep-placement",
                placement,
                "--json",
            ])
            .output()
            .unwrap();
        assert!(!output.status.success());
        let out = String::from_utf8(output.stdout).unwrap();
        assert!(out.contains(message), "{out}");
    }
    assert_eq!(fixture.json(&["status", "--json"])["pending_plan_count"], 0);
}

#[test]
fn keep_placement_rejects_an_exact_subset_of_a_declared_skill() {
    let fixture = Fixture::new();
    for (directory, body) in [("a", "same"), ("b", "same"), ("c", "different")] {
        let package = fixture.home(&format!(".codex/skills/{directory}"));
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("SKILL.md"),
            format!("---\nname: review\ndescription: Review\nsource: example/review\nversion: '1.0'\n---\n{body}\n"),
        ).unwrap();
    }
    let check = fixture.check();
    let id = finding_id(&check, "review");
    let group = &check["group_review"]["items"][0];
    assert_eq!(group["physical_source_count"], 2);
    assert_eq!(group["actionability"], "blocked");
    let detail = fixture.json(&["report", "--finding", id, "--full", "--json"]);
    let placement = detail["affected_placement_ids"][0].as_str().unwrap();
    let output = fixture
        .command()
        .args([
            "plan",
            "--finding",
            id,
            "--keep-placement",
            placement,
            "--json",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let out = String::from_utf8(output.stdout).unwrap();
    assert!(out.contains("does not cover every placement"), "{out}");
    assert_eq!(fixture.json(&["status", "--json"])["pending_plan_count"], 0);
}

#[test]
fn routing_overlap_drilldowns_bind_the_report_and_reuse_the_backfilled_ranking() {
    let fixture = Fixture::new();
    let shared = "sequence graph render flowchart topology schema export layout legend arrow node edge swimlane blueprint";
    for name in ["outline", "sketch", "map", "visualize"] {
        let directory = fixture.home(&format!(".codex/skills/{name}"));
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Draw architecture diagrams\ntriggers: [draw]\n---\n{shared}\n"),
        )
        .unwrap();
    }
    let first = fixture.check();
    for args in [
        ["report", "--summary", "--json"],
        ["report", "--full", "--json"],
    ] {
        assert!(
            fixture
                .json(&args)
                .get("co_exposed_routing_overlap")
                .is_none()
        );
    }
    let overlap = &first["co_exposed_routing_overlap"];
    assert_eq!(overlap["candidate_count"], 6);
    assert_eq!(overlap["returned_count"], 3);
    assert_eq!(overlap["truncated"], true);
    assert_eq!(overlap["items"][0]["basis"]["intersection_count"], 20);
    assert_eq!(overlap["items"][0]["basis"]["union_count"], 22);
    let cached_wire = fixture
        .command()
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert!(cached_wire.status.success());
    assert!(
        String::from_utf8(cached_wire.stdout)
            .unwrap()
            .contains("\"score\":0.9090909090909091")
    );

    let replay = |item: &Value| {
        let argv = item["detail_argv"].as_array().unwrap();
        assert!(argv.contains(&json!(fixture.home(""))));
        assert!(argv.contains(&json!(fixture.temp.path().join("state"))));
        let output = Command::new(argv[0].as_str().unwrap())
            .args(argv[1..].iter().map(|arg| arg.as_str().unwrap()))
            .arg("--json")
            .current_dir(fixture.temp.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let detail: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(detail["suggested_actions"].as_array().unwrap().is_empty());
        let detail = &detail["result"];
        assert_eq!(detail["report_id"], first["report_id"]);
        assert_eq!(detail["snapshot_id"], first["snapshot_id"]);
        assert_eq!(detail["files_changed"], false);
        let pair = &detail["pair"];
        for key in ["rank", "common_agents", "basis", "detail_argv"] {
            assert_eq!(pair[key], item[key]);
        }
        for key in ["left", "right"] {
            for (field, value) in item[key].as_object().unwrap() {
                assert_eq!(pair[key][field], *value);
            }
            assert_eq!(pair[key]["description"], "Draw architecture diagrams");
            assert_eq!(pair[key]["triggers"], json!(["draw"]));
            assert_eq!(
                pair[key]["exposure_by_agent"],
                json!([{"agent":"codex","basis":["on"]}])
            );
        }
        assert!(
            pair["basis"]["shared_terms"]
                .as_array()
                .unwrap()
                .contains(&json!("topology"))
        );
    };
    for item in overlap["items"].as_array().unwrap() {
        replay(item);
    }
    let report_id = first["report_id"].as_str().unwrap();
    for (id, rank, message) in [
        (report_id, "4", "out of range"),
        (report_id, "0", "positive integer"),
        (
            "report_01K00000000000000000000000",
            "1",
            "does not exist or is no longer retained",
        ),
    ] {
        let bad = fixture
            .command()
            .args(["report", "--routing-overlap", id, rank, "--json"])
            .output()
            .unwrap();
        assert!(!bad.status.success());
        assert!(String::from_utf8(bad.stdout).unwrap().contains(message));
    }

    let db = rusqlite::Connection::open(fixture.temp.path().join("state/skillroster.db")).unwrap();
    let counts = || {
        db.query_row("SELECT (SELECT count(*) FROM scans), (SELECT count(*) FROM reports), (SELECT count(*) FROM findings)", [], |row| {
            Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?, row.get::<_, u64>(2)?))
        }).unwrap()
    };
    let before = counts();
    db.execute(
        "UPDATE reports SET summary_json = json_remove(summary_json, '$.co_exposed_routing_overlap') WHERE id = ?1",
        [report_id],
    ).unwrap();
    let mcp = fixture.inspect();
    assert_eq!(mcp["scan_performed"], false);
    for key in [
        "snapshot_id",
        "report_id",
        "findings",
        "semantic_overlap_candidates",
        "co_exposed_routing_overlap",
    ] {
        assert_eq!(mcp[key], first[key], "{key}");
    }
    assert_eq!(counts(), before);
    let persisted: String = db.query_row(
        "SELECT json_type(summary_json, '$.co_exposed_routing_overlap') FROM reports WHERE id = ?1",
        [report_id],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(persisted, "object");

    // Make re-pairing observably wrong and rewriting the cached result fail.
    // The Snapshot input has already been indexed, and its disk metadata stays the same.
    db.execute(
        "CREATE TEMP TABLE original_bodies AS SELECT * FROM skill_bodies",
        [],
    )
    .unwrap();
    db.execute("UPDATE skill_bodies SET normalized_text = ''", [])
        .unwrap();
    db.execute_batch(
        "CREATE TRIGGER prevent_report_rewrite BEFORE UPDATE OF summary_json ON reports
         BEGIN SELECT RAISE(ABORT, 'cached Report was rewritten'); END;",
    )
    .unwrap();
    assert_eq!(fixture.check(), mcp);
    db.execute_batch(
        "DROP TRIGGER prevent_report_rewrite;
         UPDATE skill_bodies SET normalized_text = (SELECT normalized_text FROM original_bodies WHERE original_bodies.digest = skill_bodies.digest);
         DROP TABLE original_bodies;",
    ).unwrap();

    fixture.skill(".codex/skills/new", "new", shared);
    let newer = fixture.check();
    assert_ne!(newer["report_id"], first["report_id"]);
    assert_ne!(newer["snapshot_id"], first["snapshot_id"]);
    db.execute(
        "UPDATE reports SET summary_json = json_remove(summary_json, '$.co_exposed_routing_overlap') WHERE id = ?1",
        [report_id],
    ).unwrap();
    fs::write(
        fixture.home(".codex/config.toml"),
        "# Live configuration drift
",
    )
    .unwrap();
    replay(&overlap["items"][0]);

    db.execute("DELETE FROM skill_bodies", []).unwrap();
    for item in overlap["items"].as_array().unwrap() {
        replay(item);
    }
}
