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
