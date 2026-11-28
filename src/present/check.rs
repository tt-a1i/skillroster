use super::*;

pub(super) fn render(value: &Value, lines: &mut Vec<String>, width: usize) {
    fact(
        lines,
        "Snapshot",
        if value["scan_performed"] == true {
            "scanned now"
        } else {
            "reused"
        },
    );
    fact(lines, "Independent Skills", text(value, "skill_count"));
    fact(lines, "Placements", text(value, "placement_count"));
    fact(lines, "Default exposure", text(value, "default_exposure"));
    metadata_footprint(value, lines, width);
    let coverage = &value["session_coverage"];
    fact_items(
        lines,
        "Usage evidence",
        vec![
            format!(
                "{} Agents observed",
                text(value, "observed_use_agent_count")
            ),
            format!(
                "{}/{} complete",
                text(coverage, "complete_agents"),
                text(coverage, "supported_agents")
            ),
            format!("{} sampled", text(coverage, "sampled_agents")),
        ],
        width,
    );
    fact_items(
        lines,
        "Coverage limits",
        vec![
            format!("{} limited", text(coverage, "limited_agents")),
            format!("{} missing", text(coverage, "missing_root_agents")),
            format!("{} inaccessible", text(coverage, "inaccessible_agents")),
        ],
        width,
    );
    let roots = &value["overview"]["skill_roots"];
    fact_items(
        lines,
        "Skill roots",
        vec![
            format!("{} included", text(roots, "included")),
            format!("{} inaccessible", text(roots, "inaccessible")),
            format!("{} bounded", text(roots, "bounded")),
        ],
        width,
    );
    changes_since_previous(&value["changes_since_previous"], lines, width);
    let groups = value["group_review"]["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if !groups.is_empty() {
        group_review(&value["group_review"], groups, lines, width);
    }
    routing_overlap(&value["co_exposed_routing_overlap"], lines, width);
    if let Some(roots) = value["project_local_skill_roots"]
        .as_array()
        .filter(|roots| !roots.is_empty())
    {
        fact_items(
            lines,
            "Project Skills",
            roots
                .iter()
                .take(2)
                .map(|root| {
                    middle_truncate(
                        &format!("{}: {}", text(root, "agent"), text(root, "path")),
                        width.saturating_sub(24),
                    )
                })
                .collect(),
            width,
        );
        lines.push("Not included; choose --root AGENT=PATH to inspect.".into());
        lines.push("Task search: skillroster find --project . -- <task>".into());
    }
    lines.push("Scope: local files; session catalog unobserved.".into());
    lines.push("Missing usage is unknown, not unused.".into());
    lines.push(String::new());
    let findings = value["findings"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let count = value["overview"]["review_finding_count"]
        .as_u64()
        .unwrap_or(0);
    if findings.is_empty() {
        lines.push(if value["overview"]["state"] == "inventory_empty" {
            "No Skills found in checked roots.".into()
        } else {
            "No review items. Keep the current setup.".into()
        });
    } else {
        lines.push(format!(
            "Review Findings · {} of {count}",
            findings.len().min(3)
        ));
        for finding in findings.iter().take(3) {
            let prefix = format!("  {:<7} ", text(finding, "severity"));
            let title = if finding["kind"] == "large_default_roster" {
                finding["affected_agents"]
                    .as_array()
                    .filter(|agents| agents.len() == 1)
                    .and_then(|agents| agents[0].as_str())
                    .map(|agent| format!("Large {} Roster needs review", core_agent_label(agent)))
                    .unwrap_or_else(|| text(finding, "title"))
            } else {
                text(finding, "title")
            };
            let suffix = match finding["actionability"].as_str() {
                Some("blocked") => " · blocked",
                Some("plan_available") => " · plan available",
                _ => "",
            };
            lines.push(format!(
                "{prefix}{}{suffix}",
                middle_truncate(
                    &title,
                    width.saturating_sub(display_width(&prefix) + display_width(suffix))
                )
            ));
        }
        if findings
            .first()
            .is_some_and(|f| f["kind"] == "escaping_link_source_confirmation")
        {
            lines.push("Review exact external paths before permitting reads.".into());
        }
    }
    if let Some(id) = findings
        .iter()
        .find(|finding| finding["planning"]["request_template"].is_object())
        .and_then(|finding| finding["id"].as_str())
    {
        command_hint(
            lines,
            "Preview:",
            &serde_json::json!(["plan", "--finding", id]),
            Some(width),
        );
    }
    if value["shared_adoption"].is_object() {
        lines.push("Shared Skills preview: skillroster plan --adopt-shared".into());
    }
    lines.push(format!("Report: {}", text(value, "report_id")));
    if let Some(group) = groups.first() {
        lines.push(String::new());
        lines.push("Read-only · no Agent files changed".into());
        command_hint(lines, "Next:", &group["detail_argv"], Some(width));
        return;
    }
    lines.extend(summary(
        "Read-only · no Agent files changed",
        if findings.is_empty() {
            "Next: keep this setup; use report --findings for context."
        } else {
            "Next: review IDs and evidence with report --findings."
        },
    ));
}

fn group_review(review: &Value, groups: &[Value], lines: &mut Vec<String>, width: usize) {
    lines.push(String::new());
    let divergent = review["same_name_group_count"].as_u64().unwrap_or_default();
    let exact = review["exact_duplicate_group_count"]
        .as_u64()
        .unwrap_or_default();
    lines.push(format!(
        "Skill groups · {} of {}",
        groups.len(),
        divergent + exact
    ));
    for group in groups {
        let name = terminal_text(&text(group, "name"));
        let agents = group["affected_agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(core_agent_label)
            .collect::<Vec<_>>();
        let (count, detail) = if group["kind"] == "same_name_divergent_content" {
            (
                format!("{} variants", text(group, "variant_count")),
                difference_label(&group["difference_scope"]),
            )
        } else {
            let status = if group["actionability"] == "plan_available" {
                "plan available"
            } else {
                "plan blocked"
            };
            (
                format!("{} sources", text(group, "physical_source_count")),
                status,
            )
        };
        let name = middle_truncate(&name, width.saturating_sub(8));
        let mut line = format!("  {name}");
        append_group_part(lines, &mut line, " · ", &count, width);
        if agents.is_empty() {
            append_group_part(lines, &mut line, " · ", "source-only", width);
        }
        for (index, agent) in agents.iter().enumerate() {
            let separator = if index == 0 { " · " } else { " " };
            let item = if index + 1 == agents.len() {
                agent.to_string()
            } else {
                format!("{agent},")
            };
            append_group_part(lines, &mut line, separator, &item, width);
        }
        append_group_part(lines, &mut line, " · ", detail, width);
        lines.push(line);
    }
}

fn append_group_part(
    lines: &mut Vec<String>,
    line: &mut String,
    separator: &str,
    item: &str,
    width: usize,
) {
    if display_width(line) + display_width(separator) + display_width(item) > width {
        lines.push(std::mem::replace(line, "    ".into()));
        line.push_str(separator.trim_start());
    } else {
        line.push_str(separator);
    }
    line.push_str(item);
}

fn routing_overlap(overlap: &Value, lines: &mut Vec<String>, width: usize) {
    let Some(pair) = overlap["items"].as_array().and_then(|items| items.first()) else {
        return;
    };
    let agents = pair["common_agents"]
        .as_array()
        .expect("ranked pair Agents");
    let first_agent = core_agent_label(agents[0].as_str().unwrap_or_default());
    let extra = if agents.len() > 1 {
        format!(" +{}", agents.len() - 1)
    } else {
        String::new()
    };
    let prefix = format!(
        "Routing overlap · 1 of {} pairs · ",
        text(overlap, "candidate_count")
    );
    let suffix = format!(" · {first_agent}{extra}");
    let left = terminal_text(&text(&pair["left"], "name"));
    let right = terminal_text(&text(&pair["right"], "name"));
    let budget = width.saturating_sub(display_width(&prefix) + display_width(&suffix) + 3);
    let left_budget = display_width(&left).min(budget - display_width(&right).min(budget / 2));
    lines.push(format!(
        "{prefix}{} ↔ {}{suffix}",
        middle_truncate(&left, left_budget),
        middle_truncate(&right, budget - left_budget)
    ));

    let mut argv = pair["detail_argv"].clone();
    if argv.as_array().is_some_and(|args| args.len() == 5) {
        // Use the installed command for a plain invocation. Scoped actions
        // retain the exact executable and arguments for reliable replay.
        argv[0] = "skillroster".into();
    }
    command_hint(lines, " ", &argv, Some(width));
}

pub(super) fn routing_overlap_detail(
    value: &Value,
    pair: &Value,
    lines: &mut Vec<String>,
    width: usize,
) {
    let basis = &pair["basis"];
    lines.push(format!("Routing overlap · pair {}", text(pair, "rank")));
    fact_items(
        lines,
        "Jaccard",
        vec![
            format!("{:.2}", basis["score"].as_f64().unwrap_or_default()),
            format!(
                "{} shared / {} total",
                text(basis, "intersection_count"),
                text(basis, "union_count")
            ),
        ],
        width,
    );
    lines.push(format!("Report: {}", text(value, "report_id")));
    let agents = strings(&pair["common_agents"])
        .map(core_agent_label)
        .collect::<Vec<_>>();
    detail_text(lines, "Common Agents", &agents.join(", "), false, width);
    let terms = strings(&basis["shared_terms"])
        .collect::<Vec<_>>()
        .join(", ");
    detail_text(
        lines,
        "Shared routing terms",
        &terms,
        basis["shared_terms_truncated"] == true,
        width,
    );
    for key in ["left", "right"] {
        let side = &pair[key];
        lines.push(String::new());
        let label = if key == "left" { "Left" } else { "Right" };
        detail_text(lines, label, &text(side, "name"), false, width);
        detail_text(
            lines,
            "Description",
            side["description"].as_str().unwrap_or("none"),
            side["description_truncated"] == true,
            width,
        );
        let triggers = strings(&side["triggers"]).collect::<Vec<_>>().join(", ");
        detail_text(
            lines,
            "Declared triggers",
            if triggers.is_empty() {
                "none"
            } else {
                &triggers
            },
            side["triggers_truncated"] == true,
            width,
        );
        fact_items(
            lines,
            "Frontmatter on disk",
            vec![
                format!("{} B known", text(side, "exposed_frontmatter_bytes")),
                format!(
                    "{} unknown",
                    text(side, "frontmatter_unknown_placement_count")
                ),
                format!("{} placements", text(side, "exposed_placement_count")),
            ],
            width,
        );
        for exposure in side["exposure_by_agent"].as_array().into_iter().flatten() {
            let modes = strings(&exposure["basis"])
                .map(|mode| match mode {
                    "name-only" => "name-only (name listed)",
                    "directory_discovery" => "directory discovery",
                    _ => mode,
                })
                .collect::<Vec<_>>()
                .join(", ");
            let agent = text(exposure, "agent");
            detail_text(lines, core_agent_label(&agent), &modes, false, width);
        }
        let usage = side["observed_usage"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if usage.is_empty() {
            fact(lines, "Usage", "No observed signals");
        }
        for event in usage {
            let agent = text(event, "agent");
            let stages = strings(&event["stages"]).collect::<Vec<_>>().join(", ");
            detail_text(
                lines,
                &format!("{} usage", core_agent_label(&agent)),
                &stages,
                false,
                width,
            );
        }
    }
    lines.push(String::new());
    lines.push("Scope: local listing. Runtime matching is unobserved.".into());
    lines.push("Usage observations apply to the Skill across copies.".into());
    if value["session_sampling_deferred"] == true {
        lines.push("Session sampling was deferred for this Snapshot.".into());
    }
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn detail_text(lines: &mut Vec<String>, label: &str, value: &str, truncated: bool, width: usize) {
    let mut value = terminal_text(value);
    if truncated {
        value.push_str(" [truncated]");
    }
    let mut remaining = value.as_str();
    let mut label = label;
    let budget = width.saturating_sub(25).max(2);
    while display_width(remaining) > budget {
        let head = take_width(remaining, budget, false);
        let end = head
            .rfind(' ')
            .filter(|&index| index > 0)
            .unwrap_or(head.len());
        fact(lines, label, &remaining[..end]);
        remaining = remaining[end..].trim_start();
        label = "";
    }
    fact(lines, label, remaining);
}

fn changes_since_previous(changes: &Value, lines: &mut Vec<String>, width: usize) {
    let label = "Since previous";
    let unavailable = match changes["state"].as_str() {
        Some("first_snapshot") => "first comparable Snapshot",
        Some("scope_changed") => "Skill discovery scope changed",
        Some("incomplete_coverage") => "incomplete Snapshot coverage",
        Some("compared") => "",
        _ => return,
    };
    if !unavailable.is_empty() {
        fact(lines, label, unavailable);
        return;
    }

    let counts = &changes["counts"];
    let count = |key: &str| counts[key].as_u64().unwrap_or(0);
    let mut items = Vec::new();
    for (noun, added, removed) in [
        ("Skills", "skills_added", "skills_removed"),
        ("placements", "placements_added", "placements_removed"),
        (
            "broken links",
            "broken_links_introduced",
            "broken_links_cleared",
        ),
        (
            "escaping links",
            "escaping_links_introduced",
            "escaping_links_cleared",
        ),
    ] {
        let (added, removed) = (count(added), count(removed));
        if added != 0 || removed != 0 {
            items.push(format!("{noun} +{added}/−{removed}"));
        }
    }
    for (singular, plural, field) in [
        ("Skill updated", "Skills updated", "skills_updated"),
        (
            "fingerprint change",
            "fingerprint changes",
            "fingerprints_changed",
        ),
        (
            "exposure change",
            "exposure changes",
            "default_exposure_changed",
        ),
    ] {
        let total = count(field);
        if total != 0 {
            let noun = if total == 1 { singular } else { plural };
            items.push(format!("{total} {noun}"));
        }
    }
    if items.is_empty() {
        items.push("no observed changes".into());
    }
    let exposure = &changes["default_exposure"];
    items.push(format!(
        "exposure {} → {}",
        text(exposure, "before"),
        text(exposure, "after")
    ));
    if let Some(agents) = changes["by_agent"].as_object() {
        let changed = agents
            .iter()
            .filter(|(_, exposure)| exposure["before"] != exposure["after"])
            .collect::<Vec<_>>();
        for (agent, exposure) in changed.iter().take(3) {
            items.push(format!(
                "{} {} → {}",
                core_agent_label(agent),
                text(exposure, "before"),
                text(exposure, "after")
            ));
        }
        if changed.len() > 3 {
            items.push(format!("{} more Agents", changed.len() - 3));
        }
    }
    fact_items(lines, label, items, width);
    if let Some(examples) = changes["examples"].as_array() {
        let mut items = Vec::new();
        for example in examples {
            let before = &example["before"]["skill"];
            let after = &example["after"]["skill"];
            let skill = if after.is_object() { after } else { before };
            let Some(name) = skill["name"].as_str() else {
                continue;
            };
            let agents = skill["default_exposed_agents"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(core_agent_label)
                .collect::<Vec<_>>()
                .join(", ");
            let action = example["kinds"][0].as_str();
            let name = match action {
                Some("skill_added" | "placement_added") => format!("+ {name}"),
                Some("skill_removed" | "placement_removed") => format!("− {name}"),
                Some("fingerprint_changed") => format!("{name} updated"),
                _ => name.to_owned(),
            };
            let item = if agents.is_empty() {
                name
            } else {
                format!("{name} ({agents})")
            };
            if !items.contains(&item) {
                items.push(item);
            }
        }
        if !items.is_empty() {
            fact_items(
                lines,
                "Example Skills",
                items
                    .iter()
                    .take(2)
                    .map(|item| middle_truncate(item, width.saturating_sub(25)))
                    .collect(),
                width,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn overlap_preview_keeps_two_lines_at_eighty_columns_and_preserves_group_navigation() {
        let report_id = "report_01K00000000000000000000000";
        let value = json!({
            "report_id": report_id,
            "group_review": {
                "exact_duplicate_group_count": 1,
                "items": [{
                    "kind": "exact_duplicate_placements", "name": "agents-sdk", "physical_source_count": 4,
                    "affected_agents": ["gemini-cli", "github-copilot", "hermes", "opencode"],
                    "actionability": "plan_available",
                    "detail_argv": ["skillroster", "report", "--finding", "finding_fixture"]
                }]
            },
            "co_exposed_routing_overlap": {
                "candidate_count": 8,
                "items": [{
                    "rank": 1,
                    "left": {"name": "測試".repeat(40) + "\u{1b}"},
                    "right": {"name": "another-".repeat(25)},
                    "common_agents": ["codex", "cursor", "hermes", "opencode", "pi"],
                    "detail_argv": ["/custom/bin/skillroster", "report", "--routing-overlap", report_id, "1"]
                }]
            }
        });
        for width in [60, 80, 120] {
            let mut lines = Vec::new();
            render(&value, &mut lines, width);
            let output = lines.join("\n");
            assert!(
                lines.iter().all(|line| display_width(line) <= width),
                "{width}: {output}"
            );
            assert!(!output.contains('\u{1b}'));
            let first = lines
                .iter()
                .position(|line| line.starts_with("Routing overlap"))
                .unwrap();
            assert!(lines[first].contains("1 of 8 pairs"));
            assert!(lines[first].ends_with("Codex +4"));
            let groups = lines[..first].join(" ");
            let groups = groups.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(
                groups.contains(
                    "agents-sdk · 4 sources · Gemini, Copilot, Hermes, OpenCode · plan available"
                ),
                "{groups}"
            );
            assert!(output.contains("--finding finding_fixture"));
            if width >= 80 {
                assert!(lines[first + 1].starts_with("  skillroster report --routing-overlap "));
                assert!(lines[first + 1].ends_with(&format!("{report_id} 1")));
                assert!(lines[first + 2].starts_with("Scope"));
                assert!(lines[..first].iter().any(|line| line == "  agents-sdk · 4 sources · Gemini, Copilot, Hermes, OpenCode · plan available"));
            }
        }
    }

    #[test]
    fn overlap_detail_renders_bounded_terminal_safe_snapshot_facts() {
        let left = json!({
            "name":"diagram \u{1b}layout",
            "description":"Description ".repeat(37),
            "description_truncated":true,
            "triggers":["draw ".repeat(28)],
            "triggers_truncated":true,
            "exposed_placement_count": 2,
            "exposed_frontmatter_bytes": 0,
            "frontmatter_unknown_placement_count": 1,
            "exposure_by_agent":[{"agent":"claude-code","basis":["name-only"]}],
            "observed_usage":[{"agent":"claude-code","stages":["matched","loaded","applied","outcome"]}]
        });
        let mut right = left.clone();
        right["name"] = json!("map");
        right["observed_usage"] = json!([]);
        let value = json!({
            "report_id":"report_01K00000000000000000000000",
            "session_sampling_deferred":true,
            "pair":{"rank":1,"common_agents":["claude-code"],
                "basis":{"score":0.71234,"intersection_count":71234,"union_count":100000,
                    "shared_terms":["routing", "測".repeat(64)],"shared_terms_truncated":true},
                "left":left,"right":right
            }
        });
        for width in [60, 80, 120] {
            let output = super::super::render(
                "report",
                &value,
                RenderOptions {
                    width,
                    styled: false,
                },
            );
            assert!(
                output.lines().all(|line| display_width(line) <= width),
                "{width}: {output}"
            );
            for expected in [
                "Declared triggers",
                "Jaccard",
                "0.71",
                "No observed signals",
                "name-only (name listed)",
                "0 B known",
                "1 unknown",
                "matched, loaded",
                "Session sampling was deferred",
                "[truncated]",
            ] {
                assert!(output.contains(expected), "{width}: {output}");
            }
            assert!(!output.contains('\u{1b}'));
        }
    }

    #[test]
    fn check_keeps_metrics_scope_and_three_findings_in_a_compact_plain_view() {
        let value = json!({
            "scan_performed":true, "skill_count":60, "placement_count":60, "default_exposure":60,
            "exposed_metadata_footprint":{"exposed_metadata_bytes":68700, "exposed_frontmatter_bytes":4380,
                "metadata_unknown_placement_count":0, "frontmatter_unknown_placement_count":0},
            "observed_use_agent_count":0,
            "session_coverage":{"sampled_agents":0,"complete_agents":0,"supported_agents":8,
                "limited_agents":0,"missing_root_agents":8,"inaccessible_agents":0},
            "overview":{"state":"review_available", "review_finding_count":27,
                "skill_roots":{"included":1,"inaccessible":0,"bounded":0}},
            "findings":[{"severity":"medium", "title":"Large default Rosters need review", "actionability":"blocked"},
                {"severity":"low", "title":"Skill provenance is unknown"},
                {"severity":"low", "title":"Semantic overlap candidate"}],
            "report_id":"report_01K00000000000000000000000"
        });
        for width in [60, 80, 120] {
            let output = super::super::render(
                "check",
                &value,
                RenderOptions {
                    width,
                    styled: false,
                },
            );
            assert!(output.lines().count() <= 30, "{output}");
            assert!(
                output.lines().all(|line| display_width(line) <= width),
                "{width}: {output}"
            );
            for expected in [
                "scanned now",
                "67.1 KiB",
                "4.3 KiB",
                "3 of 27",
                "session catalog unobserved",
                "not unused",
                "Read-only",
                "report --findings",
                "blocked",
            ] {
                assert!(output.contains(expected), "{expected}: {output}");
            }
            assert!(!output.contains('\u{1b}'));
            assert!(!output.contains("Routing overlap"));
        }
    }
}
