use super::*;

pub(super) fn verified_skill_placement_load(
    scan_id: &ScanId,
    scan: &ScanResult,
    state_dir: &Path,
    matched: &crate::query::FindMatch,
    ambiguity_retry_argv: Option<Vec<String>>,
    selected_placement_id: Option<&str>,
) -> Result<Value> {
    let blocked = |reason, path, expected_digest, actual_digest| SkillLoadBlocked {
        reason,
        skill_id: matched.skill_id.clone(),
        skill_name: matched.name.clone(),
        path,
        roster_state: matched.roster_state.clone(),
        mutation_scopes: matched
            .mutation_scopes
            .iter()
            .map(|scope| scope.id().to_owned())
            .collect(),
        expected_digest,
        actual_digest,
        retry_argv: ambiguity_retry_argv.clone(),
        retrieval: None,
    };

    if matched.variant_count != 1 {
        return Err(blocked("same_name_variants_ambiguous", None, None, None).into());
    }
    if matched.roster_state == "archived" {
        return Err(blocked("archived_skill_not_routable", None, None, None).into());
    }

    let mut placements = scan
        .placements
        .iter()
        .filter(|placement| placement.skill_id == matched.skill_id)
        .filter(|placement| selected_placement_id.is_none_or(|id| placement.id == id))
        .collect::<Vec<_>>();
    // Identity ranking is already complete; prefer the Agent's active surface
    // over inventory-only exact copies before applying the existing safety gates.
    placements.sort_by(|left, right| {
        (!left.default_exposed, &left.entrypoint).cmp(&(!right.default_exposed, &right.entrypoint))
    });
    if placements.is_empty() {
        return Err(blocked("placement_missing_from_snapshot", None, None, None).into());
    }
    if placements.iter().all(|placement| {
        placement
            .mutation_scope
            .is_none_or(|scope| scope == scan::MutationScope::UntrustedExternal)
    }) {
        return Err(blocked("untrusted_external_source", None, None, None).into());
    }
    if placements.iter().all(|placement| {
        placement.fingerprint_completeness != scan::FingerprintCompleteness::Complete
    }) {
        return Err(blocked("package_fingerprint_incomplete", None, None, None).into());
    }
    if placements
        .iter()
        .filter(|placement| {
            placement
                .mutation_scope
                .is_some_and(|scope| scope != scan::MutationScope::UntrustedExternal)
                && placement.fingerprint_completeness == scan::FingerprintCompleteness::Complete
        })
        .all(|placement| placement.entrypoint_digest.is_none())
    {
        return Err(blocked("legacy_snapshot_requires_rescan", None, None, None).into());
    }

    // Retry only frozen exact package copies. Each attempt runs the full fresh
    // verifier below; neither a shared declared ID nor routing equivalence can
    // substitute for matching package bytes. An explicit placement never retries.
    if selected_placement_id.is_none() {
        let eligible = placements
            .iter()
            .copied()
            .filter(|placement| {
                placement
                    .mutation_scope
                    .is_some_and(|scope| scope != scan::MutationScope::UntrustedExternal)
                    && placement.fingerprint_completeness == scan::FingerprintCompleteness::Complete
                    && placement.entrypoint_digest.is_some()
            })
            .collect::<Vec<_>>();
        if let Some(preferred) = eligible.first() {
            let mut first_error = None;
            for placement in eligible.iter().filter(|placement| {
                placement.content_digest == preferred.content_digest
                    && placement.content_identity_digest == preferred.content_identity_digest
                    && placement.entrypoint_digest == preferred.entrypoint_digest
            }) {
                match verified_skill_placement_load(
                    scan_id,
                    scan,
                    state_dir,
                    matched,
                    ambiguity_retry_argv.clone(),
                    Some(&placement.id),
                ) {
                    Ok(loaded) => return Ok(loaded),
                    Err(error) => {
                        first_error.get_or_insert(error);
                    }
                }
            }
            if let Some(error) = first_error {
                return Err(error);
            }
        }
    }

    let placement = placements
        .into_iter()
        .find(|placement| {
            placement
                .mutation_scope
                .is_some_and(|scope| scope != scan::MutationScope::UntrustedExternal)
                && placement.fingerprint_completeness == scan::FingerprintCompleteness::Complete
                && placement.entrypoint_digest.is_some()
        })
        .ok_or_else(|| blocked("eligible_placement_missing", None, None, None))?;
    let observed = scan
        .observed_skill_for_placement(placement)
        .filter(|_| placement.content_identity_digest.is_some())
        .ok_or_else(|| {
            blocked(
                "placement_routing_identity_missing",
                Some(placement.entrypoint.clone()),
                None,
                None,
            )
        })?;
    let path = placement.entrypoint.clone();
    let expected_entrypoint_digest = placement.entrypoint_digest.clone().ok_or_else(|| {
        blocked(
            "legacy_snapshot_requires_rescan",
            Some(path.clone()),
            None,
            None,
        )
    })?;
    let (content, actual_entrypoint_digest, actual_package_digest) =
        if project_find::is_project(placement) {
            let content = project_find::project_content(placement).map_err(|reason| {
                blocked(
                    reason,
                    Some(path.clone()),
                    Some(expected_entrypoint_digest.clone()),
                    None,
                )
            })?;
            (
                content,
                expected_entrypoint_digest,
                placement.content_digest.clone(),
            )
        } else {
            verify_user_skill_content(
                scan,
                state_dir,
                placement,
                expected_entrypoint_digest,
                &blocked,
            )?
        };

    let read_authority = match placement.mutation_scope {
        Some(scan::MutationScope::Mutable) => "agent_or_managed_root",
        Some(scan::MutationScope::ProviderReadOnly) => "provider_read_only",
        Some(scan::MutationScope::SharedReadOnly) => "shared_agent_root_read_only",
        Some(scan::MutationScope::DurableReadOnly) => "confirmed_durable_read_only",
        Some(scan::MutationScope::ProjectReadOnly) => "project_read_only",
        Some(scan::MutationScope::UntrustedExternal) | None => unreachable!("filtered above"),
    };
    let mut loaded = json!({
        "selection": {
            "rank": matched.rank,
            "skill_id": matched.skill_id,
            "name": observed.name,
            "placement_id": placement.id,
            "content_identity_digest": placement.content_identity_digest,
            "snapshot_id": scan_id,
            "ranking_evidence": crate::query::routing_relevance_evidence(matched),
            "ranking_evidence_scope": "loaded_identity",
            "evidence_quality": matched.evidence_quality,
            "evidence_quality_scope": matched.evidence_quality_scope,
        },
        "content": {
            "path": placement.entrypoint,
            "media_type": "text/markdown; charset=utf-8",
            "byte_length": content.len(),
            "sha256": actual_entrypoint_digest,
            "complete": true,
            "text": content,
        },
        "provenance": project_find::placement_provenance(placement),
        "governance": {
            "roster_state": matched.roster_state,
            "read_authority": read_authority,
            "content_endorsed": false,
            "owned_by_agent": placement.owned_by_agent,
            "mutation_scope": placement.mutation_scope,
            "governable": placement.is_mutable(),
            "provider": placement.provider,
        },
        "verification": {
            "observation_scope": if project_find::is_project(placement) { "project_overlay" } else { "user_snapshot" },
            "identity_matches_snapshot": true,
            "entrypoint_digest_matches_snapshot": true,
            "package_fingerprint_matches_snapshot": true,
            "package_fingerprint_complete": true,
            "package_fingerprint": actual_package_digest,
            "content_limit_bytes": MAX_AGENT_LOADED_SKILL_BYTES,
        },
        "task_success": "not_evaluated",
    });
    if let Some(prior) = &matched.local_usage_prior {
        loaded["selection"]["local_usage_prior"] = json!(prior);
    }
    Ok(loaded)
}

/// Verify a user Snapshot placement selected by ID for an explicit comparison.
pub(super) fn comparison_content(
    scan: &ScanResult,
    state_dir: &Path,
    placement: &scan::SkillPlacement,
) -> Result<String> {
    let observed = scan.observed_skill_for_placement(placement);
    let blocked = |reason, path, expected_digest, actual_digest| SkillLoadBlocked {
        reason,
        skill_id: placement.skill_id.clone(),
        skill_name: observed.map(|skill| skill.name.clone()).unwrap_or_default(),
        path,
        roster_state: "unknown".into(),
        mutation_scopes: placement
            .mutation_scope
            .iter()
            .map(|scope| scope.id().to_owned())
            .collect(),
        expected_digest,
        actual_digest,
        retry_argv: None,
        retrieval: None,
    };
    let reject = |reason| blocked(reason, Some(placement.entrypoint.clone()), None, None);
    if placement.mutation_scope.is_none_or(|scope| {
        matches!(
            scope,
            scan::MutationScope::UntrustedExternal | scan::MutationScope::ProjectReadOnly
        )
    }) {
        return Err(reject("untrusted_external_source").into());
    }
    if placement.fingerprint_completeness != scan::FingerprintCompleteness::Complete {
        return Err(reject("package_fingerprint_incomplete").into());
    }
    if observed.is_none() || placement.content_identity_digest.is_none() {
        return Err(reject("placement_routing_identity_missing").into());
    }
    let digest = placement
        .entrypoint_digest
        .clone()
        .ok_or_else(|| reject("legacy_snapshot_requires_rescan"))?;
    let (content, _, _) = verify_user_skill_content(scan, state_dir, placement, digest, &blocked)?;
    Ok(content)
}

fn verify_user_skill_content(
    scan: &ScanResult,
    state_dir: &Path,
    placement: &scan::SkillPlacement,
    expected_entrypoint_digest: String,
    blocked: &impl Fn(&'static str, Option<PathBuf>, Option<String>, Option<String>) -> SkillLoadBlocked,
) -> Result<(String, String, String)> {
    let path = placement.entrypoint.clone();
    let before = std::fs::canonicalize(&path).map_err(|_| {
        blocked(
            "entrypoint_unreadable",
            Some(path.clone()),
            Some(expected_entrypoint_digest.clone()),
            None,
        )
    })?;
    let mut allowed_roots = scan
        .roots
        .iter()
        .filter(|root| root.kind == RootKind::Skills && root.status == scan::RootStatus::Included)
        .filter_map(|root| std::fs::canonicalize(&root.path).ok())
        .collect::<Vec<_>>();
    if let Ok(library) = std::fs::canonicalize(state_dir.join("library")) {
        allowed_roots.push(library);
    }
    if !before.is_file() || !allowed_roots.iter().any(|root| before.starts_with(root)) {
        return Err(blocked(
            "entrypoint_escapes_approved_roots",
            Some(path.clone()),
            Some(expected_entrypoint_digest),
            None,
        )
        .into());
    }
    placement
        .validated_physical_directory()
        .map_err(|_| blocked("physical_source_drift", Some(path.clone()), None, None))?;
    if before.parent() != placement.physical_directory.as_deref() {
        return Err(blocked("physical_source_drift", Some(path.clone()), None, None).into());
    }
    let metadata = std::fs::metadata(&before).map_err(|_| {
        blocked(
            "entrypoint_unreadable",
            Some(path.clone()),
            Some(expected_entrypoint_digest.clone()),
            None,
        )
    })?;
    if metadata.len() > MAX_AGENT_LOADED_SKILL_BYTES {
        return Err(blocked(
            "entrypoint_exceeds_content_limit",
            Some(path),
            Some(expected_entrypoint_digest),
            None,
        )
        .into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&before)
        .and_then(|file| {
            file.take(MAX_AGENT_LOADED_SKILL_BYTES + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|_| {
            blocked(
                "entrypoint_unreadable",
                Some(path.clone()),
                Some(expected_entrypoint_digest.clone()),
                None,
            )
        })?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_AGENT_LOADED_SKILL_BYTES {
        return Err(blocked(
            "entrypoint_exceeds_content_limit",
            Some(path),
            Some(expected_entrypoint_digest),
            None,
        )
        .into());
    }
    let actual_entrypoint_digest = content_digest(&bytes);
    if actual_entrypoint_digest != expected_entrypoint_digest {
        return Err(blocked(
            "entrypoint_content_drift",
            Some(path),
            Some(expected_entrypoint_digest),
            Some(actual_entrypoint_digest),
        )
        .into());
    }
    let content = String::from_utf8(bytes).map_err(|_| {
        blocked(
            "entrypoint_not_utf8",
            Some(path.clone()),
            Some(expected_entrypoint_digest.clone()),
            Some(actual_entrypoint_digest.clone()),
        )
    })?;
    let (actual_id, actual_package_digest) =
        scan::inspect_skill_identity(&before).map_err(|_| {
            blocked(
                "package_identity_unreadable",
                Some(path.clone()),
                Some(placement.content_digest.clone()),
                None,
            )
        })?;
    let after = std::fs::canonicalize(&path).map_err(|_| {
        blocked(
            "entrypoint_unreadable",
            Some(path.clone()),
            Some(expected_entrypoint_digest.clone()),
            None,
        )
    })?;
    if before != after
        || actual_id != placement.skill_id
        || actual_package_digest != placement.content_digest
    {
        return Err(blocked(
            "package_identity_drift",
            Some(path),
            Some(placement.content_digest.clone()),
            Some(actual_package_digest),
        )
        .into());
    }

    Ok((content, actual_entrypoint_digest, actual_package_digest))
}
