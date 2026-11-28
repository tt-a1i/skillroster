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
        let mut row = vec![middle_truncate(&name, width.saturating_sub(8)), count];
        row.extend(if agents.is_empty() {
            vec!["source-only".to_owned()]
        } else {
            agents.chunks(3).map(|chunk| chunk.join(", ")).collect()
        });
        row.push(detail.to_owned());
        lines.extend(wrap_group_row(&row, width));
    }
}

fn wrap_group_row(items: &[String], width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let mut line = format!("  {}", items[0]);
    for item in &items[1..] {
        if display_width(&line) + 3 + display_width(item) <= width {
            line.push_str(" · ");
            line.push_str(item);
        } else {
            rows.push(line);
            line = format!("    {item}");
        }
    }
    rows.push(line);
    rows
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
        }
    }
}
