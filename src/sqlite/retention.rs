use rusqlite::Connection;

use super::StorageResult;

/// Keep comparable inventory, sampled usage and Report generations even
/// when catalog-only Find refreshes occur between governance commands.
pub(super) fn retire_history(connection: &Connection) -> StorageResult<()> {
    connection.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS retained_snapshots (
                scan_id TEXT PRIMARY KEY
             ) WITHOUT ROWID;
             INSERT INTO retained_snapshots
             SELECT id FROM (
                 SELECT id FROM scans WHERE status = 'completed'
                 ORDER BY completed_at DESC, started_at DESC, rowid DESC LIMIT 2
             )
             UNION SELECT scan_id FROM (
                 SELECT p.scan_id FROM scan_payloads p JOIN scans s ON s.id = p.scan_id
                 WHERE s.status = 'completed'
                   AND COALESCE(json_extract(p.payload_json, '$.session_sampling_deferred'), 0) = 0
                 ORDER BY s.completed_at DESC, s.started_at DESC, s.rowid DESC LIMIT 2
             )
             UNION SELECT scan_id FROM (
                 SELECT scan_id FROM reports GROUP BY scan_id
                 ORDER BY MAX(rowid) DESC LIMIT 2
             )
             UNION SELECT scan_id FROM plans
             UNION SELECT snapshot_id FROM snapshot_invalidations
             UNION SELECT snapshot_id FROM source_root_permissions;
             CREATE TEMP TABLE IF NOT EXISTS retired_reports (
                report_id TEXT PRIMARY KEY
             ) WITHOUT ROWID;
             INSERT INTO retired_reports
             SELECT id FROM (
                 SELECT id, scan_id, ROW_NUMBER() OVER (
                     PARTITION BY scan_id ORDER BY created_at DESC, rowid DESC
                 ) AS generation
                 FROM reports
             )
             WHERE (scan_id NOT IN (SELECT scan_id FROM retained_snapshots) OR generation > 2)
               AND id NOT IN (SELECT report_id FROM plans WHERE report_id IS NOT NULL)
               AND id NOT IN (
                   SELECT f.report_id
                   FROM findings f JOIN source_root_permissions p ON p.finding_id = f.id
               );
             ",
    )?;
    remove_retired_reports(connection)?;
    connection.execute_batch(
            "DELETE FROM placements WHERE scan_id NOT IN (SELECT scan_id FROM retained_snapshots);
             DELETE FROM roots WHERE scan_id NOT IN (SELECT scan_id FROM retained_snapshots);
             DELETE FROM evidence
             WHERE scan_id NOT IN (SELECT scan_id FROM retained_snapshots)
               AND id NOT IN (SELECT evidence_id FROM usage_events)
               AND id NOT IN (SELECT evidence_id FROM finding_evidence);
             DELETE FROM scan_payloads WHERE scan_id NOT IN (SELECT scan_id FROM retained_snapshots);
             DELETE FROM scans
             WHERE id NOT IN (SELECT scan_id FROM retained_snapshots)
               AND id NOT IN (SELECT scan_id FROM evidence)
               AND id NOT IN (SELECT first_observed_scan_id FROM source_baselines)
               AND id NOT IN (
                   SELECT id FROM scans WHERE status != 'completed'
                   ORDER BY started_at DESC, rowid DESC LIMIT 2
               );
             DELETE FROM skill_bodies
             WHERE digest NOT IN (
                 SELECT CAST(body.value AS TEXT)
                 FROM scan_payloads p, json_each(p.payload_json, '$.skills') s,
                      json_each(s.value, '$.normalized_text') body
                 WHERE p.compact_bodies AND body.type = 'text'
                 UNION
                 SELECT CAST(body.value AS TEXT)
                 FROM scan_payloads p, json_each(p.payload_json, '$.skill_content_variants') s,
                      json_each(s.value, '$.normalized_text') body
                 WHERE p.compact_bodies AND body.type = 'text'
             );
             DELETE FROM skills_fts
             WHERE rowid IN (
                 SELECT fts_rowid FROM skill_search_keys
                 WHERE skill_id NOT IN (
                     SELECT json_extract(skill.value, '$.id')
                     FROM scan_payloads p, json_each(p.payload_json, '$.skills') skill
                     WHERE json_type(skill.value, '$.id') = 'text'
                       AND p.scan_id IN (
                           SELECT id FROM scans WHERE status = 'completed'
                           ORDER BY completed_at DESC, started_at DESC, rowid DESC LIMIT 2
                       )
                 )
             );
             DELETE FROM skill_search_keys
             WHERE fts_rowid NOT IN (SELECT rowid FROM skills_fts);
             DELETE FROM retained_snapshots;",
        )?;
    Ok(())
}

pub(super) fn retire_superseded_reports(
    connection: &Connection,
    scan_id: &crate::model::ScanId,
) -> StorageResult<()> {
    connection.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS retired_reports (
            report_id TEXT PRIMARY KEY
         ) WITHOUT ROWID;",
    )?;
    connection.execute(
        "INSERT INTO retired_reports
         SELECT id FROM (
             SELECT id FROM reports
             WHERE scan_id = ?1
             ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET 2
         )
         WHERE id NOT IN (SELECT report_id FROM plans WHERE report_id IS NOT NULL)
           AND id NOT IN (
               SELECT f.report_id
               FROM findings f JOIN source_root_permissions p ON p.finding_id = f.id
           )",
        [scan_id.as_str()],
    )?;
    remove_retired_reports(connection)
}

fn remove_retired_reports(connection: &Connection) -> StorageResult<()> {
    connection.execute_batch(
        "DELETE FROM finding_evidence WHERE finding_id IN (
             SELECT id FROM findings WHERE report_id IN (SELECT report_id FROM retired_reports)
         );
         DELETE FROM findings WHERE report_id IN (SELECT report_id FROM retired_reports);
         DELETE FROM reports WHERE id IN (SELECT report_id FROM retired_reports);
         DELETE FROM retired_reports;",
    )?;
    Ok(())
}
