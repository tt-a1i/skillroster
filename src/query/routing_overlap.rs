use super::{
    SEMANTIC_COMPARISON_DESCRIPTION_LIMIT, SEMANTIC_COMPARISON_LIST_ITEM_LIMIT,
    SEMANTIC_COMPARISON_LIST_LIMIT, SemanticOverlapBasis, bounded_semantic_list,
    bounded_semantic_optional_text, semantic_overlap_basis_from_tokens,
};
use crate::claude_visibility::CatalogVisibility;
use crate::footprint::ExposedBytes;
use crate::harness::AgentKind;
use crate::scan::{EvidenceQuality, ScanResult, ScannedSkill, SkillPlacement, UsageStage};
use anyhow::{Result, anyhow};
use serde::Serialize;
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

const LIMIT: usize = 3;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct RoutingOverlap {
    candidate_count: usize,
    returned_count: usize,
    truncated: bool,
    items: Vec<Pair>,
}

#[derive(Clone, Debug, Serialize)]
struct Pair {
    rank: usize,
    left: Side,
    right: Side,
    common_agents: Vec<&'static str>,
    basis: SemanticOverlapBasis,
}

#[derive(Clone, Debug, Serialize)]
struct Side {
    skill_id: String,
    content_identity_digest: String,
    name: String,
    exposed_placement_count: usize,
    exposed_frontmatter_bytes: u64,
    frontmatter_unknown_placement_count: usize,
    observed_usage: Vec<ObservedUsage>,
}

#[derive(Clone, Debug, Serialize)]
struct ObservedUsage {
    agent: &'static str,
    stages: Vec<UsageStage>,
}

type Placements<'a> = BTreeMap<&'a str, (&'a SkillPlacement, &'static str)>;
type Exposures<'a> = BTreeMap<&'static str, Placements<'a>>;

fn index_exposures<'a>(
    scan: &'a ScanResult,
    skills: impl IntoIterator<Item = &'a ScannedSkill>,
) -> BTreeMap<&'a str, Exposures<'a>> {
    let mut by_skill = skills
        .into_iter()
        .map(|skill| (skill.id.as_str(), (skill, Exposures::new())))
        .collect::<BTreeMap<_, _>>();
    for placement in &scan.placements {
        let (Some(agent), Some((skill, exposures))) = (
            placement.agent,
            by_skill.get_mut(placement.skill_id.as_str()),
        ) else {
            continue;
        };
        if !placement.default_exposed
            || placement.entrypoint_read_error.is_some()
            || placement
                .entrypoint_digest
                .as_deref()
                .is_none_or(str::is_empty)
            || placement
                .content_identity_digest
                .as_deref()
                .is_none_or(str::is_empty)
            || placement.content_identity_digest != skill.content_identity_digest
        {
            continue;
        }
        if let Some(basis) = exposure_basis(scan, placement, agent, skill) {
            exposures
                .entry(agent.id())
                .or_default()
                .insert(&placement.id, (placement, basis));
        }
    }
    by_skill
        .into_iter()
        .map(|(id, (_, exposures))| (id, exposures))
        .collect()
}

fn exposure_basis(
    scan: &ScanResult,
    placement: &SkillPlacement,
    agent: AgentKind,
    matched_skill: &ScannedSkill,
) -> Option<&'static str> {
    match agent {
        AgentKind::Codex | AgentKind::Hermes => (scan.placement_native_visibility(placement)
            == Some(&CatalogVisibility::On))
        .then_some("on"),
        AgentKind::ClaudeCode => {
            let recorded = *scan.placement_native_visibility(placement)?;
            let projected = scan.native_visibility.as_ref()?.skill_visibility(
                &placement.root,
                placement.directory.file_name()?.to_str()?,
                matched_skill.metadata.model_invocation,
            );
            match (recorded, projected) {
                (CatalogVisibility::On, CatalogVisibility::On) => Some("on"),
                (CatalogVisibility::NameOnly, CatalogVisibility::NameOnly) => Some("name-only"),
                _ => None,
            }
        }
        _ => Some("directory_discovery"),
    }
}

struct RankedPair {
    left: usize,
    right: usize,
    agent_count: usize,
    score: f64,
}

pub(super) struct Ranking<'a> {
    scan: &'a ScanResult,
    exposures: Vec<Exposures<'a>>,
    usage: BTreeMap<(&'a str, &'static str), BTreeSet<UsageStage>>,
    candidate_count: usize,
    top: Vec<RankedPair>,
}

impl<'a> Ranking<'a> {
    pub(super) fn new(scan: &'a ScanResult) -> Self {
        let mut indexed = index_exposures(scan, &scan.skills);
        let exposures = scan
            .skills
            .iter()
            .map(|skill| indexed.remove(skill.id.as_str()).unwrap_or_default())
            .collect();
        let mut usage = BTreeMap::<_, BTreeSet<_>>::new();
        for event in &scan.usage {
            if event.quality == EvidenceQuality::Observed
                && matches!(
                    event.stage,
                    UsageStage::Matched
                        | UsageStage::Loaded
                        | UsageStage::Applied
                        | UsageStage::Outcome
                )
                && event.event_count > 0
            {
                usage
                    .entry((event.skill_id.as_str(), event.agent.id()))
                    .or_default()
                    .insert(event.stage);
            }
        }
        Self {
            scan,
            exposures,
            usage,
            candidate_count: 0,
            top: Vec::with_capacity(LIMIT),
        }
    }

    fn common_agents(&self, left: usize, right: usize) -> impl Iterator<Item = &'static str> + '_ {
        self.exposures[left]
            .keys()
            .copied()
            .filter(move |agent| self.exposures[right].contains_key(agent))
    }

    pub(super) fn consider(&mut self, left: usize, right: usize, score: f64) {
        let agent_count = self.common_agents(left, right).count();
        if agent_count == 0 {
            return;
        }
        let id = |index: usize| &self.scan.skills[index].id;
        let (left, right) = match id(left).cmp(id(right)) {
            Ordering::Less => (left, right),
            Ordering::Greater => (right, left),
            Ordering::Equal => return,
        };
        self.candidate_count = self.candidate_count.saturating_add(1);
        let pair = RankedPair {
            left,
            right,
            agent_count,
            score,
        };
        let position = self.top.partition_point(|existing| {
            pair.agent_count
                .cmp(&existing.agent_count)
                .then_with(|| pair.score.total_cmp(&existing.score))
                .then_with(|| id(existing.left).cmp(id(pair.left)))
                .then_with(|| id(existing.right).cmp(id(pair.right)))
                != Ordering::Greater
        });
        if position < LIMIT {
            if self.top.len() == LIMIT {
                self.top.pop();
            }
            self.top.insert(position, pair);
        }
    }

    pub(super) fn finish(self, vocabularies: &[BTreeSet<String>]) -> RoutingOverlap {
        let items = self
            .top
            .iter()
            .enumerate()
            .map(|(index, pair)| {
                let common_agents = self
                    .common_agents(pair.left, pair.right)
                    .collect::<Vec<_>>();
                Pair {
                    rank: index + 1,
                    left: self.side(pair.left, &common_agents),
                    right: self.side(pair.right, &common_agents),
                    common_agents,
                    basis: semantic_overlap_basis_from_tokens(
                        &vocabularies[pair.left],
                        &vocabularies[pair.right],
                    )
                    .expect("ranked pair passed the shared vocabulary threshold"),
                }
            })
            .collect::<Vec<_>>();
        RoutingOverlap {
            candidate_count: self.candidate_count,
            returned_count: items.len(),
            truncated: self.candidate_count > items.len(),
            items,
        }
    }

    fn side(&self, index: usize, common_agents: &[&'static str]) -> Side {
        let skill = &self.scan.skills[index];
        let mut footprint = ExposedBytes::default();
        let mut observed_usage = Vec::new();
        for &agent in common_agents {
            for (placement, _) in self.exposures[index][agent].values() {
                footprint.add(self.scan.entrypoint_bytes.get(&placement.id));
            }
            if let Some(stages) = self.usage.get(&(skill.id.as_str(), agent)) {
                observed_usage.push(ObservedUsage {
                    agent,
                    stages: stages.iter().copied().collect(),
                });
            }
        }
        Side {
            skill_id: skill.id.clone(),
            content_identity_digest: skill
                .content_identity_digest
                .clone()
                .expect("eligible placement matched a content identity"),
            name: skill.name.clone(),
            exposed_placement_count: footprint.default_exposed_placement_count,
            exposed_frontmatter_bytes: footprint.exposed_frontmatter_bytes,
            frontmatter_unknown_placement_count: footprint.frontmatter_unknown_placement_count,
            observed_usage,
        }
    }
}

pub(crate) fn add_detail(scan: &ScanResult, pair: &mut Value) -> Result<()> {
    let select = |side: &Value| {
        scan.skills
            .iter()
            .find(|skill| {
                side["skill_id"] == skill.id
                    && side["content_identity_digest"].as_str()
                        == skill.content_identity_digest.as_deref()
            })
            .ok_or_else(|| anyhow!("Ranked Skill content is missing from the Report's Snapshot"))
    };
    let left = select(&pair["left"])?;
    let right = select(&pair["right"])?;
    let exposures = index_exposures(scan, [left, right]);
    let common_agents = pair["common_agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>();

    for (side, skill) in [("left", left), ("right", right)] {
        let (description, description_truncated) = bounded_semantic_optional_text(
            skill.metadata.description.as_deref(),
            SEMANTIC_COMPARISON_DESCRIPTION_LIMIT,
        );
        let (triggers, trigger_count, triggers_truncated) = bounded_semantic_list(
            skill.metadata.triggers.iter().map(String::as_str),
            SEMANTIC_COMPARISON_LIST_LIMIT,
            SEMANTIC_COMPARISON_LIST_ITEM_LIMIT,
        );
        let exposure_by_agent = common_agents
            .iter()
            .filter_map(|agent| {
                let placements = exposures[skill.id.as_str()].get(agent.as_str())?;
                let basis = placements
                    .values()
                    .map(|(_, basis)| *basis)
                    .collect::<BTreeSet<_>>();
                Some(json!({"agent": agent, "basis": basis}))
            })
            .collect::<Vec<_>>();
        let side = &mut pair[side];
        side["description"] = json!(description);
        side["description_truncated"] = json!(description_truncated);
        side["triggers"] = json!(triggers);
        side["trigger_count"] = json!(trigger_count);
        side["triggers_truncated"] = json!(triggers_truncated);
        side["exposure_by_agent"] = json!(exposure_by_agent);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{ScanOptions, UsageEvidence, scan};
    use std::{fs, path::Path};
    use tempfile::TempDir;

    const LEFT: &str = "alpha";
    const RIGHT: &str = "omega";
    const BODY: &str = "architecture workflow diagram sequence database schema topology";

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn fixture() -> (TempDir, ScanResult) {
        let home = TempDir::new().unwrap();
        for name in [LEFT, RIGHT] {
            let content = format!("---\nname: {name}\n---\n{BODY}");
            for root in [
                ".coderoot",
                ".codex/skills",
                ".claude/skills",
                ".hermes/skills",
            ] {
                write(home.path(), &format!("{root}/{name}/SKILL.md"), &content);
            }
        }
        write(
            home.path(),
            ".claude/settings.json",
            r#"{"skillOverrides":{"alpha":"name-only"}}"#,
        );
        let mut options = ScanOptions::for_home(home.path());
        options.include_session_evidence = false;
        options
            .explicit_skill_roots
            .push(crate::scan::ExplicitSkillRoot {
                agent: AgentKind::Pi,
                path: home.path().join(".coderoot"),
            });
        let scan = scan(&options).unwrap();
        (home, scan)
    }

    fn overlap(scan: &ScanResult) -> Value {
        json!(crate::query::co_exposed_routing_overlap(scan))
    }

    #[test]
    fn the_twenty_sixth_global_candidate_can_lead_the_co_exposed_ranking() {
        let (_home, mut scan) = fixture();
        let placement = scan.placements[0].clone();
        let skill = scan.skills[0].clone();
        scan.skills.clear();
        scan.placements.clear();
        for group in 0..26 {
            for side in ["left", "right"] {
                let mut skill = skill.clone();
                skill.id = format!("{side}{group:02}");
                skill.name.clone_from(&skill.id);
                skill.content_digest.clone_from(&skill.id);
                skill.content_identity_digest = Some(skill.id.clone());
                skill.normalized_text = (0..6)
                    .map(|word| format!("vocabulary{group:02}term{word}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                if group == 25 {
                    skill.normalized_text.push_str(&format!(" private{side}"));
                }
                let mut placed = placement.clone();
                placed.id.clone_from(&skill.id);
                placed.skill_id.clone_from(&skill.id);
                placed
                    .content_identity_digest
                    .clone_from(&skill.content_identity_digest);
                placed.agent = Some(if side == "right" && group < 25 {
                    AgentKind::Cursor
                } else {
                    AgentKind::Pi
                });
                placed.default_exposed = true;
                scan.placements.push(placed);
                scan.skills.push(skill);
            }
        }
        let mut global = Vec::new();
        let (counts, ranked) = super::super::overlap_findings(&scan, &mut global);
        assert_eq!(counts.candidate_count, 26);
        assert_eq!(counts.returned_count, 25);
        assert!(counts.truncated);
        assert_eq!(global.len(), 25);
        assert!(
            global
                .iter()
                .all(|finding| !finding.affected_skill_ids.contains(&"left25".into()))
        );
        let ranked = json!(ranked);
        assert_eq!(ranked["candidate_count"], 1);
        assert_eq!(ranked["items"][0]["left"]["skill_id"], "left25");
        assert_eq!(ranked["items"][0]["right"]["skill_id"], "right25");
        assert_eq!(ranked["items"][0]["common_agents"], json!(["pi"]));
    }

    #[test]
    fn four_pairs_rank_by_agent_count_then_score_then_both_ids() {
        let (_home, mut scan) = fixture();
        let skill = scan.skills[0].clone();
        let placement = scan.placements[0].clone();
        scan.skills.clear();
        scan.placements.clear();
        for (name, words) in [
            ("charlie", BODY),
            ("alpha", BODY),
            ("bravo", BODY),
            (
                "delta",
                "publishing journalism manuscript revision narrative first",
            ),
            (
                "echo",
                "publishing journalism manuscript revision narrative second",
            ),
        ] {
            let mut skill = skill.clone();
            skill.id = name.into();
            skill.name = name.into();
            skill.content_digest = name.into();
            skill.content_identity_digest = Some(name.into());
            skill.normalized_text = words.into();
            for agent in [AgentKind::Pi, AgentKind::Cursor] {
                if agent == AgentKind::Cursor && name < "delta" {
                    continue;
                }
                let mut placed = placement.clone();
                placed.id = format!("{name}-{}", agent.id());
                placed.skill_id.clone_from(&skill.id);
                placed
                    .content_identity_digest
                    .clone_from(&skill.content_identity_digest);
                placed.agent = Some(agent);
                placed.default_exposed = true;
                scan.placements.push(placed);
            }
            scan.skills.push(skill);
        }
        let ranked = overlap(&scan);
        assert_eq!(ranked["candidate_count"], 4);
        assert_eq!(ranked["returned_count"], 3);
        assert_eq!(ranked["truncated"], true);
        let ids = |rank: usize| {
            let pair = &ranked["items"][rank - 1];
            assert_eq!(pair["rank"], rank);
            (
                pair["left"]["skill_id"].as_str().unwrap(),
                pair["right"]["skill_id"].as_str().unwrap(),
            )
        };
        assert_eq!(ids(1), ("delta", "echo"));
        assert_eq!(ids(2), ("alpha", "bravo"));
        assert_eq!(ids(3), ("alpha", "charlie"));
        assert!(
            ranked["items"][0]["basis"]["score"].as_f64()
                < ranked["items"][1]["basis"]["score"].as_f64()
        );
        scan.skills.reverse();
        scan.placements.reverse();
        assert_eq!(overlap(&scan), ranked);
        let alternate = scan
            .skills
            .iter_mut()
            .find(|skill| skill.id == "bravo")
            .unwrap();
        alternate.normalized_text.push_str(" rare");
        let reordered = overlap(&scan);
        assert_eq!(reordered["items"][1]["right"]["skill_id"], "charlie");
        assert_eq!(reordered["items"][2]["right"]["skill_id"], "bravo");
    }

    #[test]
    fn native_policy_and_scored_versions_control_placement_eligibility() {
        let (_home, mut scan) = fixture();
        let baseline = overlap(&scan);
        assert_eq!(baseline["candidate_count"], 1);
        assert_eq!(
            baseline["items"][0]["common_agents"],
            json!(["claude-code", "codex", "hermes", "pi"])
        );
        let mut pair = baseline["items"][0].clone();
        add_detail(&scan, &mut pair).unwrap();
        let alpha = if pair["left"]["name"] == LEFT {
            &pair["left"]
        } else {
            &pair["right"]
        };
        assert_eq!(
            alpha["exposure_by_agent"][0],
            json!({"agent":"claude-code", "basis":["name-only"]})
        );

        let alpha_id = alpha["skill_id"].as_str().unwrap();
        for (agent, baseline_count) in [
            (AgentKind::ClaudeCode, 3),
            (AgentKind::Codex, 3),
            (AgentKind::Hermes, 3),
        ] {
            for mode in [
                None,
                Some(CatalogVisibility::NameOnly),
                Some(CatalogVisibility::UserInvocableOnly),
                Some(CatalogVisibility::Off),
                Some(CatalogVisibility::NotDiscovered),
                Some(CatalogVisibility::Unknown),
            ] {
                let mut invalid = scan.clone();
                let placement = invalid
                    .placements
                    .iter_mut()
                    .find(|p| p.agent == Some(agent) && p.skill_id == alpha_id)
                    .unwrap();
                placement.default_exposed = true;
                let records = match agent {
                    AgentKind::ClaudeCode => {
                        &mut invalid.native_visibility.as_mut().unwrap().placements
                    }
                    AgentKind::Codex => &mut invalid.codex_visibility.as_mut().unwrap().placements,
                    AgentKind::Hermes => {
                        &mut invalid.hermes_visibility.as_mut().unwrap().placements
                    }
                    _ => unreachable!(),
                };
                if let Some(mode) = mode {
                    records.insert(placement.id.clone(), mode);
                } else {
                    records.remove(&placement.id);
                }
                let ranked = overlap(&invalid);
                let common = ranked["items"][0]["common_agents"].as_array().unwrap();
                let valid =
                    agent == AgentKind::ClaudeCode && mode == Some(CatalogVisibility::NameOnly);
                assert_eq!(
                    common.len(),
                    baseline_count + usize::from(valid),
                    "{agent:?} {mode:?}"
                );
                assert_eq!(common.contains(&json!(agent.id())), valid);
            }
        }

        let primary = scan
            .skills
            .iter_mut()
            .find(|skill| skill.id == alpha_id)
            .unwrap();
        let mut other_version = primary.clone();
        other_version.content_identity_digest = Some("other-version".into());
        other_version.metadata.model_invocation =
            crate::claude_visibility::ModelInvocation::Automatic;
        scan.skill_content_variants
            .as_mut()
            .unwrap()
            .push(other_version.clone());
        let mut alternate = scan
            .placements
            .iter()
            .find(|p| p.agent == Some(AgentKind::ClaudeCode) && p.skill_id == alpha_id)
            .unwrap()
            .clone();
        alternate.id = "alternate".into();
        alternate
            .content_identity_digest
            .clone_from(&other_version.content_identity_digest);
        scan.native_visibility
            .as_mut()
            .unwrap()
            .placements
            .insert(alternate.id.clone(), CatalogVisibility::NameOnly);
        scan.placements.push(alternate);
        let with_alternate = overlap(&scan);
        assert_eq!(with_alternate, baseline);
        scan.skills
            .iter_mut()
            .find(|skill| skill.id == alpha_id)
            .unwrap()
            .metadata
            .model_invocation = crate::claude_visibility::ModelInvocation::ExplicitOnly;
        assert_eq!(
            overlap(&scan)["items"][0]["common_agents"],
            json!(["codex", "hermes", "pi"])
        );

        let mut source_only = scan
            .placements
            .iter()
            .find(|p| p.agent == Some(AgentKind::Pi) && p.skill_id == alpha_id)
            .unwrap()
            .clone();
        source_only.agent = None;
        source_only.id = "source-only".into();
        scan.placements.retain(|p| {
            p.agent
                == if p.skill_id == alpha_id {
                    Some(AgentKind::Pi)
                } else {
                    Some(AgentKind::Hermes)
                }
        });
        scan.placements.push(source_only);
        assert_eq!(
            overlap(&scan),
            json!({"candidate_count":0, "returned_count":0, "truncated":false, "items":[]})
        );
    }

    #[test]
    fn facts_use_only_qualifying_placements_and_observed_positive_stages() {
        let (_home, mut scan) = fixture();
        let alpha = scan.skills.iter().find(|skill| skill.name == LEFT).unwrap();
        let mut originals = scan
            .placements
            .iter_mut()
            .filter(|p| p.skill_id == alpha.id && p.agent == Some(AgentKind::Pi));
        let original = originals.next().unwrap();
        let measurement = scan.entrypoint_bytes[&original.id]
            .frontmatter_bytes
            .unwrap();
        let mut extra = Vec::new();
        for (id, measured) in [
            ("no-frontmatter", Some(BODY)),
            ("unclosed-frontmatter", Some("---\n")),
            ("no-measurement", None),
            ("ordinary-copy", None),
            ("other-agent", Some("---\nshould not count\n---\n")),
            ("unverified", Some("---\nshould not count\n---\n")),
            ("not-exposed", None),
            ("identity-missing", None),
            ("identity-empty", None),
        ] {
            let mut placement = original.clone();
            placement.id = id.into();
            if id == "other-agent" {
                placement.agent = Some(AgentKind::Cursor);
            }
            if id == "unverified" {
                placement.entrypoint_digest = None;
            }
            if id == "not-exposed" {
                placement.default_exposed = false;
            }
            if id == "identity-missing" {
                placement.content_identity_digest = None;
            }
            if id == "identity-empty" {
                placement.content_identity_digest = Some(String::new());
            }
            if let Some(body) = measured {
                scan.entrypoint_bytes
                    .insert(id.into(), crate::footprint::EntrypointBytes::measure(body));
            } else if id == "ordinary-copy" {
                let bytes = scan.entrypoint_bytes[&original.id].clone();
                scan.entrypoint_bytes.insert(id.into(), bytes);
            }
            extra.push(placement);
        }
        extra.push(original.clone());
        scan.placements.retain(|p| p.agent == Some(AgentKind::Pi));
        scan.placements.extend(extra);
        for (agent, stage, quality, event_count) in [
            (
                AgentKind::Pi,
                UsageStage::Outcome,
                EvidenceQuality::Observed,
                1,
            ),
            (
                AgentKind::Pi,
                UsageStage::Matched,
                EvidenceQuality::Observed,
                1,
            ),
            (
                AgentKind::Pi,
                UsageStage::Matched,
                EvidenceQuality::Observed,
                2,
            ),
            (
                AgentKind::Pi,
                UsageStage::Loaded,
                EvidenceQuality::Observed,
                1,
            ),
            (
                AgentKind::Pi,
                UsageStage::Applied,
                EvidenceQuality::Inferred,
                1,
            ),
            (
                AgentKind::Pi,
                UsageStage::Applied,
                EvidenceQuality::Observed,
                0,
            ),
            (
                AgentKind::Pi,
                UsageStage::Exposed,
                EvidenceQuality::Observed,
                1,
            ),
            (
                AgentKind::Cursor,
                UsageStage::Applied,
                EvidenceQuality::Observed,
                1,
            ),
        ] {
            scan.usage.push(UsageEvidence {
                agent,
                skill_id: alpha.id.clone(),
                stage,
                quality,
                event_count,
                first_seen_unix: None,
                last_seen_unix: None,
                month_start_unix: None,
                source_path_digest: String::new(),
            });
        }
        let ranked = overlap(&scan);
        assert_eq!(ranked["candidate_count"], 1);
        let pair = &ranked["items"][0];
        let (alpha, other) = if pair["left"]["name"] == LEFT {
            (&pair["left"], &pair["right"])
        } else {
            (&pair["right"], &pair["left"])
        };
        assert_eq!(alpha["exposed_placement_count"], 5);
        assert_eq!(alpha["exposed_frontmatter_bytes"], measurement * 2);
        assert_eq!(alpha["frontmatter_unknown_placement_count"], 2);
        assert_eq!(
            alpha["observed_usage"],
            json!([{"agent":"pi","stages":["matched","loaded","outcome"]}])
        );
        assert_eq!(other["observed_usage"], json!([]));
    }
}
