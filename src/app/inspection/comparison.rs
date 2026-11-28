use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use crate::harness::AgentKind;
use crate::model::ScanId;
use crate::scan::{
    CONTENT_IDENTITY_ALGORITHM, FingerprintCompleteness, IdentityPathCoverage, LinkStatus,
    RootKind, RootStatus, ScanResult, SkillPlacement,
};
use crate::source_policy::SourceRootState;

const EXAMPLE_LIMIT: usize = 5;

pub(super) fn summarize(current: &ScanResult, previous: Option<&(ScanId, ScanResult)>) -> Value {
    let unavailable = |state: &str| json!({"state": state, "baseline_snapshot_id": null});
    if !complete(current) {
        return unavailable("incomplete_coverage");
    }
    let Some((baseline_id, baseline)) = previous else {
        return unavailable("first_snapshot");
    };
    if baseline.snapshot_configuration.is_none() {
        return unavailable("incomplete_coverage");
    }
    if current.snapshot_configuration != baseline.snapshot_configuration
        || roots(current) != roots(baseline)
        || active_source_permissions(current) != active_source_permissions(baseline)
    {
        return unavailable("scope_changed");
    }
    if !complete(baseline) || !same_contract(current, baseline) {
        return unavailable("incomplete_coverage");
    }

    let before = inventory(baseline);
    let after = inventory(current);
    let before_skills = known_skills(&before);
    let after_skills = known_skills(&after);
    let keys = before.keys().chain(after.keys()).collect::<BTreeSet<_>>();
    let mut counts = Counts::default();
    let mut examples = Vec::new();
    let mut added_skills = BTreeSet::new();
    let mut removed_skills = BTreeSet::new();
    let mut updated_skills = BTreeSet::new();
    for key in keys {
        let old = before.get(key).copied();
        let new = after.get(key).copied();
        let placement = new.or(old).expect("key appeared in at least one Snapshot");
        let mut kinds = Vec::new();
        let mut record = |kind| {
            counts.record(kind);
            if examples.len() < EXAMPLE_LIMIT {
                kinds.push(kind);
            }
        };
        if old.is_none() {
            if known_skill(placement)
                && !before_skills.contains_key(placement.skill_id.as_str())
                && added_skills.insert(placement.skill_id.as_str())
            {
                record(ChangeKind::SkillAdded);
            }
            record(ChangeKind::PlacementAdded);
        } else if new.is_none() {
            if known_skill(placement)
                && !after_skills.contains_key(placement.skill_id.as_str())
                && removed_skills.insert(placement.skill_id.as_str())
            {
                record(ChangeKind::SkillRemoved);
            }
            record(ChangeKind::PlacementRemoved);
        } else if let (Some(before), Some(after)) = (old, new) {
            if fingerprint(before)
                .zip(fingerprint(after))
                .is_some_and(|(old_digest, new_digest)| old_digest != new_digest)
            {
                record(ChangeKind::FingerprintChanged);
                updated_skills.insert(after.skill_id.as_str());
            }
            if before.default_exposed != after.default_exposed {
                record(ChangeKind::DefaultExposureChanged);
            }
        }
        let old_status = old.map(|p| p.link_status);
        let new_status = new.map(|p| p.link_status);
        if old_status != new_status {
            for (status, introduced, cleared) in [
                (
                    LinkStatus::Broken,
                    ChangeKind::BrokenLinkIntroduced,
                    ChangeKind::BrokenLinkCleared,
                ),
                (
                    LinkStatus::EscapesRoot,
                    ChangeKind::EscapingLinkIntroduced,
                    ChangeKind::EscapingLinkCleared,
                ),
            ] {
                if new_status == Some(status) {
                    record(introduced);
                } else if old_status == Some(status) {
                    record(cleared);
                }
            }
        }
        if !kinds.is_empty() {
            examples.push(json!({
                "kinds": kinds,
                "agent": placement.agent.map(AgentKind::id),
                "path": placement.entrypoint,
                "placement_id": placement.id,
                "before": old.map(|p| observation(p, baseline, &before_skills)),
                "after": new.map(|p| observation(p, current, &after_skills)),
            }));
        }
    }

    let mut exposure = Exposure::default();
    let mut by_agent = BTreeMap::<_, Exposure>::new();
    for (is_current, scan) in [(false, baseline), (true, current)] {
        for placement in &scan.placements {
            if let Some(agent) = placement.agent {
                by_agent
                    .entry(agent.id())
                    .or_default()
                    .observe(is_current, placement.default_exposed);
            }
            exposure.observe(is_current, placement.default_exposed);
        }
    }
    counts.skills_updated = updated_skills.len();
    json!({
        "state": "compared",
        "baseline_snapshot_id": baseline_id,
        "counts": counts,
        "examples": examples,
        "default_exposure": exposure,
        "by_agent": by_agent,
    })
}

fn complete(scan: &ScanResult) -> bool {
    !scan.session_sampling_deferred
        && scan.filesystem_fingerprint.is_some()
        && scan.snapshot_configuration.is_some()
        && scan.entrypoint_bytes_observed
        && scan.content_identity_algorithm.as_deref() == Some(CONTENT_IDENTITY_ALGORITHM)
        && scan.identity_path_coverage == IdentityPathCoverage::Complete
        && scan
            .roots
            .iter()
            .filter(|root| root.kind == RootKind::Skills)
            .all(|root| root.discovery_complete && root.status != RootStatus::Inaccessible)
        && scan.placements.iter().all(|p| {
            matches!(p.link_status, LinkStatus::Broken | LinkStatus::EscapesRoot)
                || (known_skill(p) && p.entrypoint_read_error.is_none())
        })
}

fn same_contract(current: &ScanResult, baseline: &ScanResult) -> bool {
    fn visibility_versions(scan: &ScanResult) -> [Option<&str>; 4] {
        [
            scan.codex_visibility.as_ref().map(|v| v.version.as_str()),
            scan.native_visibility.as_ref().map(|v| v.version.as_str()),
            scan.hermes_visibility.as_ref().map(|v| v.version.as_str()),
            scan.hermes_visibility
                .as_ref()
                .and_then(|v| v.host_platform.as_deref()),
        ]
    }
    current.hermes_discovery_contract_version == baseline.hermes_discovery_contract_version
        && visibility_versions(current) == visibility_versions(baseline)
}

fn roots(scan: &ScanResult) -> BTreeSet<(Option<AgentKind>, &Path, bool, bool)> {
    scan.roots
        .iter()
        .filter(|root| root.kind == RootKind::Skills && (root.agent.is_some() || root.explicit))
        .map(|root| {
            (
                root.agent,
                root.path.as_path(),
                root.explicit,
                root.status == RootStatus::Excluded,
            )
        })
        .collect()
}

fn active_source_permissions(scan: &ScanResult) -> BTreeSet<(&str, Option<&Path>)> {
    scan.source_root_policy
        .iter()
        .filter(|root| root.state == SourceRootState::Active)
        .map(|root| (root.permission_id.as_str(), root.resolved_path.as_deref()))
        .collect()
}

type Inventory<'a> = BTreeMap<(Option<AgentKind>, &'a Path, &'a str), &'a SkillPlacement>;

fn inventory(scan: &ScanResult) -> Inventory<'_> {
    scan.placements
        .iter()
        .map(|p| ((p.agent, p.entrypoint.as_path(), p.id.as_str()), p))
        .collect()
}

type ExposedAgents<'a> = BTreeMap<&'a str, BTreeSet<&'static str>>;

fn known_skills<'a>(inventory: &Inventory<'a>) -> ExposedAgents<'a> {
    let mut skills = ExposedAgents::new();
    for placement in inventory.values().filter(|p| known_skill(p)) {
        let agents = skills.entry(placement.skill_id.as_str()).or_default();
        if let Some(agent) = placement.agent.filter(|_| placement.default_exposed) {
            agents.insert(agent.id());
        }
    }
    skills
}

fn observation(p: &SkillPlacement, scan: &ScanResult, skills: &ExposedAgents<'_>) -> Value {
    let skill = scan
        .observed_skill_for_placement(p)
        .filter(|_| known_skill(p));
    json!({
        "skill_id": skill.map(|s| &s.id),
        "skill": skill.map(|s| json!({
            "name": s.name,
            "default_exposed_agents": skills.get(s.id.as_str()),
        })),
        "fingerprint": fingerprint(p),
        "link_status": p.link_status,
        "default_exposed": p.default_exposed,
    })
}

fn known_skill(placement: &SkillPlacement) -> bool {
    fingerprint(placement).is_some() && placement.content_identity_digest.is_some()
}

fn fingerprint(placement: &SkillPlacement) -> Option<&str> {
    (placement.fingerprint_completeness == FingerprintCompleteness::Complete)
        .then_some(placement.content_digest.as_str())
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum ChangeKind {
    SkillAdded,
    SkillRemoved,
    PlacementAdded,
    PlacementRemoved,
    FingerprintChanged,
    DefaultExposureChanged,
    BrokenLinkIntroduced,
    BrokenLinkCleared,
    EscapingLinkIntroduced,
    EscapingLinkCleared,
}

#[derive(Default, Serialize)]
struct Counts {
    skills_added: usize,
    skills_removed: usize,
    skills_updated: usize,
    placements_added: usize,
    placements_removed: usize,
    fingerprints_changed: usize,
    default_exposure_changed: usize,
    broken_links_introduced: usize,
    broken_links_cleared: usize,
    escaping_links_introduced: usize,
    escaping_links_cleared: usize,
}

impl Counts {
    fn record(&mut self, kind: ChangeKind) {
        let count = match kind {
            ChangeKind::SkillAdded => &mut self.skills_added,
            ChangeKind::SkillRemoved => &mut self.skills_removed,
            ChangeKind::PlacementAdded => &mut self.placements_added,
            ChangeKind::PlacementRemoved => &mut self.placements_removed,
            ChangeKind::FingerprintChanged => &mut self.fingerprints_changed,
            ChangeKind::DefaultExposureChanged => &mut self.default_exposure_changed,
            ChangeKind::BrokenLinkIntroduced => &mut self.broken_links_introduced,
            ChangeKind::BrokenLinkCleared => &mut self.broken_links_cleared,
            ChangeKind::EscapingLinkIntroduced => &mut self.escaping_links_introduced,
            ChangeKind::EscapingLinkCleared => &mut self.escaping_links_cleared,
        };
        *count += 1;
    }
}

#[derive(Default, Serialize)]
struct Exposure {
    before: usize,
    after: usize,
}

impl Exposure {
    fn observe(&mut self, is_current: bool, exposed: bool) {
        if is_current {
            self.after += usize::from(exposed);
        } else {
            self.before += usize::from(exposed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{ScanOptions, SnapshotConfiguration, scan};

    #[test]
    fn bounded_or_deferred_snapshots_are_not_comparison_baselines() {
        let home = tempfile::tempdir().unwrap();
        let skill = home.path().join(".codex/skills/review");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "---\nname: review\n---\nReview.\n").unwrap();
        let mut current = scan(&ScanOptions::for_home(home.path())).unwrap();
        current.snapshot_configuration = Some(SnapshotConfiguration {
            home: home.path().to_owned(),
            explicit_skill_roots: vec![],
            explicit_source_roots: vec![],
        });
        let mut baseline = current.clone();
        baseline.placements[0].fingerprint_completeness = FingerprintCompleteness::Bounded;
        let id = ScanId::new();
        assert_eq!(
            summarize(&current, Some(&(id.clone(), baseline)))["state"],
            "incomplete_coverage"
        );
        let mut baseline = current.clone();
        baseline.session_sampling_deferred = true;
        assert_eq!(
            summarize(&current, Some(&(id, baseline)))["state"],
            "incomplete_coverage"
        );
    }
}
