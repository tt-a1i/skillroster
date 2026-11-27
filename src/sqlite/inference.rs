use std::collections::HashMap;

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::model::{EvidenceId, EvidenceKind, EvidenceQuality, EvidenceRecord, ScanId};
use crate::scan::{UsageEvidence, UsageStage};

use super::{StateStore, StorageResult, from_json, invalid_id};

pub(crate) fn is_inferred_exposure(usage: &UsageEvidence) -> bool {
    usage.stage == UsageStage::Exposed && usage.quality == crate::scan::EvidenceQuality::Inferred
}

impl StateStore {
    /// Inferred exposure is diagnostic. Read it from the retained Snapshot
    /// instead of writing another Evidence row for every session-name match.
    pub(crate) fn inferred_exposure_evidence(
        &self,
        scan_id: &ScanId,
    ) -> StorageResult<Vec<EvidenceRecord>> {
        inferred_exposure(&self.connection, Some(scan_id), None)
    }
}

#[derive(Deserialize)]
struct Observations {
    #[serde(default)]
    usage: Vec<UsageEvidence>,
    #[serde(default)]
    skills: Vec<SkillName>,
}

#[derive(Deserialize)]
struct SkillName {
    id: String,
    name: String,
}

pub(super) fn inferred_exposure(
    connection: &Connection,
    scan_id: Option<&ScanId>,
    requested: Option<&EvidenceId>,
) -> StorageResult<Vec<EvidenceRecord>> {
    let mut statement = connection.prepare_cached(
        "SELECT p.scan_id, p.payload_json, COALESCE(p.usage_observed_at, s.completed_at, s.started_at)
         FROM scan_payloads p JOIN scans s ON s.id = p.scan_id
         WHERE p.scan_id = COALESCE(?1, p.scan_id)",
    )?;
    let mut rows = statement.query([scan_id.map(ScanId::as_str)])?;
    let mut records = Vec::new();
    while let Some(row) = rows.next()? {
        let payload = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
        let observations: Observations = from_json(payload)?;
        let scan = ScanId::parse(row.get::<_, String>(0)?).map_err(invalid_id)?;
        let names: HashMap<_, _> = observations
            .skills
            .iter()
            .map(|skill| (skill.id.as_str(), skill.name.as_str()))
            .collect();
        for usage in observations
            .usage
            .iter()
            .filter(|usage| is_inferred_exposure(usage))
        {
            let id = EvidenceId::parse(format!(
                "evidence_{:x}",
                Sha256::digest(format!("{}\0{}", scan.as_str(), usage.evidence_reference())),
            ))
            .map_err(invalid_id)?;
            if requested.is_some_and(|requested| requested != &id) {
                continue;
            }
            let skill_id = &usage.skill_id;
            records.push(EvidenceRecord {
                id,
                scan_id: scan.clone(),
                kind: EvidenceKind::Usage,
                quality: EvidenceQuality::Inferred,
                subject_type: "skill".into(),
                subject_id: skill_id.clone(),
                path: None,
                digest: Some(usage.source_path_digest.clone()),
                details: json!({
                    "agent": usage.agent.id(),
                    "skill_id": skill_id,
                    "skill_name": names.get(skill_id.as_str()).copied().unwrap_or(skill_id),
                    "stage": usage.stage,
                    "quality": usage.quality,
                    "event_count": usage.event_count,
                    "first_seen_unix": usage.first_seen_unix,
                    "last_seen_unix": usage.last_seen_unix,
                    "month_start_unix": usage.month_start_unix,
                    "source_path_digest": usage.source_path_digest,
                }),
                observed_at: row.get(2)?,
            });
            if requested.is_some() {
                return Ok(records);
            }
        }
    }
    Ok(records)
}
