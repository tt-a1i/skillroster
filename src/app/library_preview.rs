use super::*;

pub(super) fn plan(
    store: &StateStore,
    state_dir: &Path,
    args: &crate::cli::PlanArgs,
    action_context: &ActionContext,
) -> Result<Value> {
    let input = json!({
        "schema_version": 1,
        "finding_library_changes": [{
            "finding_id": args.finding,
            "canonical_placement_id": args.keep_placement,
            "requested_state": "managed"
        }]
    });
    prepare_plan(
        store,
        state_dir,
        input,
        PlanOrigin::Agent,
        None,
        &action_context.command_argv_prefix(),
        None,
    )
}

pub(super) fn finding_planning(
    finding: &FindingRecord,
    scan_id: &ScanId,
    latest_scan_id: &ScanId,
    scan: &ScanResult,
    full: bool,
) -> Option<Value> {
    let (_, placement_ids) = exact_duplicate_finding_scope(finding, scan).ok()?;
    if scan_id != latest_scan_id {
        return Some(json!({
            "supported": false,
            "reason": "stale_finding",
            "snapshot_id": scan_id,
            "latest_snapshot_id": latest_scan_id
        }));
    }
    let affected = placement_ids
        .iter()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    let protected = scan
        .placements
        .iter()
        .filter(|placement| affected.contains(placement.id.as_str()) && !placement.is_mutable())
        .collect::<Vec<_>>();
    let protected_count = protected.len();
    if !protected.is_empty() {
        let (reason, next_step) = read_only_placement_reason(&protected);
        let authority = placement_authority_summary(&protected);
        let blocked_placements = protected
            .iter()
            .take(5)
            .map(|placement| {
                json!({
                    "placement_id": placement.id,
                    "owned_by_agent": placement.owned_by_agent,
                    "mutation_scope": placement.mutation_scope,
                    "provider": placement.provider
                })
            })
            .collect::<Vec<_>>();
        return Some(json!({
            "supported": false,
            "reason": reason,
            "snapshot_id": scan_id,
            "protected_placement_count": protected_count,
            "blocked_placements": blocked_placements,
            "blocked_placements_truncated": protected_count > 5,
            "owned_by_agent": authority.owned_by_agent,
            "mutation_scopes": authority.mutation_scopes,
            "next_step": next_step
        }));
    }
    let mut candidates = canonical_candidates(scan, &affected);
    candidates.sort_by(|left, right| (left.0, &left.1).cmp(&(right.0, &right.1)));
    let candidate_count = candidates.len();
    let mut choices = candidates.iter().collect::<Vec<_>>();
    choices.sort_by(|left, right| left.1.cmp(&right.1));
    let choices = choices
        .into_iter()
        .take(if full { usize::MAX } else { 10 })
        .map(|(_, _, candidate)| {
            let mut choice = candidate.clone();
            choice["preview_argv"] = json!([
                "skillroster",
                "plan",
                "--finding",
                finding.id,
                "--keep-placement",
                candidate["placement_id"]
            ]);
            choice
        })
        .collect::<Vec<_>>();
    let candidates = candidates
        .into_iter()
        .take(5)
        .map(|(_, _, value)| value)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return None;
    }
    Some(json!({
        "supported": true,
        "decision": "consolidate_exact_duplicates",
        "snapshot_id": scan_id,
        "request_field": "finding_library_changes",
        "allowed_requested_states": ["managed", "hosted"],
        "canonical_candidate_count": candidate_count,
        "canonical_candidates_truncated": candidate_count > 5,
        "canonical_candidates": candidates,
        "keep_placement_choices_truncated": choices.len() < candidate_count,
        "keep_placement_choices": choices,
        "plan_request_template": {
            "schema_version": 1,
            "finding_library_changes": [{
                "finding_id": finding.id,
                "canonical_placement_id": "<choose a canonical_candidates placement_id>",
                "requested_state": "<managed|hosted>"
            }]
        }
    }))
}

fn canonical_candidates(scan: &ScanResult, affected: &BTreeSet<&str>) -> Vec<(u8, String, Value)> {
    let mut physical_groups =
        std::collections::BTreeMap::<PathBuf, Vec<&scan::SkillPlacement>>::new();
    for placement in scan
        .placements
        .iter()
        .filter(|placement| affected.contains(placement.id.as_str()) && placement.is_mutable())
    {
        physical_groups
            .entry(placement.physical_directory_or_logical().to_path_buf())
            .or_default()
            .push(placement);
    }
    physical_groups
        .into_values()
        .filter_map(|placements| {
            let placement = placements
                .into_iter()
                .find(|placement| placement_owns_physical_source(placement))?;
            let (rank, reason) = if placement.agent.is_none() && !placement.default_exposed {
                (0_u8, "non_exposed_source")
            } else if !placement.default_exposed {
                (1_u8, "non_exposed_owned_placement")
            } else {
                (2_u8, "agent_owned_placement")
            };
            Some((
                rank,
                placement.entrypoint.display().to_string(),
                json!({
                    "placement_id": placement.id,
                    "path": placement.entrypoint,
                    "agent": placement.agent.map(AgentKind::id),
                    "default_exposed": placement.default_exposed,
                    "native_visibility": scan.placement_native_visibility(placement),
                    "governable": placement.is_mutable(),
                    "owned_by_agent": placement.owned_by_agent,
                    "mutation_scope": placement.mutation_scope,
                    "reason": reason
                }),
            ))
        })
        .collect()
}
