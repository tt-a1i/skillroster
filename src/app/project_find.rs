use std::io;

use super::*;
use crate::anchored_fs::{
    PackageReadBudget, project_directory_entries, read_project_skill_package,
};
use crate::harness::AgentKind;

const MAX_DISCOVERY_DEPTH: usize = 5;
const MAX_DISCOVERY_ENTRIES: usize = 1024;
const MAX_PACKAGE_ENTRIES: usize = 4096;
const MAX_SKILLS: usize = 64;
const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024;

fn package_read_budget() -> PackageReadBudget {
    PackageReadBudget {
        entries: MAX_PACKAGE_ENTRIES,
        bytes: MAX_PACKAGE_BYTES,
    }
}

pub(super) struct ProjectOverlay {
    pub(super) root: PathBuf,
    pub(super) digest: String,
    pub(super) complete: bool,
    pub(super) skills: Vec<scan::ScannedSkill>,
    pub(super) placements: Vec<scan::SkillPlacement>,
    roots: Vec<Value>,
    entrypoint_bytes: BTreeMap<String, crate::footprint::EntrypointBytes>,
}

impl ProjectOverlay {
    pub(super) fn observe(path: &Path) -> Result<Self> {
        let root = std::fs::canonicalize(path)
            .with_context(|| format!("cannot resolve project directory {}", path.display()))?;
        if !root.is_dir() || root.to_str().is_none() {
            bail!(
                "project directory must be a Unicode directory: {}",
                path.display()
            );
        }
        let before = crate::source_policy::capture_identity(&root)?;
        let mut overlay = Self {
            root: root.clone(),
            digest: String::new(),
            complete: true,
            skills: Vec::new(),
            placements: Vec::new(),
            roots: Vec::new(),
            entrypoint_bytes: BTreeMap::new(),
        };
        let mut discovery_entries = MAX_DISCOVERY_ENTRIES;
        let mut package_budget = package_read_budget();
        for (agent, parent) in [
            (AgentKind::Codex, ".agents"),
            (AgentKind::ClaudeCode, ".claude"),
        ] {
            let skill_root = root.join(parent).join("skills");
            let skill_count = overlay.skills.len();
            // The fixed root components and all discovery directories use
            // no-follow opens. Links are never project read grants.
            let (status, detail) =
                match project_directory_entries(&skill_root, &mut discovery_entries) {
                    Ok(entries) => match overlay.discover(
                        &skill_root,
                        &skill_root,
                        agent,
                        0,
                        entries,
                        &mut discovery_entries,
                        &mut package_budget,
                    ) {
                        Ok(()) => ("included", None),
                        Err(error) => {
                            overlay.complete = false;
                            ("incomplete", Some(error.to_string()))
                        }
                    },
                    Err(error) if error.kind() == io::ErrorKind::NotFound => ("missing", None),
                    Err(error) => {
                        overlay.complete = false;
                        ("unavailable", Some(error.to_string()))
                    }
                };
            overlay.roots.push(json!({
                "path": skill_root,
                "agent": agent.id(),
                "status": status,
                "detail": detail,
                "skill_count": overlay.skills.len() - skill_count,
            }));
        }
        let after = crate::source_policy::capture_identity(&root)?;
        if before != after {
            bail!("project directory identity changed during Find");
        }
        overlay.digest = content_digest(&serde_json::to_vec(&json!([
            root,
            overlay.roots,
            overlay
                .placements
                .iter()
                .map(|p| { (&p.id, &p.skill_id, &p.content_digest, &p.entrypoint_digest) })
                .collect::<Vec<_>>()
        ]))?);
        Ok(overlay)
    }

    #[allow(clippy::too_many_arguments)]
    fn discover(
        &mut self,
        root: &Path,
        directory: &Path,
        agent: AgentKind,
        depth: usize,
        entries: Vec<(std::ffi::OsString, cap_std::fs::FileType)>,
        discovery_entries: &mut usize,
        package_budget: &mut PackageReadBudget,
    ) -> io::Result<()> {
        if entries
            .iter()
            .any(|(name, kind)| name == "SKILL.md" && kind.is_file())
        {
            if self.skills.len() == MAX_SKILLS {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "project Skill count limit reached",
                ));
            }
            let hashes = read_project_skill_package(directory, package_budget)?;
            let content = hashes.skill_markdown.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "project SKILL.md changed type during Find",
                )
            })?;
            let entrypoint = directory.join("SKILL.md");
            let basis = entrypoint.to_str().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "project Skill path is not Unicode",
                )
            })?;
            let placement_id = format!(
                "placement_{}",
                content_digest(format!("project-placement\0{basis}").as_bytes())
            );
            let metadata = scan::parse_skill_markdown(&content);
            let skill_id = scan::complete_skill_id(&metadata, &hashes.content_identity_digest);
            let directory_name = directory
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("unnamed");
            let name = metadata
                .name
                .clone()
                .unwrap_or_else(|| directory_name.to_owned());
            let declared_name_matches_directory = metadata
                .name
                .as_ref()
                .map(|name| name.eq_ignore_ascii_case(directory_name));
            self.skills.push(scan::ScannedSkill {
                id: skill_id.clone(),
                name,
                metadata,
                content_digest: hashes.digest.clone(),
                content_identity_digest: Some(hashes.content_identity_digest.clone()),
                digest_algorithm: "sha256-v1".into(),
                summary: scan::summarize_markdown(&content, 320),
                normalized_text: scan::normalize_search_text(&content),
                modified_at_unix: None,
            });
            self.entrypoint_bytes.insert(
                placement_id.clone(),
                crate::footprint::EntrypointBytes::measure(&content),
            );
            self.placements.push(scan::SkillPlacement {
                id: placement_id,
                skill_id,
                agent: Some(agent),
                root: root.to_path_buf(),
                directory: directory.to_path_buf(),
                entrypoint,
                physical_directory: Some(directory.to_path_buf()),
                content_digest: hashes.digest,
                content_identity_digest: Some(hashes.content_identity_digest),
                entrypoint_digest: Some(content_digest(content.as_bytes())),
                entrypoint_read_error: None,
                fingerprint_completeness: scan::FingerprintCompleteness::Complete,
                fingerprint_detail: None,
                link_target: None,
                link_status: scan::LinkStatus::NotLink,
                default_exposed: false,
                owned_by_agent: Some(false),
                mutation_scope: Some(scan::MutationScope::ProjectReadOnly),
                governable: false,
                provider: None,
                executable_files: Vec::new(),
                declared_name_matches_directory,
            });
            return Ok(());
        }
        let mut failure = None;
        for (name, kind) in entries {
            if crate::package_fingerprint::ignored_package_entry_name(&name) {
                continue;
            }
            if kind.is_symlink() || name == "SKILL.md" {
                failure.get_or_insert_with(|| {
                    io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!(
                            "project Skill discovery skipped an unsafe entry: {}",
                            directory.join(&name).display()
                        ),
                    )
                });
                continue;
            }
            if !kind.is_dir() {
                continue;
            }
            if depth == MAX_DISCOVERY_DEPTH {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "project Skill discovery depth limit reached",
                ));
            }
            let child = directory.join(name);
            match project_directory_entries(&child, discovery_entries).and_then(|entries| {
                self.discover(
                    root,
                    &child,
                    agent,
                    depth + 1,
                    entries,
                    discovery_entries,
                    package_budget,
                )
            }) {
                Ok(()) => {}
                Err(error) => {
                    failure.get_or_insert(error);
                    if *discovery_entries == 0
                        || package_budget.entries == 0
                        || package_budget.bytes == 0
                        || self.skills.len() == MAX_SKILLS
                    {
                        break;
                    }
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }

    pub(super) fn facts(&self) -> Value {
        json!({
            "root": self.root,
            "digest": self.digest,
            "complete": self.complete,
            "roots": self.roots,
            "skill_count": self.skills.len(),
        })
    }

    pub(super) fn merge(&self, scan: &mut ScanResult) {
        let mut ids = scan
            .skills
            .iter()
            .map(|skill| skill.id.clone())
            .collect::<BTreeSet<_>>();
        let mut observations = scan
            .routing_skills()
            .map(|skill| (skill.id.clone(), skill.content_identity_digest.clone()))
            .collect::<BTreeSet<_>>();
        for skill in &self.skills {
            if ids.insert(skill.id.clone()) {
                scan.skills.push(skill.clone());
                observations.insert((skill.id.clone(), skill.content_identity_digest.clone()));
            } else if observations.insert((skill.id.clone(), skill.content_identity_digest.clone()))
            {
                scan.skill_content_variants
                    .get_or_insert_default()
                    .push(skill.clone());
            }
        }
        scan.placements.extend(self.placements.iter().cloned());
        scan.entrypoint_bytes.extend(self.entrypoint_bytes.clone());
    }

    pub(super) fn bind_argv(&self, argv: &mut Vec<String>, pin: bool) {
        let Some(index) = argv
            .len()
            .checked_sub(2)
            .filter(|index| argv[*index] == "--")
        else {
            return;
        };
        let mut scope = vec![
            "--project".into(),
            self.root
                .to_str()
                .expect("validated Unicode project root")
                .to_owned(),
        ];
        if pin {
            scope.extend(["--require-project-digest".into(), self.digest.clone()]);
        }
        argv.splice(index..index, scope);
    }
}

pub(super) fn is_project(placement: &scan::SkillPlacement) -> bool {
    placement.mutation_scope == Some(scan::MutationScope::ProjectReadOnly)
}

pub(super) fn project_content(placement: &scan::SkillPlacement) -> Result<String, &'static str> {
    let hashes = read_project_skill_package(&placement.directory, &mut package_read_budget())
        .map_err(|_| "package_identity_unreadable")?;
    let content = hashes.skill_markdown.ok_or("entrypoint_unreadable")?;
    if content.len() as u64 > MAX_AGENT_LOADED_SKILL_BYTES {
        return Err("entrypoint_exceeds_content_limit");
    }
    let entrypoint_digest = content_digest(content.as_bytes());
    if placement.entrypoint_digest.as_deref() != Some(&entrypoint_digest) {
        return Err("entrypoint_content_drift");
    }
    if hashes.digest != placement.content_digest {
        return Err("package_identity_drift");
    }
    Ok(content)
}

pub(super) fn placement_provenance(placement: &scan::SkillPlacement) -> Value {
    json!({
        "scope": if is_project(placement) { "project" } else { "user" },
        "path": placement.entrypoint,
        "root": placement.root,
        "agent": placement.agent.map(AgentKind::id),
        "placement_id": placement.id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_observations_use_scanner_identity_and_recheck_supporting_files() {
        let directory = tempfile::tempdir().unwrap();
        let skill = directory.path().join(".agents/skills/atlas");
        let support = skill.join("reference/chapter.md");
        std::fs::create_dir_all(support.parent().unwrap()).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: atlas\n---\nUse this atlas.\n",
        )
        .unwrap();
        std::fs::write(skill.join("reference-old"), "Older index").unwrap();
        std::fs::write(&support, "Original text").unwrap();

        let original = ProjectOverlay::observe(directory.path()).unwrap();
        assert!(original.complete);
        let placement = &original.placements[0];
        let (id, fingerprint) = scan::inspect_skill_identity(&placement.entrypoint).unwrap();
        assert_eq!(placement.skill_id, id);
        assert_eq!(placement.content_digest, fingerprint);
        assert!(
            project_content(placement)
                .unwrap()
                .contains("Use this atlas")
        );

        std::fs::write(support, "Changed text").unwrap();
        assert_eq!(project_content(placement), Err("package_identity_drift"));
        let updated = ProjectOverlay::observe(directory.path()).unwrap();
        assert_ne!(original.digest, updated.digest);
    }

    #[test]
    fn unsuccessful_package_reads_spend_the_cumulative_budget() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        std::fs::write(root.join("SKILL.md"), "atlas").unwrap();
        let mut budget = PackageReadBudget {
            entries: 4,
            bytes: 3,
        };

        assert!(read_project_skill_package(&root, &mut budget).is_err());
        assert_eq!(budget.bytes, 0);
        assert_eq!(budget.entries, 3);
    }
}
