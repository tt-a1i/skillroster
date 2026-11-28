use super::*;

const MAX_HUNKS: usize = 3;
const MAX_LINES: usize = 40;
const MAX_BYTES: usize = 8 * 1024;
const MAX_ALIGNMENT_CELLS: usize = 1024 * 1024;

pub(super) fn report(
    store: &StateStore,
    state_dir: &Path,
    request: ReportRequest<'_>,
    pair: Option<&[String]>,
) -> Result<Value> {
    let Some([left_id, right_id]) = pair else {
        return report_command(store, state_dir, request);
    };
    let ReportRequest::Finding { id, .. } = request else {
        bail!("--diff requires --finding");
    };
    let finding_id = FindingId::parse(id.to_owned())?;
    let finding = store
        .get_finding(&finding_id)?
        .ok_or_else(|| anyhow!("Finding {id} does not exist"))?;
    let report = store
        .get_report(&finding.report_id)?
        .ok_or_else(|| anyhow!("Report {} does not exist", finding.report_id))?;
    let scan: ScanResult = store
        .scan_payload(&report.scan_id)?
        .ok_or_else(|| anyhow!("Snapshot {} is no longer retained", report.scan_id))?;
    require_loaded_snapshot_current(store, &report.scan_id, &scan)?;
    require_content_identity(&scan)?;

    let members = finding.details["affected_placement_ids"]
        .as_array()
        .ok_or_else(|| anyhow!("Finding {id} has no placement scope"))?;
    let select = |placement_id: &str| {
        if !members
            .iter()
            .any(|member| member.as_str() == Some(placement_id))
        {
            bail!("Placement {placement_id} does not belong to Finding {id}");
        }
        scan.placements
            .iter()
            .find(|p| p.id == placement_id)
            .ok_or_else(|| {
                anyhow!(
                    "Placement {placement_id} is missing from Snapshot {}",
                    report.scan_id
                )
            })
    };
    if left_id == right_id {
        bail!("--diff requires two distinct Placement IDs");
    }
    let (left, right) = (select(left_id)?, select(right_id)?);
    let left_text = verified_load::comparison_content(&scan, state_dir, left)?;
    let right_text = verified_load::comparison_content(&scan, state_dir, right)?;

    let mut diff = EntrypointDiff {
        left_placement_id: left_id,
        right_placement_id: right_id,
        state: if left_text != right_text {
            "entrypoint_content"
        } else if left.content_digest != right.content_digest {
            "supporting_package_files"
        } else {
            "identical_package"
        },
        hunks: Vec::new(),
        truncated: false,
    };
    if left_text != right_text {
        diff.compare(&left_text, &right_text)?;
    }
    let mut detail = report_command(store, state_dir, request)?;
    let mut diff = serde_json::to_value(diff)?;
    // Endpoint metadata is shown in full and does not consume the content preview budget.
    diff["left"] = endpoint(left);
    diff["right"] = endpoint(right);
    detail["entrypoint_diff"] = diff;
    Ok(detail)
}

fn endpoint(placement: &scan::SkillPlacement) -> Value {
    json!({
        "agent": placement.agent.map(AgentKind::id),
        "entrypoint": placement.entrypoint,
    })
}

pub(super) fn add_hint(
    object: &mut serde_json::Map<String, Value>,
    scan: &ScanResult,
    state_dir: &Path,
) {
    let Some(resolution) = object.get("resolution") else {
        return;
    };
    if resolution["decision"] != "choose_same_name_variant"
        || resolution["variant_count"] != 2
        || resolution["entrypoint_comparison"]["state"] != "different_across_variants"
    {
        return;
    }
    let members = object["affected_placement_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    let comparable = |variant: &Value| -> Option<String> {
        let observations = variant["observations"].as_array()?;
        let mut placements = scan
            .placements
            .iter()
            .filter(|p| variant["skill_id"] == p.skill_id && members.contains(p.id.as_str()))
            .collect::<Vec<_>>();
        let digest = placements.first()?.entrypoint_digest.as_deref()?;
        if placements
            .iter()
            .any(|p| p.entrypoint_digest.as_deref() != Some(digest))
        {
            return None;
        }
        placements.sort_by_key(|p| (&p.entrypoint, &p.id));
        placements
            .into_iter()
            .find(|p| {
                observations
                    .iter()
                    .find(|item| item["placement_id"] == p.id)
                    .map_or_else(
                        || content_choice::placement_read_state(scan, state_dir, p) == "available",
                        |item| item["read_state"] == "available",
                    )
            })
            .map(|p| p.id.clone())
    };
    let (Some(left), Some(right)) = (
        comparable(&resolution["variants"][0]),
        comparable(&resolution["variants"][1]),
    ) else {
        return;
    };
    let argv = json!([
        "skillroster",
        "report",
        "--finding",
        object["id"],
        "--diff",
        left,
        right
    ]);
    if let Some(resolution) = object.get_mut("resolution") {
        resolution["diff_argv"] = argv;
    }
}

#[derive(serde::Serialize)]
struct EntrypointDiff<'a> {
    left_placement_id: &'a str,
    right_placement_id: &'a str,
    state: &'static str,
    hunks: Vec<Hunk<'a>>,
    truncated: bool,
}

#[derive(serde::Serialize)]
struct Hunk<'a> {
    left_start_line: usize,
    right_start_line: usize,
    lines: Vec<Line<'a>>,
}

#[derive(serde::Serialize)]
struct Line<'a> {
    marker: char,
    text: &'a str,
    has_newline: bool,
}

impl<'a> EntrypointDiff<'a> {
    fn compare(&mut self, left: &'a str, right: &'a str) -> Result<()> {
        let left = left.split_inclusive('\n').collect::<Vec<_>>();
        let right = right.split_inclusive('\n').collect::<Vec<_>>();
        let prefix = left.iter().zip(&right).take_while(|(a, b)| a == b).count();
        let suffix = left[prefix..]
            .iter()
            .rev()
            .zip(right[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let (left, right) = (
            &left[prefix..left.len() - suffix],
            &right[prefix..right.len() - suffix],
        );

        let stride = right.len() + 1;
        let cells = (left.len() + 1).saturating_mul(stride);
        // A very large changed region is shown as one replacement. Preserve
        // exact line alignment for ordinary inputs without quadratic memory
        // growth for a 128 KiB entrypoint containing many short lines.
        let alignment = if !left.is_empty() && !right.is_empty() && cells <= MAX_ALIGNMENT_CELLS {
            let mut lengths = vec![0u16; cells];
            for (i, a) in left.iter().enumerate().rev() {
                for (j, b) in right.iter().enumerate().rev() {
                    let offset = i * stride + j;
                    lengths[offset] = if a == b {
                        1 + lengths[offset + stride + 1]
                    } else {
                        lengths[offset + stride].max(lengths[offset + 1])
                    };
                }
            }
            Some(lengths)
        } else {
            self.truncated = !left.is_empty() && !right.is_empty();
            None
        };

        let (mut i, mut j, mut count) = (0, 0, 0);
        let mut new_hunk = true;
        while i < left.len() || j < right.len() {
            if left.get(i).zip(right.get(j)).is_some_and(|(a, b)| a == b) {
                i += 1;
                j += 1;
                new_hunk = true;
                continue;
            }
            if count == MAX_LINES || (new_hunk && self.hunks.len() == MAX_HUNKS) {
                self.truncated = true;
                break;
            }
            if new_hunk {
                self.hunks.push(Hunk {
                    left_start_line: prefix + i + 1,
                    right_start_line: prefix + j + 1,
                    lines: Vec::new(),
                });
                new_hunk = false;
            }
            let take_left = i < left.len()
                && (j == right.len()
                    || alignment.as_ref().is_none_or(|lengths| {
                        let offset = i * stride + j;
                        lengths[offset + stride] >= lengths[offset + 1]
                    }));
            let (marker, line) = if take_left {
                i += 1;
                ('-', left[i - 1])
            } else {
                j += 1;
                ('+', right[j - 1])
            };
            let text = line.strip_suffix('\n').unwrap_or(line);
            self.hunks
                .last_mut()
                .expect("active hunk")
                .lines
                .push(Line {
                    marker,
                    text,
                    has_newline: text.len() != line.len(),
                });
            // Include JSON escaping and reserve one byte for the longer
            // spelling of false if a later edit sets truncated to true.
            if serde_json::to_vec(self)?.len() > MAX_BYTES - usize::from(self.truncated) {
                let hunk = self.hunks.last_mut().expect("active hunk");
                hunk.lines.pop();
                if hunk.lines.is_empty() {
                    self.hunks.pop();
                }
                self.truncated = true;
                break;
            }
            count += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff<'a>(left: &'a str, right: &'a str) -> EntrypointDiff<'a> {
        let mut diff = EntrypointDiff {
            left_placement_id: "left",
            right_placement_id: "right",
            state: "entrypoint_content",
            hunks: Vec::new(),
            truncated: false,
        };
        diff.compare(left, right).unwrap();
        diff
    }

    #[test]
    fn inserted_lines_change_later_coordinates_and_final_newlines_remain_visible() {
        let diff = diff("title\nanchor\nend", "title\nnew\nanchor\nend\n");
        assert!(!diff.truncated);
        assert_eq!(diff.hunks.len(), 2);
        assert_eq!(diff.hunks[0].left_start_line, 2);
        assert_eq!(diff.hunks[0].right_start_line, 2);
        assert_eq!(diff.hunks[0].lines[0].marker, '+');
        assert_eq!(diff.hunks[1].left_start_line, 3);
        assert_eq!(diff.hunks[1].right_start_line, 4);
        assert!(!diff.hunks[1].lines[0].has_newline);
        assert!(diff.hunks[1].lines[1].has_newline);
    }

    #[test]
    fn large_alignment_and_escaped_output_stay_bounded() {
        let left = "left\n".repeat(20_000);
        let right = "right\n".repeat(20_000);
        let large = diff(&left, &right);
        assert!(large.truncated);
        assert_eq!(large.hunks[0].lines.len(), MAX_LINES);
        let left = "\x1b".repeat(1500);
        let right = "replacement";
        let escaped = diff(&left, right);
        assert!(escaped.truncated);
        assert!(serde_json::to_vec(&escaped).unwrap().len() <= MAX_BYTES);
    }
}
