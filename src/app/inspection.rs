use super::*;

mod comparison;

pub(super) fn read_command(
    action_context: &ActionContext,
    home: &Path,
    state_dir: &Path,
    roots: &[String],
    sources: &[PathBuf],
    find: Option<&crate::cli::FindArgs>,
) -> Result<Output> {
    let project = find
        .and_then(|args| args.project.as_deref())
        .map(project_find::ProjectOverlay::observe)
        .transpose()?;
    let database = state_dir.join("skillroster.db");
    for exclusive in [false, true] {
        let _guard = change::StateLock::for_inspection(state_dir, exclusive)?;
        if !exclusive && StateStore::requires_migration(&database)? {
            continue;
        }
        let store = StateStore::open(&database)?;
        state_security::secure_state_layout(state_dir)?;
        let latest = store.latest_scan_payload::<ScanResult>()?;
        let automatic = find.is_none_or(|args| args.refresh);
        if let Some(args) = find {
            if let Some((id, _)) = &latest {
                require_find_id(args, id, project.as_ref())?;
            }
            if let Some(project) = &project {
                validate_project_find_request(args, latest.as_ref().map(|(id, _)| id), project)?;
            }
            if latest.is_none() && !automatic {
                bail!("no completed Snapshot; run skillroster scan first");
            }
        }
        let mut warnings = Vec::new();
        let mut scanned = false;
        let (id, snapshot) = if !automatic
            && find.is_some_and(|args| args.require_snapshot.is_none())
        {
            let (id, snapshot) = latest.expect("unbound CLI read requires a Snapshot");
            require_loaded_snapshot_current(&store, &id, &snapshot)?;
            require_content_identity(&snapshot)?;
            (id, snapshot)
        } else {
            // A pin may inspect an already approved temporary source in that
            // Snapshot. Only an explicit invocation may use it for a new Scan.
            let frozen = latest
                .as_ref()
                .and_then(|(_, scan)| scan.snapshot_configuration.as_ref());
            let pinned = find.is_some_and(|args| args.require_snapshot.is_some());
            let sources = if pinned && sources.is_empty() {
                frozen.map_or(sources, |config| config.explicit_source_roots.as_slice())
            } else {
                sources
            };
            let mut scope = ScanScope::new(
                &store,
                home,
                state_dir,
                parse_explicit_roots(roots)?,
                parse_source_roots(sources)?,
            )?;
            if pinned && frozen != Some(&scope.configuration) {
                return Err(ContentIdentityRescanRequired {
                    reason: "filesystem_snapshot_changed",
                }
                .into());
            }
            let before = scan::filesystem_fingerprint(&scope.options)?;
            let current = scope.validate(&store, latest.as_ref(), before.as_ref(), find.is_none());
            match current {
                Ok(()) => latest.expect("validated existing Snapshot"),
                Err(error) if automatic && refreshable(&error) => {
                    if !exclusive {
                        continue;
                    }
                    scope.options.include_session_evidence = find.is_none();
                    let saved = scope.save(&store, before, latest.map(|(_, scan)| scan), true)?;
                    warnings = compact_scan_warnings(saved.1.warnings.clone());
                    scanned = true;
                    saved
                }
                Err(error) => return Err(error),
            }
        };
        if let Some(args) = find {
            let deferred = snapshot.session_sampling_deferred;
            let (mut result, actions) =
                find_command(&store, state_dir, args, id, snapshot, project.as_ref())?;
            result["scan_performed"] = json!(scanned);
            result["session_sampling_deferred"] = json!(deferred);
            return command_output(action_context, state_dir, "find", result, warnings, actions);
        }
        let mut report =
            match cached_report(&store, &id, &snapshot, ReportRequest::Check, exclusive)? {
                Some(report) => report,
                None if !exclusive => continue,
                None => report_command(&store, state_dir, ReportRequest::Check)?,
            };
        let actions = check_actions(&report);
        report["scan_performed"] = json!(scanned);
        let previous = store.previous_full_scan_inventory(&id)?;
        report["changes_since_previous"] = comparison::summarize(&snapshot, previous.as_ref());
        report["project_local_skill_roots"] =
            json!(project_local_skill_roots(home, roots, sources)?);
        return command_output(
            action_context,
            state_dir,
            "check",
            report,
            warnings,
            actions,
        );
    }
    unreachable!("exclusive recheck completes or returns an error")
}

fn check_actions(report: &Value) -> Vec<SuggestedAction> {
    let mut actions = report_actions(report, ReportRequest::Check);
    if let Some(id) = report
        .pointer("/group_review/items/0/finding_id")
        .and_then(Value::as_str)
    {
        actions.retain(|action| {
            action.action != "view_finding" || action.argv.get(3).is_none_or(|arg| arg != id)
        });
        actions.insert(
            0,
            action(
                "view_finding",
                &["report", "--finding", id, "--json"],
                false,
                false,
                "named_group_selected",
            ),
        );
    }
    actions
}

fn refreshable(error: &anyhow::Error) -> bool {
    error.is::<SnapshotRescanRequired>()
        || error.is::<SourceRootSnapshotRescanRequired>()
        || error.is::<ContentIdentityRescanRequired>()
}

struct ScanScope {
    options: ScanOptions,
    configuration: scan::SnapshotConfiguration,
    frozen_permissions: Vec<crate::source_policy::FrozenSourceRoot>,
}

impl ScanScope {
    fn new(
        store: &StateStore,
        home: &Path,
        state_dir: &Path,
        explicit: Vec<ExplicitSkillRoot>,
        source_roots: Vec<PathBuf>,
    ) -> Result<Self> {
        let configuration = snapshot_configuration(home, &explicit, &source_roots)?;
        let frozen_permissions = crate::source_policy::freeze_active_roots(store)?;
        let durable_read_roots = frozen_permissions
            .iter()
            .filter(|root| root.state == crate::source_policy::SourceRootState::Active)
            .filter_map(|root| {
                root.resolved_path
                    .clone()
                    .map(|path| crate::scan::DurableReadRoot {
                        permission_id: root.permission.id.as_str().to_owned(),
                        path,
                        identity: root.permission.identity.clone(),
                    })
            })
            .collect::<Vec<_>>();
        let mut options = ScanOptions::for_home(home);
        options.explicit_skill_roots = explicit;
        options.explicit_source_roots = source_roots;
        options.durable_read_roots = durable_read_roots;
        options.managed_source_roots = vec![state_dir.join("library")];
        options.excluded_session_agents = store
            .evidence_exclusions()?
            .iter()
            .map(|agent| parse_agent_kind(agent))
            .collect::<Result<_>>()?;
        Ok(Self {
            options,
            configuration,
            frozen_permissions,
        })
    }

    fn validate(
        &self,
        store: &StateStore,
        latest: Option<&(ScanId, ScanResult)>,
        fingerprint: Option<&String>,
        full: bool,
    ) -> Result<()> {
        let (id, scan) = latest.ok_or(ContentIdentityRescanRequired {
            reason: "snapshot_missing",
        })?;
        require_loaded_snapshot_current(store, id, scan)?;
        require_content_identity(scan)?;
        let reason = if scan.filesystem_fingerprint.is_none() {
            "filesystem_snapshot_fingerprint_missing"
        } else if scan.snapshot_configuration.as_ref() != Some(&self.configuration)
            || scan.filesystem_fingerprint.as_ref() != fingerprint
        {
            "filesystem_snapshot_changed"
        } else if !scan.entrypoint_bytes_observed {
            "entrypoint_metadata_missing"
        } else if full && scan.session_sampling_deferred {
            "session_sampling_deferred"
        } else {
            return Ok(());
        };
        Err(ContentIdentityRescanRequired { reason }.into())
    }

    fn save(
        self,
        store: &StateStore,
        before: Option<String>,
        previous: Option<ScanResult>,
        automatic: bool,
    ) -> Result<(ScanId, ScanResult)> {
        let started = Utc::now().timestamp();
        let id = ScanId::new();
        store.save_scan(&ScanRun {
            id: id.clone(),
            started_at: started,
            completed_at: None,
            status: ScanStatus::Running,
            coverage_notes: vec![],
        })?;
        let mut result = match scan::scan_with_fingerprint(&self.options, before) {
            Ok(result) => result,
            Err(error) => {
                store.save_scan(&ScanRun {
                    id,
                    started_at: started,
                    completed_at: Some(Utc::now().timestamp()),
                    status: ScanStatus::Failed,
                    coverage_notes: vec![error.to_string()],
                })?;
                return Err(error.into());
            }
        };
        if automatic && result.filesystem_fingerprint.is_none() {
            store.save_scan(&ScanRun {
                id,
                started_at: started,
                completed_at: Some(Utc::now().timestamp()),
                status: ScanStatus::Failed,
                coverage_notes: vec!["Inventory changed during automatic refresh".into()],
            })?;
            return Err(ContentIdentityRescanRequired {
                reason: "filesystem_snapshot_changed",
            }
            .into());
        }
        result.snapshot_configuration = Some(self.configuration.clone());
        if !self.options.include_session_evidence {
            result.session_sampling_deferred = true;
            if let Some(previous) = previous
                .filter(|scan| scan.snapshot_configuration.as_ref() == Some(&self.configuration))
            {
                let present = result
                    .skills
                    .iter()
                    .map(|skill| skill.id.as_str())
                    .collect::<BTreeSet<_>>();
                result.usage = previous
                    .usage
                    .into_iter()
                    .filter(|usage| {
                        present.contains(usage.skill_id.as_str())
                            && !self.options.excluded_session_agents.contains(&usage.agent)
                    })
                    .collect();
            }
        }
        let post_scan_permissions = match crate::source_policy::freeze_active_roots(store) {
            Ok(permissions) => permissions,
            Err(error) => {
                store.save_scan(&ScanRun {
                    id,
                    started_at: started,
                    completed_at: Some(Utc::now().timestamp()),
                    status: ScanStatus::Failed,
                    coverage_notes: vec![error.to_string()],
                })?;
                return Err(error.into());
            }
        };
        let policy_facts = conservative_source_policy_facts(
            &self.frozen_permissions,
            &post_scan_permissions,
            &result.durable_read_drifted_permission_ids,
        );
        for fact in policy_facts
            .iter()
            .filter(|fact| fact.state != crate::source_policy::SourceRootState::Active)
        {
            result.warnings.push(format!(
                "source-root permission {} is {} and was excluded: {}",
                fact.permission_id,
                serde_json::to_value(fact.state)?
                    .as_str()
                    .unwrap_or("drifted"),
                fact.drift_reason.as_deref().unwrap_or("identity drift")
            ));
        }
        result.source_root_policy = policy_facts;
        store.begin_scan_snapshot()?;
        let persistence = (|| -> Result<()> {
            persist_index(store, &id, &result)?;
            store.save_scan_payload(&id, &result)?;
            store.save_scan(&ScanRun {
                id: id.clone(),
                started_at: started,
                completed_at: Some(Utc::now().timestamp()),
                status: ScanStatus::Completed,
                coverage_notes: result.warnings.clone(),
            })?;
            store.commit_scan_snapshot()?;
            Ok(())
        })();
        if let Err(error) = persistence {
            let rollback_error = store.rollback_scan_snapshot().err();
            store.save_scan(&ScanRun {
                id,
                started_at: started,
                completed_at: Some(Utc::now().timestamp()),
                status: ScanStatus::Failed,
                coverage_notes: vec![error.to_string()],
            })?;
            if let Some(rollback_error) = rollback_error {
                bail!("Scan persistence failed: {error}; rollback failed: {rollback_error}");
            }
            return Err(error);
        }
        Ok((id, result))
    }
}

pub(super) fn bind_routing_overlap(
    id: &ReportId,
    overlap: &crate::query::routing_overlap::RoutingOverlap,
) -> Result<Value> {
    let mut overlap = serde_json::to_value(overlap)?;
    for item in overlap["items"].as_array_mut().expect("ranked pairs") {
        item["detail_argv"] = json!([
            "skillroster",
            "report",
            "--routing-overlap",
            id,
            item["rank"].to_string()
        ]);
    }
    Ok(overlap)
}

fn backfill_routing_overlap(store: &StateStore, id: &ReportId, scan: &ScanResult) -> Result<Value> {
    let overlap = bind_routing_overlap(id, &crate::query::co_exposed_routing_overlap(scan))?;
    store.save_report_routing_overlap(id, &overlap)?;
    Ok(overlap)
}

/// The report command holds the exclusive state lock for legacy backfill.
pub(super) fn routing_overlap_detail(store: &StateStore, id: &str, rank: &str) -> Result<Value> {
    let id = ReportId::parse(id.to_owned())?;
    let rank = rank
        .parse::<usize>()
        .ok()
        .filter(|&rank| rank > 0)
        .ok_or_else(|| anyhow!("Routing overlap rank must be a positive integer"))?;
    let report = store
        .get_report(&id)?
        .ok_or_else(|| anyhow!("Report {id} does not exist or is no longer retained"))?;
    let missing_snapshot = || anyhow!("Snapshot {} is no longer retained", report.scan_id);
    let (scan, overlap) = if report.summary["co_exposed_routing_overlap"].is_object() {
        let scan = store
            .scan_metadata(&report.scan_id)?
            .ok_or_else(missing_snapshot)?;
        (scan, report.summary["co_exposed_routing_overlap"].clone())
    } else {
        let scan: ScanResult = store
            .scan_payload(&report.scan_id)?
            .ok_or_else(missing_snapshot)?;
        if scan.content_identity_algorithm.as_deref() != Some(scan::CONTENT_IDENTITY_ALGORITHM) {
            bail!(
                "Snapshot {} has no current content identity evidence for routing overlap",
                report.scan_id
            );
        }
        let overlap = backfill_routing_overlap(store, &id, &scan)?;
        (scan, overlap)
    };
    let items = overlap["items"]
        .as_array()
        .ok_or_else(|| anyhow!("Report {id} has an invalid routing overlap ranking"))?;
    let mut pair = items
        .get(rank - 1)
        .cloned()
        .filter(|pair| pair["rank"] == rank)
        .ok_or_else(|| {
            anyhow!(
                "Routing overlap rank {rank} is out of range for Report {id} ({} pairs returned)",
                items.len()
            )
        })?;
    crate::query::routing_overlap::add_detail(&scan, &mut pair)?;
    Ok(json!({
        "report_id": id,
        "snapshot_id": report.scan_id,
        "pair": pair,
        "session_sampling_deferred": scan.session_sampling_deferred,
        "files_changed": false,
    }))
}

pub(super) fn cached_report(
    store: &StateStore,
    scan_id: &ScanId,
    scan: &ScanResult,
    request: ReportRequest<'_>,
    exclusive: bool,
) -> Result<Option<Value>> {
    if let Some(existing) = store.latest_report()? {
        if existing.scan_id == *scan_id
            && existing.summary["session_coverage_presentation_version"].as_u64()
                == Some(u64::from(SESSION_COVERAGE_PRESENTATION_VERSION))
            && report_supports_source_confirmation_kind(&existing)
            && report_supports_finding_decision_fields(&existing)
            && existing.summary["exposed_metadata_footprint"].is_object()
            && existing.summary["overview"].is_object()
            && existing.summary["semantic_overlap_candidates"].is_object()
            && (scan.native_visibility.is_none()
                || existing.summary["native_visibility"].is_object())
            && (scan.codex_visibility.is_none() || existing.summary["codex_visibility"].is_object())
            && (scan.hermes_visibility.is_none()
                || existing.summary["hermes_visibility"].is_object())
        {
            let mut report = existing.summary;
            let needs_routing_overlap = matches!(request, ReportRequest::Check)
                && !report["co_exposed_routing_overlap"].is_object();
            if !exclusive && (!report["group_review"].is_object() || needs_routing_overlap) {
                return Ok(None);
            }
            if !report["group_review"].is_object() {
                let findings = report["findings"].as_array().expect("validated Report");
                let group_review = crate::query::group_review::summarize(scan, findings);
                store.save_report_group_review(&existing.id, &group_review)?;
                report["group_review"] = group_review;
            }
            if needs_routing_overlap {
                report["co_exposed_routing_overlap"] =
                    backfill_routing_overlap(store, &existing.id, scan)?;
            }
            report["shared_adoption"] = json!(shared_adoption::guidance(scan, scan_id));
            restore_inferred_exposure_ids(&mut report, scan, scan_id, request)?;
            return Ok(Some(select_report_view(&report, request)));
        }
    }
    Ok(None)
}

/// Init already holds the exclusive state lock.
pub(super) fn ensure_snapshot(
    store: &StateStore,
    home: &Path,
    state_dir: &Path,
    roots: &[String],
    sources: &[PathBuf],
) -> Result<()> {
    let scope = ScanScope::new(
        store,
        home,
        state_dir,
        parse_explicit_roots(roots)?,
        parse_source_roots(sources)?,
    )?;
    let latest = store.latest_scan_payload::<ScanResult>()?;
    let before = scan::filesystem_fingerprint(&scope.options)?;
    if let Err(error) = scope.validate(store, latest.as_ref(), before.as_ref(), true) {
        if !refreshable(&error) {
            return Err(error);
        }
        scope.save(store, before, None, true)?;
    }
    Ok(())
}

fn snapshot_configuration(
    home: &Path,
    explicit: &[ExplicitSkillRoot],
    source_roots: &[PathBuf],
) -> Result<crate::scan::SnapshotConfiguration> {
    let normalize = |path: &Path| -> std::io::Result<PathBuf> {
        std::fs::canonicalize(path).or_else(|_| {
            let mut normalized = PathBuf::new();
            for component in std::path::absolute(path)?.components() {
                match component {
                    std::path::Component::CurDir => {}
                    std::path::Component::ParentDir => {
                        normalized.pop();
                    }
                    other => normalized.push(other.as_os_str()),
                }
            }
            Ok(normalized)
        })
    };
    let mut explicit_skill_roots = explicit
        .iter()
        .map(|root| {
            Ok(ExplicitSkillRoot {
                agent: root.agent,
                path: normalize(&root.path)?,
            })
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    explicit_skill_roots.sort_by(|a, b| (a.agent, &a.path).cmp(&(b.agent, &b.path)));
    explicit_skill_roots.dedup();
    let mut explicit_source_roots = source_roots
        .iter()
        .map(|path| normalize(path))
        .collect::<std::io::Result<Vec<_>>>()?;
    explicit_source_roots.sort();
    explicit_source_roots.dedup();
    Ok(crate::scan::SnapshotConfiguration {
        home: normalize(home)?,
        explicit_skill_roots,
        explicit_source_roots,
    })
}

fn project_local_skill_roots(
    home: &Path,
    explicit: &[String],
    sources: &[PathBuf],
) -> Result<Vec<Value>> {
    let selected = parse_explicit_roots(explicit)?
        .into_iter()
        .map(|root| root.path)
        .chain(sources.iter().cloned())
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .collect::<std::collections::BTreeSet<_>>();
    let cwd = std::env::current_dir()?;
    if std::fs::canonicalize(&cwd).ok() == std::fs::canonicalize(home).ok() {
        return Ok(Vec::new());
    }
    let mut roots = Vec::new();
    for (agent, relative) in [
        ("codex", ".agents/skills"),
        ("claude-code", ".claude/skills"),
    ] {
        let path = cwd.join(relative);
        // A hint observes only the exact directory path. Do not inspect package
        // contents or traverse a linked project configuration directory.
        let parent = path.parent().expect("fixed project Skill path");
        if std::fs::symlink_metadata(parent)
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
            && std::fs::symlink_metadata(&path)
                .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
        {
            if std::fs::canonicalize(&path)
                .ok()
                .is_some_and(|path| selected.contains(&path))
            {
                continue;
            }
            roots.push(json!({
                "agent": agent, "path": path, "included_in_snapshot": false,
                "contents_read": false, "explicit_selection_required": true,
                "note": "Use find --project . for project task search. Choose --root explicitly to include this directory in inventory; linked source contents require separate read approval.",
                "argv": ["skillroster", "--root", format!("{agent}={}", path.display()), "check", "--json"]
            }));
        }
    }
    Ok(roots)
}

pub(super) fn scan_command(
    store: &StateStore,
    home: &Path,
    state_dir: &Path,
    explicit: Vec<ExplicitSkillRoot>,
    source_roots: Vec<PathBuf>,
    summary: bool,
) -> Result<(Value, Vec<String>)> {
    let scope = ScanScope::new(store, home, state_dir, explicit, source_roots)?;
    let before = scan::filesystem_fingerprint(&scope.options).ok().flatten();
    let (id, result) = scope.save(store, before, None, false)?;
    let agents_checked = result
        .roots
        .iter()
        .filter_map(|root| root.agent)
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let warnings = compact_scan_warnings(result.warnings.clone());
    let public_result = if summary {
        scan_summary_value(&id, agents_checked, &result)?
    } else {
        let roots = result
            .roots
            .iter()
            .map(|root| {
                let mut value = json!(root);
                value["agent"] = json!(root.agent.map(AgentKind::id));
                value
            })
            .collect::<Vec<_>>();
        let coverage = result
            .coverage
            .iter()
            .map(session_coverage_details)
            .collect::<Result<Vec<_>>>()?;
        json!({
            "snapshot_id": &id,
            "agents_checked": agents_checked,
            "skill_count": result.skills.len(),
            "placement_count": result.placements.len(),
            "default_exposure": result.placements.iter().filter(|p| p.default_exposed).count(),
            "exposed_metadata_footprint": crate::footprint::exposed(&result),
            "native_visibility": result.native_visibility.as_ref().map(|visibility| visibility.summary()),
            "codex_visibility": result.codex_visibility.as_ref().map(|visibility| visibility.summary()),
            "hermes_visibility": result.hermes_visibility.as_ref().map(|visibility| visibility.summary()),
            "roots": roots,
            "coverage": coverage,
            "source_root_policy": {
                "scope": "exact_local_read_only",
                "content_endorsed": false,
                "evidence_quality_changed": false,
                "governance_authorized": false,
                "permissions": result.source_root_policy,
            },
            "files_changed": false
        })
    };
    Ok((public_result, warnings))
}
