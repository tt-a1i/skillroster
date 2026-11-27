use super::*;

pub(super) fn restore_inferred_exposure_ids(
    report: &mut Value,
    scan: &ScanResult,
    scan_id: &ScanId,
    request: ReportRequest<'_>,
) -> Result<()> {
    if !matches!(request, ReportRequest::Exhaustive) {
        return Ok(());
    }
    if let Some(findings) = report["findings"].as_array_mut() {
        for finding in findings {
            if finding["kind"] != json!(crate::query::FindingKind::FiveStageUsageEvidence) {
                continue;
            }
            if let Some(ids) = finding["evidence_ids"].as_array_mut() {
                let references = scan
                    .usage
                    .iter()
                    .map(scan::UsageEvidence::evidence_reference)
                    .chain(
                        scan.coverage
                            .iter()
                            .map(|coverage| format!("coverage:{}", coverage.agent.id())),
                    )
                    .collect::<BTreeSet<_>>();
                *ids = references
                    .iter()
                    .map(|reference| Ok(json!(evidence_id(scan_id, reference)?)))
                    .collect::<Result<Vec<_>>>()?;
            }
        }
    }
    Ok(())
}
