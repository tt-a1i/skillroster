use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    home: PathBuf,
    state: PathBuf,
    codex: PathBuf,
    claude: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        let state = temp.path().join("state");
        let codex = home.join(".codex/skills/shared");
        let claude = home.join(".claude/skills/shared");
        for p in [&codex, &claude] {
            fs::create_dir_all(p.join("references")).unwrap();
            fs::write(
                p.join("SKILL.md"),
                "---\nname: shared\ndescription: shared fixture\n---\nbody\n",
            )
            .unwrap();
            fs::write(p.join("references/guide.txt"), "original support\n").unwrap();
        }
        fs::write(home.join("sentinel"), "preserve\n").unwrap();
        Self {
            _temp: temp,
            home,
            state,
            codex,
            claude,
        }
    }
    fn call(&self, args: &[&str], input: Option<&Value>) -> (bool, Value) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_skillroster"))
            .arg("--home")
            .arg(&self.home)
            .arg("--state-dir")
            .arg(&self.state)
            .arg("--json")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(v) = input {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(v.to_string().as_bytes())
                .unwrap();
        }
        let out = child.wait_with_output().unwrap();
        (
            out.status.success(),
            serde_json::from_slice(&out.stdout).unwrap(),
        )
    }
    fn ok(&self, args: &[&str], input: Option<&Value>) -> Value {
        let (ok, v) = self.call(args, input);
        assert!(ok, "{v}");
        v
    }
    fn request(&self, state_name: &str, raw: bool) -> Value {
        self.ok(&["scan", "--summary"], None);
        let list = self.ok(&["report", "--findings", "--category", "overlap"], None);
        let id = list["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["kind"] == "exact_duplicate_placements")
            .unwrap()["id"]
            .as_str()
            .unwrap();
        let d = self.ok(&["report", "--finding", id, "--full"], None);
        let result = &d["result"];
        let p = &result["planning"];
        let canonical = p["canonical_candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["agent"] == "codex")
            .unwrap()["placement_id"]
            .clone();
        if raw {
            json!({"schema_version":1,"scan_id":p["snapshot_id"],"evidence_ids":[result["primary_evidence_id"]],"library_changes":[{"skill_id":result["affected_skill_ids"][0],"canonical_placement_id":canonical,"placement_ids":result["affected_placement_ids"],"requested_state":state_name}]})
        } else {
            json!({"schema_version":1,"finding_library_changes":[{"finding_id":id,"canonical_placement_id":canonical,"requested_state":state_name}]})
        }
    }
    fn pending(&self) -> u64 {
        self.ok(&["status"], None)["result"]["pending_plan_count"]
            .as_u64()
            .expect("pending Plan count")
    }
    fn edit(&self, path: &Path) {
        let mut s = fs::read_to_string(path).unwrap();
        s.push_str("user edit\n");
        fs::write(path, s).unwrap();
    }
    fn tree(&self) -> Vec<(PathBuf, &'static str, Vec<u8>)> {
        fn walk(p: &Path, out: &mut Vec<(PathBuf, &'static str, Vec<u8>)>) {
            for e in fs::read_dir(p).unwrap() {
                let p = e.unwrap().path();
                let m = fs::symlink_metadata(&p).unwrap();
                if m.is_symlink() {
                    out.push((
                        p.clone(),
                        "symlink",
                        fs::read_link(&p)
                            .unwrap()
                            .as_os_str()
                            .as_encoded_bytes()
                            .to_vec(),
                    ));
                } else if m.is_dir() {
                    out.push((p.clone(), "directory", Vec::new()));
                    walk(&p, out);
                } else {
                    out.push((p.clone(), "file", fs::read(&p).unwrap()));
                }
            }
        }
        let mut out = vec![];
        walk(&self.home, &mut out);
        out.sort();
        out
    }
    fn assert_rescan(&self, v: &Value, entrypoint: &Path, changed: bool) {
        assert_eq!(v["error"]["code"], "library_content_rescan_required");
        assert_eq!(
            v["error"]["details"]["reason"],
            if changed {
                "snapshot_package_content_changed"
            } else {
                "snapshot_package_identity_unavailable"
            }
        );
        assert_eq!(v["error"]["retryable"], true);
        assert_eq!(v["error"]["details"]["next_action"], "scan");
        assert_eq!(v["error"]["details"]["retry_after"], "fresh_scan");
        let expected = v["error"]["details"]["expected_digest"].as_str().unwrap();
        assert!(!expected.is_empty());
        if changed {
            let actual = v["error"]["details"]["actual_digest"].as_str().unwrap();
            assert!(!actual.is_empty());
            assert_ne!(expected, actual);
        } else {
            assert!(v["error"]["details"]["actual_digest"].is_null());
        }
        assert!(
            v["error"]["paths"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| std::path::Path::new(value.as_str().unwrap()) == entrypoint)
        );
        for field in ["snapshot_id", "skill_id", "placement_id"] {
            let id = v["error"]["details"][field].as_str().unwrap();
            assert!(!id.is_empty());
            assert!(
                v["error"]["relevant_ids"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(id))
            );
        }
        let actions = v["suggested_actions"].as_array().unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0]["action"], "scan");
        assert_eq!(actions[0]["mutates"], false);
        assert_eq!(actions[0]["requires_confirmation"], false);
        let argv = actions[0]["argv"].as_array().unwrap();
        assert_eq!(argv[0], env!("CARGO_BIN_EXE_skillroster"));
        assert!(
            argv.windows(2)
                .any(|pair| pair == [json!("--home"), json!(self.home)])
        );
        assert!(
            argv.windows(2)
                .any(|pair| pair == [json!("--state-dir"), json!(self.state)])
        );
        assert!(argv.ends_with(&[json!("scan"), json!("--summary"), json!("--json")]));
    }
}

#[test]
fn old_finding_and_raw_request_refuse_changed_package_content() {
    for (hosted, raw, noncanonical, support) in [
        (false, false, false, false),
        (true, false, false, true),
        (false, false, true, true),
        (true, true, false, false),
    ] {
        let f = Fixture::new();
        let req = f.request(if hosted { "hosted" } else { "managed" }, raw);
        let pending = f.pending();
        let dir = if noncanonical { &f.claude } else { &f.codex };
        let path = if support {
            dir.join("references/guide.txt")
        } else {
            dir.join("SKILL.md")
        };
        f.edit(&path);
        let before = f.tree();
        let (ok, v) = f.call(&["plan", "--stdin"], Some(&req));
        assert!(!ok, "{v}");
        f.assert_rescan(&v, &dir.join("SKILL.md"), true);
        assert_eq!(f.pending(), pending);
        assert_eq!(f.tree(), before);
    }
}

#[test]
fn apply_refuses_content_change_before_mutation_or_receipt() {
    for state_name in ["managed", "hosted"] {
        let f = Fixture::new();
        let req = f.request(state_name, false);
        let plan = f.ok(&["plan", "--stdin"], Some(&req));
        assert_eq!(plan["result"]["state"], "ready");
        let id = plan["result"]["plan_id"].as_str().unwrap();
        f.edit(&f.codex.join("references/guide.txt"));
        let before = f.tree();
        let status = f.ok(&["status"], None);
        let (ok, v) = f.call(&["apply", id], None);
        assert!(!ok, "{v}");
        f.assert_rescan(&v, &f.codex.join("SKILL.md"), true);
        let after = f.ok(&["status"], None);
        assert_eq!(
            after["result"]
                .get("last_receipt")
                .expect("last receipt field"),
            status["result"]
                .get("last_receipt")
                .expect("last receipt field")
        );
        assert_eq!(f.tree(), before);
    }
}

#[test]
fn preserved_edit_after_undo_cannot_authorize_old_duplicate_finding() {
    for support in [false, true] {
        let f = Fixture::new();
        let req = f.request("managed", false);
        let p = f.ok(&["plan", "--stdin"], Some(&req));
        let applied = f.ok(&["apply", p["result"]["plan_id"].as_str().unwrap()], None);
        let relative = if support {
            "references/guide.txt"
        } else {
            "SKILL.md"
        };
        f.edit(&f.codex.join(relative));
        let undo = f.ok(
            &["undo", applied["result"]["receipt_id"].as_str().unwrap()],
            None,
        );
        assert_eq!(undo["result"]["verification"], "passed");
        assert_eq!(undo["result"]["rescan_required"], true);
        assert_eq!(undo["suggested_actions"][0]["action"], "scan");
        let before = f.tree();
        let status = f.ok(&["status"], None);
        assert_eq!(status["result"]["snapshot_state"], "rescan_required");
        assert_eq!(
            status["result"]["snapshot_invalidated_by_receipt_id"],
            undo["result"]["receipt_id"]
        );
        for (args, input) in [
            (&["report", "--summary"][..], None),
            (&["plan", "--stdin"][..], Some(&req)),
        ] {
            let (ok, value) = f.call(args, input);
            assert!(!ok, "{value}");
            assert_eq!(value["error"]["code"], "snapshot_rescan_required");
            assert_eq!(
                value["suggested_actions"][0]["argv"],
                undo["suggested_actions"][0]["argv"]
            );
        }
        assert_eq!(f.tree(), before);
        assert!(
            fs::read_to_string(f.codex.join(relative))
                .unwrap()
                .contains("user edit")
        );
        assert!(
            !fs::read_to_string(f.claude.join(relative))
                .unwrap()
                .contains("user edit")
        );
        let fresh = f.ok(&["scan", "--summary"], None);
        let report = f.ok(&["report", "--findings", "--category", "overlap"], None);
        assert_eq!(
            report["result"]["snapshot_id"],
            fresh["result"]["snapshot_id"]
        );
        assert!(
            report["result"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["kind"] != "exact_duplicate_placements")
        );
        let (ok, stale) = f.call(&["plan", "--stdin"], Some(&req));
        assert!(!ok, "{stale}");
        assert!(
            stale["error"]["message"]
                .as_str()
                .unwrap()
                .contains("does not belong to the latest Snapshot")
        );
        assert_eq!(f.tree(), before);
    }
}

#[test]
fn complete_snapshot_package_that_becomes_bounded_requires_rescan() {
    let f = Fixture::new();
    let req = f.request("managed", false);
    let pending = f.pending();
    let support = f.codex.join("references/guide.txt");
    fs::File::create(&support)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    let before = f.tree();
    let (ok, value) = f.call(&["plan", "--stdin"], Some(&req));
    assert!(!ok, "{value}");
    f.assert_rescan(&value, &f.codex.join("SKILL.md"), false);
    assert_eq!(f.pending(), pending);
    assert_eq!(f.tree(), before);
}

#[cfg(unix)]
#[test]
fn keep_placement_matches_stdin_and_applies_and_undoes_the_chosen_source() {
    let f = Fixture::new();
    let before = f.tree();
    let request = f.request("managed", false);
    let change = &request["finding_library_changes"][0];
    let (finding, placement) = (
        change["finding_id"].as_str().unwrap(),
        change["canonical_placement_id"].as_str().unwrap(),
    );
    let detail = f.ok(&["report", "--finding", finding], None);
    let choices = detail["result"]["planning"]["keep_placement_choices"]
        .as_array()
        .unwrap();
    assert_eq!(choices.len(), 2);
    assert!(choices[0]["path"].as_str().unwrap() < choices[1]["path"].as_str().unwrap());
    assert_eq!(choices[1]["path"], json!(f.codex.join("SKILL.md")));
    let preview = choices[1]["preview_argv"].as_array().unwrap();
    assert!(preview.ends_with(&[
        json!("plan"),
        json!("--finding"),
        json!(finding),
        json!("--keep-placement"),
        json!(placement)
    ]));

    let args = ["plan", "--finding", finding, "--keep-placement", placement];
    let cli = f.ok(&args, None);
    let stdin = f.ok(&["plan", "--stdin"], Some(&request));
    for key in [
        "state",
        "affected",
        "impact",
        "change_summary",
        "diff_summary",
    ] {
        assert_eq!(cli["result"][key], stdin["result"][key], "{key}");
    }
    let result = &cli["result"];
    assert_eq!(result["state"], "ready");
    assert_eq!(
        result["impact"]["items"][0]["after"]["canonical_path"],
        json!(f.codex)
    );
    assert_eq!(
        result["impact"]["items"][0]["replacement_paths"],
        json!([f.claude])
    );
    assert_eq!(
        result["impact"]["totals"]["before"]["physical_source_count"],
        2
    );
    assert_eq!(
        result["impact"]["totals"]["after"]["physical_source_count"],
        1
    );
    assert_eq!(
        result["impact"]["totals"]["before"]["default_exposed_placement_count"],
        result["impact"]["totals"]["after"]["default_exposed_placement_count"]
    );
    assert_eq!(f.tree(), before);

    let human = Command::new(env!("CARGO_BIN_EXE_skillroster"))
        .args(["--home"])
        .arg(&f.home)
        .arg("--state-dir")
        .arg(&f.state)
        .args(args)
        .env("NO_COLOR", "1")
        .env("COLUMNS", "80")
        .output()
        .unwrap();
    assert!(human.status.success());
    let human = String::from_utf8(human.stdout).unwrap();
    for item in [
        "Keep source at",
        "1 → links",
        "Codex",
        "Claude",
        "sources 2→1",
        "default-exposed 2→2",
        "plan_",
    ] {
        assert!(human.contains(item), "{human}");
    }

    let applied = f.ok(&["apply", result["plan_id"].as_str().unwrap()], None);
    assert_eq!(applied["result"]["verification"], "passed");
    assert!(fs::symlink_metadata(&f.codex).unwrap().is_dir());
    assert!(fs::symlink_metadata(&f.claude).unwrap().is_symlink());
    assert_eq!(
        fs::canonicalize(&f.claude).unwrap(),
        fs::canonicalize(&f.codex).unwrap()
    );
    assert_eq!(
        fs::read(f.claude.join("references/guide.txt")).unwrap(),
        b"original support\n"
    );
    let undo = f.ok(
        &["undo", applied["result"]["receipt_id"].as_str().unwrap()],
        None,
    );
    assert_eq!(undo["result"]["verification"], "passed");
    assert_eq!(f.tree(), before);
}

#[test]
fn keep_placement_refuses_a_drifted_original() {
    let f = Fixture::new();
    let request = f.request("managed", false);
    let change = &request["finding_library_changes"][0];
    let (finding, placement) = (
        change["finding_id"].as_str().unwrap(),
        change["canonical_placement_id"].as_str().unwrap(),
    );
    f.edit(&f.codex.join("references/guide.txt"));
    let before = f.tree();
    let (ok, result) = f.call(
        &["plan", "--finding", finding, "--keep-placement", placement],
        None,
    );
    assert!(!ok);
    f.assert_rescan(&result, &f.codex.join("SKILL.md"), true);
    assert_eq!(f.pending(), 0);
    assert_eq!(f.tree(), before);
}
