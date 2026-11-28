use super::*;
use crate::scan;
use serde_json::{Value, json};

/// Snapshot facts only: entrypoint equality never chooses a package or proves
/// that supporting files are interchangeable. Counts cover all placements;
/// the returned digest preview stays bounded independently of Finding detail.
pub(crate) fn entrypoint_comparison<'a>(
    placements: impl Iterator<Item = &'a scan::SkillPlacement>,
) -> Value {
    let mut digests = BTreeSet::new();
    let mut package_digests = BTreeSet::new();
    let mut variant_ids = BTreeSet::new();
    let mut variants_with_digest = BTreeSet::new();
    let mut unknown_count = 0;
    let mut complete_packages = true;
    for placement in placements {
        variant_ids.insert(&placement.skill_id);
        if let Some(digest) = placement.entrypoint_digest.as_deref() {
            digests.insert(digest);
            variants_with_digest.insert(&placement.skill_id);
        } else {
            unknown_count += 1;
        }
        complete_packages &=
            placement.fingerprint_completeness == scan::FingerprintCompleteness::Complete;
        package_digests.insert(&placement.content_digest);
    }
    let known = !variant_ids.is_empty() && unknown_count == 0;
    let identical = known && digests.len() == 1;
    let state = if !known {
        "unknown"
    } else if identical {
        "identical_across_variants"
    } else {
        "different_across_variants"
    };
    let difference_scope = if identical && complete_packages && package_digests.len() > 1 {
        "supporting_package_files"
    } else if known && digests.len() > 1 {
        "entrypoint_content"
    } else {
        "unknown"
    };
    json!({
        "basis": "snapshot_entrypoint_digests",
        "state": state,
        "distinct_digest_count": digests.len(),
        "variant_count_with_digest": variants_with_digest.len(),
        "variant_count": variant_ids.len(),
        "unknown_placement_count": unknown_count,
        "digests": digests.iter().take(10).collect::<Vec<_>>(),
        "digests_truncated": digests.len() > 10,
        "difference_scope": difference_scope,
    })
}

const LIMIT: usize = 3;

/// Select named groups from the complete persisted Finding set, using only
/// Snapshot facts and each Finding's existing preview availability.
pub(crate) fn summarize(scan: &ScanResult, findings: &[Value]) -> Value {
    let placements = scan
        .placements
        .iter()
        .map(|placement| (placement.id.as_str(), placement))
        .collect::<BTreeMap<_, _>>();
    let mut same_name = Vec::new();
    let mut duplicates = Vec::new();
    for finding in findings {
        let kind = finding["kind"].as_str();
        let divergent = kind == Some(SAME_NAME_DIVERGENT_FINDING_KIND);
        if !divergent && kind != Some(FindingKind::ExactDuplicatePlacements.as_str()) {
            continue;
        }
        let affected = ids(&finding["affected_placement_ids"])
            .filter_map(|id| placements.get(id).copied())
            .collect::<Vec<_>>();
        let skill_ids = ids(&finding["affected_skill_ids"]).collect::<Vec<_>>();
        let agents = affected
            .iter()
            .filter_map(|p| p.agent.map(AgentKind::id))
            .collect::<BTreeSet<_>>();
        let name = if divergent {
            affected
                .iter()
                .filter_map(|p| scan.observed_skill_for_placement(p))
                .map(|skill| (normalize_skill_name(&skill.name), skill.name.as_str()))
                .min()
                .map(|(_, name)| name)
        } else {
            scan.skills
                .iter()
                .find(|skill| skill_ids.contains(&skill.id.as_str()))
                .map(|skill| skill.name.as_str())
        }
        .unwrap_or("unknown");
        let Some(id) = finding["id"].as_str() else {
            continue;
        };
        let mut item = json!({
            "kind": kind,
            "finding_id": id,
            "name": name,
            "affected_agents": agents,
            "actionability": finding["actionability"],
            "detail_argv": ["skillroster", "report", "--finding", id]
        });
        // Generated Finding IDs are opaque. The observed identities and package
        // scope keep the order stable when a Report is rebuilt for a Snapshot.
        let identity = (
            skill_ids,
            ids(&finding["affected_placement_ids"]).collect::<Vec<_>>(),
        );
        let normalized = normalize_skill_name(name);
        if divergent {
            let comparison = entrypoint_comparison(affected.iter().copied());
            let different = comparison["state"] == "different_across_variants";
            item["variant_count"] = json!(identity.0.len());
            item["difference_scope"] = comparison["difference_scope"].clone();
            item["entrypoint_comparison"] = comparison;
            same_name.push(((agents.len() <= 1, !different, normalized, identity), item));
        } else {
            let physical_sources = affected
                .iter()
                .map(|p| physical_source_identity(p, &scan.placements))
                .collect::<BTreeSet<_>>();
            let complete_scope = scan
                .placements
                .iter()
                .filter(|p| identity.0.contains(&p.skill_id.as_str()))
                .all(|p| identity.1.contains(&p.id.as_str()));
            if !complete_scope {
                item["actionability"] = json!("blocked");
            }
            item["physical_source_count"] = json!(physical_sources.len());
            item["placement_count"] = json!(affected.len());
            duplicates.push((
                (
                    item["actionability"] != "plan_available",
                    physical_sources.len(),
                    normalized,
                    identity,
                ),
                item,
            ));
        }
    }
    same_name.sort_by(|left, right| left.0.cmp(&right.0));
    duplicates.sort_by(|left, right| left.0.cmp(&right.0));
    let same_name_group_count = same_name.len();
    let exact_duplicate_group_count = duplicates.len();
    let mut same_name = same_name.into_iter().map(|(_, item)| item);
    let mut duplicates = duplicates.into_iter().map(|(_, item)| item);
    let items = same_name
        .next()
        .into_iter()
        .chain(duplicates.next())
        .chain(same_name)
        .chain(duplicates)
        .take(LIMIT)
        .collect::<Vec<_>>();
    json!({
        "same_name_group_count": same_name_group_count,
        "exact_duplicate_group_count": exact_duplicate_group_count,
        "truncated": same_name_group_count + exact_duplicate_group_count > LIMIT,
        "items": items
    })
}

fn ids(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn skill(home: &Path, agent: &str, directory: &str, name: &str, body: &str) -> PathBuf {
        let package = home.join(agent).join("skills").join(directory);
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Group review fixture\n---\n{body}\n"),
        )
        .unwrap();
        package
    }

    fn findings(scan: &ScanResult) -> Vec<Value> {
        build_report(scan)
            .findings
            .iter()
            .map(|finding| {
                json!({
                    "kind": finding.kind,
                    "id": finding.id,
                    "affected_skill_ids": finding.affected_skill_ids,
                    "affected_placement_ids": finding.affected_placement_ids,
                    "actionability": if finding.kind == FindingKind::ExactDuplicatePlacements {
                        "plan_available"
                    } else {
                        "review_required"
                    }
                })
            })
            .collect()
    }

    fn names(review: &Value) -> Vec<&str> {
        review["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn ranks_from_all_findings_and_reserves_one_spot_for_each_kind() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let left = skill(root, ".codex", "shared-a", "shared", "same");
        let right = skill(root, ".claude", "shared-b", "shared", "same");
        fs::write(left.join("guide"), "a").unwrap();
        fs::write(right.join("guide"), "b").unwrap();
        for (agent, directory, name, body) in [
            (".codex", "zeta-a", "zeta", "A"),
            (".claude", "zeta-b", "zeta", "B"),
            (".codex", "zeta-c", "zeta", "C"),
            (".codex", "alpha-a", "alpha", "A"),
            (".codex", "alpha-b", "alpha", "B"),
            (".codex", "a-copy-a", "a-copy", "same"),
            (".claude", "a-copy-b", "a-copy", "same"),
            (".codex", "b-copy-a", "b-copy", "same"),
            (".claude", "b-copy-b", "b-copy", "same"),
            (".codex", "b-copy-c", "b-copy", "same"),
            (".codex", "c-copy-a", "c-copy", "same"),
            (".claude", "c-copy-b", "c-copy", "same"),
        ] {
            skill(root, agent, directory, name, body);
        }
        let scan = scan::scan(&scan::ScanOptions::for_home(root)).unwrap();
        let mut all = findings(&scan);
        all.iter_mut()
            .filter(|finding| {
                finding["kind"] == "exact_duplicate_placements"
                    && ids(&finding["affected_skill_ids"]).any(|id| {
                        scan.skills
                            .iter()
                            .any(|skill| skill.id == id && skill.name == "a-copy")
                    })
            })
            .for_each(|finding| finding["actionability"] = json!("blocked"));

        let review = summarize(&scan, &all);
        assert_eq!(names(&review), ["zeta", "c-copy", "shared"]);
        assert_eq!(review["items"][0]["variant_count"], 3);
        assert_eq!(
            review["items"][2]["difference_scope"],
            "supporting_package_files"
        );
        assert_eq!(review["same_name_group_count"], 3);
        assert_eq!(review["exact_duplicate_group_count"], 3);
        assert_eq!(review["truncated"], true);
        all.reverse();
        assert_eq!(summarize(&scan, &all), review);
        all.retain(|finding| finding["kind"] == "exact_duplicate_placements");
        let only_duplicates = summarize(&scan, &all);
        assert_eq!(names(&only_duplicates), ["c-copy", "b-copy", "a-copy"]);
        assert_eq!(only_duplicates["same_name_group_count"], 0);
        assert_eq!(only_duplicates["truncated"], false);
    }

    #[test]
    fn lexical_ties_use_normalized_names() {
        let home = tempfile::tempdir().unwrap();
        for name in ["zeta", "Alpha", "beta", "Gamma"] {
            skill(home.path(), ".codex", &format!("{name}-a"), name, "A");
            skill(home.path(), ".claude", &format!("{name}-b"), name, "B");
        }
        let scan = scan::scan(&scan::ScanOptions::for_home(home.path())).unwrap();
        let review = summarize(&scan, &findings(&scan));
        assert_eq!(names(&review), ["Alpha", "beta", "Gamma"]);
        assert_eq!(review["same_name_group_count"], 4);
        assert_eq!(review["exact_duplicate_group_count"], 0);
        assert_eq!(review["truncated"], true);
    }
}
