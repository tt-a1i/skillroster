# CLI Experience Specification

SkillRoster has two first-class callers: Agents consume stable JSON, while people may run the same commands directly in a terminal. The two surfaces share facts and safety semantics but never parse or imitate one another.

This specification adapts the useful interaction principles documented in [the Mole CLI research](research/mole-cli-design.md) without adopting Mole's Go implementation, full-screen dashboard, health score, or non-interactive cleanup behavior.

## 1. Experience goals

The CLI must feel trustworthy before it feels clever. In ten seconds, a person should understand:

1. what SkillRoster inspected;
2. what matters most;
3. whether anything changed;
4. what the safe next action is.

Presentation quality is part of product acceptance. The first complete release explicitly excludes interactive and full-screen TUI behavior: no alternate screen, panel navigation, persistent keyboard state, or terminal dashboard. It is not permission to add a GUI, HTML report, daemon, or a second navigation model.

## 2. Output modes

### Agent JSON

CLI Agent calls use explicit `--json`: one versioned JSON document without
prompts, cursor control, ANSI, progress or logs. Optional `mcp` instead uses
newline-delimited JSON-RPC frames whose tool results contain that same envelope.
Piping human commands does not silently select either schema.

### Human TTY

When stdout is an interactive terminal, commands may use semantic color, Unicode status marks, aligned columns, a single updating progress line, and bounded confirmation prompts. Progress writes to stderr so command data remains separable.

### Plain text

Non-TTY output, `TERM=dumb`, CI, or non-empty `NO_COLOR` disables animation, cursor control, and color. Plain output preserves the same headings, status words, IDs, totals, and next actions. Color and icons may reinforce meaning but never carry it alone.

No-argument invocation prints a compact, non-interactive home summary: product name, current state, whether recovery is required, and the three most relevant commands.

## 3. Visual grammar

Every human command follows the same five-part rhythm:

1. **Header:** `SkillRoster · <Command>` and optional current object ID.
2. **Context:** Snapshot, Agent coverage, time window, or Plan state.
3. **Body:** comparable aligned facts, ranked matches, Findings, or operations.
4. **Safety line:** explicit read-only, changed, reversible, blocked, or recovery-required status.
5. **Summary:** completion state, primary numbers, durable ID, and one next action.

Use a restrained semantic palette:

- accent: headings and current selection;
- green: verified success;
- amber: uncertainty, preview, or user attention;
- red: blocked, failed, or recovery required only;
- muted: Evidence details, paths, hints, and secondary counts.

Do not color low observed usage red. Do not show an aggregate health score. Severity always includes text such as `High`, `Medium`, or `Low`.

## 4. Responsive behavior

Human output must be checked at 60, 80, and 120 columns.

- At 120 columns, comparable Agent, Roster, count, and Evidence fields may share a row.
- At 80 columns, use one primary fact per row and wrap supporting Evidence below it.
- At 60 columns, remove decorative separators, shorten labels, and place paths on their own indented line.
- Long paths are middle-truncated in summaries; JSON and Finding drill-down retain the full value.
- Display width accounts for CJK and wide Unicode characters.

When Unicode rendering is unavailable, `✓`, `!`, and `×` fall back to `OK`, `WARN`, and `ERR`.

## 5. Progress and interruption

Long read-only work may show one TTY-only progress line:

```text
⠋ Scanning Hermes · 5/8 agents
```

Progress must describe real stages or measured counts. It must not display 100% until postconditions are complete. Non-TTY mode emits occasional static stage lines only when useful; JSON mode emits none.

Success, cancellation, interruption, timeout, and compensated failure all end with a final summary. Cursor state is restored on every exit path. A partial result states what completed, what did not, and whether any files changed.

Commands that create or reconcile persisted state are serialized behind one
exclusive state lock. First initialization and schema migration use the same
exclusive boundary. True read and detail commands may run together behind the
shared lock once the current schema exists. A lock conflict returns typed `write_locked` with
`retryable: true`; an Agent waits for the active local command to finish and
retries with a bound instead of polling in a tight loop.

## 6. Command experiences

### Home and `setup`

Home separates workflow readiness from optional `agent_integration`. Its current,
missing, outdated, modified, and unsupported target facts reuse Setup inspection;
it creates no Plan. `setup --check --json` exposes those exact targets and both
CLI/Bootstrap versions without preparing a Plan. Standard `setup` still previews
all detected targets, requiring explicit review and Apply. A local current
Bootstrap does not establish that the host loaded it into an existing session.

### `status`

Show state-store health, latest Snapshot age, pending Plans, last Receipt, and recovery state. Do not duplicate the governance report.

### `scan`

Show Agent coverage as it progresses, then independent Skill count, placement count, inaccessible roots, and Snapshot ID. The summary ends with `Read-only · no Agent files changed`.

### `check` and metadata footprint

`check` is the recommended human first call. Missing, invalidated or
configuration- or filesystem-drifted Snapshots trigger one read-only Scan and the compact
Report; current Snapshots are reused. Show `scanned now` or `reused`, core
metrics, up to three review Findings and the same Report next steps. JSON adds
`scan_performed` and retains Snapshot/Report IDs. On the first screen, changed
counts and a few names show additions, removals, content and link changes,
and default exposure before and after. A first or incomparable observation
shows its baseline status. Cached output continues to describe the same pair.
The CLI JSON and MCP `inspect_skills` expose `changes_since_previous` and
`group_review`. After the change summary, Check names up to three same-name
or exact-duplicate groups with their Agents, variant or physical-source count,
and difference scope or planning status. The first Next command opens the
first named Finding.
Within a Skill group, separate Agents with commas and fields with middle
dots. At a narrow width, indent the continuation and preserve the comma when
wrapping the Agent list.

After Skill groups, show one routing overlap pair and its
`skillroster report --routing-overlap REPORT_ID 1` command. Omit both lines
when the list is empty. At 80 columns, a default invocation takes two lines.
Shorten long names by display width and show the first common Agent plus the
number of additional Agents. Keep the original Skill group Next command.
JSON and MCP return up to three ranked pairs in `co_exposed_routing_overlap`.
Finding rows retain `blocked` or `plan available` even when a narrow terminal
shortens their titles. A leading external-link Finding asks for exact-path
review before read permission; it never suggests an automatic fix.

Scan, Report and Check show default-exposed frontmatter and complete SKILL.md
KiB, measured from local UTF-8 disk bytes per Placement, with unknown counts.
Roster Plan previews show before → after for both alongside exposure counts.
Known subtotals never imply complete coverage; the label explicitly states that
runtime tokens are unmeasured. No conversion to estimated token savings.

### `init`

Only human TTY stdin/stdout may use Init; `--json` and piped input are rejected
before state creation, with the explicit Agent setup/confirmation/Apply path.
Refresh facts when required, prepare the ordinary Setup Plan, then show Agent
scope, exact target operations, complete impact, risk and reversibility before
`Enter confirm · Esc cancel`. Confirmation runs standard Apply/Receipt.
Cancellation is a successful no-change result; drift remains blocked. Current
targets calmly print `Up to date` without a Plan. Modified targets explain
`--modified-choice retain-local|adopt-current`, preserving any Agent selector.
After verified Apply show the Receipt, Undo and a copyable Agent prompt.
Escape/arrow sequences cancel as one decision. Allow a short bounded sequence
settling interval, flush remaining terminal input and restore the prior mode
before returning control to the shell.

### `report`

Lead with four counts: independent Skills, placements, default exposure, and observed-use coverage. Show up to three non-informational Findings, then category totals when review items exist. Evidence detail remains behind `report --finding`.

Agent callers use selector-free `report --json` by default; `--summary` is an
explicit alias. The compact payload
contains those four metrics, total Finding count, category totals, and at most
three non-informational Finding summaries. The additive `overview` states
`inventory_empty`, `no_review_items`, or `review_available`, with
informational/review counts and known/explicit Skill-root coverage. Empty or
informational-only reports offer keeping the current setup, retain usage limits,
and leave all Findings accessible through pagination or full export. Cached
Reports missing this overview are rebuilt from the same Snapshot.
Each Finding summary also states the affected
Agent IDs, whether it has a deterministic next step (`plan_available`,
`review_required`, `blocked`, or `read_only`), and whether an applied change can
be undone (`undo_after_apply`, `manual_only`, or `not_governable`). These are
bounded facts, not a semantic claim that the Skill is useful or safe. When the Agent needs another category or an
exhaustive selection surface, it uses `report --findings --json`, optionally
filtered by one `--category` and one `--severity`. That mode returns compact
Finding summaries plus `page.next_offset`; it never suggests planning before a
Finding is selected. `report --full --json` is the explicit exhaustive
diagnostic export and never the bootstrap workflow default.

`report --finding ID --json` defaults to five compact Evidence items. An
explicit `--limit` may request 1–100 rows. Each item combines its stable
Evidence ID, subject, path, quality, and decision facts without repeating
affected-ID, placement, and full Evidence collections.
`report --finding ID --full --json` explicitly returns those complete paged
records. `page.next_offset` is the only pagination cursor; callers request
another page only when the decision still lacks relevant evidence. Counts and
`primary_evidence_id` remain available in the compact first view. An actionable
exact-duplicate Finding also returns a bounded `planning` object with at most
five owned canonical candidates and the semantic `finding_library_changes`
request shape; the complete placement set remains CLI-owned rather than
Agent-copied. A large default-Roster Finding similarly returns a bounded
per-Agent selection preview and the semantic `finding_roster_changes` shape;
complete placement and Roster changes remain CLI-owned. An escaping-link Finding returns observed targets and a required
trust decision instead of a Plan suggestion.

`report --routing-overlap REPORT_ID RANK [--json]` opens the ranked pair
in the specified Report. Show both names, descriptions and declared
triggers, bytes and unknown counts, local listing basis by common Agent,
observed usage stages, Jaccard score, and shared routing terms. Label Claude
Code's `name-only` as name listing. Show “No observed signals” for an empty
usage list. Usage observations belong to the logical Skill across copies.
The command reads frozen Report and Snapshot facts. A missing Report or rank
returns an error.

Same-name detail shows each variant's Agents, entrypoint paths, and Placement
IDs. Two comparable variants with different entrypoints offer a copyable
`report --finding ID --diff LEFT RIGHT` command. Larger groups list IDs for
explicit selection. Diff output always shows the left removal and right
addition endpoints in the requested order, with Agent or Source only, path
ending in `SKILL.md`, and a Placement ID shortened to at least 12 digest
characters. JSON keeps the complete paths and IDs. The body shows bounded,
numbered changes, supporting package differences, or identical content. A
failed check on either side returns an error before showing content.
Exact-duplicate detail lists eligible originals in path order and offers
`plan --finding ID --keep-placement PLACEMENT_ID` for each displayed source.

Human Finding output shows the issue, severity, affected counts, affected
Agents, actionability, reversibility, bounded paths, and any required trust
decision. It must not render a Finding as an empty aggregate report. Finding
lists show the same three decision facts in a shortened line so a person can
decide which item to open next without reading every detail.

Human `report --findings` output shows the matching range, active filters,
stable IDs, impact counts, and next offset. Every line remains bounded at 60,
80, and 120 columns.

### `find`

Use `find --project .` to include the current project's `.agents/skills` and
`.claude/skills` for this call. Pass `project_root` per MCP request. Omitting
the option searches the user Snapshot. Each match identifies its contributing
user or project placements. For a same-name conflict, inspect the variants and
replay the chosen read action. It carries the project directory, project digest
and user Snapshot ID so another project or changed bytes cannot silently take
its place.

Show ranked matches with Skill name, current Roster state, source, concise match
reasons, and same-name variant count. Preserve the original task separately
from repeatable `--hint` retrieval text. A CJK task without hints receives an
actionable lexical-retrieval warning when English metadata may be missed.
The canonical Agent argv puts all Find options before `--` and the verbatim
task after it. Generated continuations use the same shape, so a task beginning
with `-` or matching an option name is never reinterpreted as CLI syntax.
Hints describe the desired surface, object, operation, and state. Results below
the deterministic confidence floor are omitted instead of filling the first
view with incidental body-token matches. Empty results are calm, successful
output. `--load` is an Agent-oriented opt-in that returns the complete verified
Top-1 `SKILL.md` in JSON after roster, trust, path, 128 KiB transport bound,
identity, and drift checks. All loads require specific direct metadata evidence,
including English calls without hints. Small deterministic aliases and a
corroborated capability/domain pair permit concise cross-language hints without
requiring every vendor/suffix token. Generic domain words cannot authorize a
load. A blocked load fails with no instructions while preserving bounded
`error.details.retrieval.matches`, the abstention reason and exact Snapshot.
Find/load never implies activation or
task success.

### `plan`

`plan --finding ID [--core-limit N]` previews ordinary large-Roster governance;
`plan --adopt-shared [--core-limit N]` previews explicit shared adoption. Both
reuse the existing request validation and never Apply. Check presents these
entrances; JSON summaries carry the canonical `planning.request_template`.
Plan help and unknown-field errors name `finding_roster_changes`,
`finding_library_changes` and `adopt_shared_skills` alongside the raw fields.

An exact-duplicate Plan from `--keep-placement` shows the retained path,
the number of paths replaced with links, affected Agents, physical-source and
default-exposure counts before and after, and the immutable Plan ID.

The first Report view exposes `plan_available` when a Plan is available and a
separate `shared_adoption` request template for the explicit adoption choice.
Show its affected consumers, excluded packages, before/after impact, and the
unknown-consumer boundary before confirmation. Large-Roster Findings are per
Agent; show the exact minimum budget when immutable Core exceeds the request.

Show before/after Roster counts, affected Agents and Skills, operation categories, risk, reversibility, exclusions, and blocked preconditions. Finding-derived Roster Plans also show forced, aggregate positive-signal, target-Agent, cross-Agent, and stable-fallback Core counts plus a compact named Core preview for each Agent. Cross-Agent reasons say `elsewhere` in the ordinary CLI; Agent JSON supplies `evidence_scope` and the source `evidence_agents`. At 60, 80, and 120 columns the preview keeps one name, its reason, and the remaining count visible, shortening the name before the evidence label. A fallback- or cross-Agent-dominated selection is explicitly review-required on the Plan and Apply confirmation surfaces. A ready Plan ends with its immutable ID and digest; it performs no mutation. Agent JSON defaults to the bounded summary even when the stored Plan contains hundreds of operations. `plan --show PLAN_ID --json` explicitly returns the exact immutable Core selections and the complete stored operations, changes, and before-state collections for audits or exact-path questions.

### `apply` and `undo`

Human TTY mode repeats the exact Plan or Receipt impact before confirmation.
Undo aggregates recorded operations, affected counts and the Receipt-only
boundary; it links to original Plan detail instead of listing internal backup
paths. Errors known to occur before confirmation report `files_changed: false`
and human `File changes: none.`. Unknown post-mutation outcomes stay unknown. JSON mode never prompts because the calling Agent already obtained user approval. The final summary always includes verification, changed-path count, Receipt ID, and exact Undo availability.

### `setup`

Show the bundled bootstrap version, detected Agents, exact targets, verified
installed version when known, and counts for current, missing,
official-outdated, locally modified, and unsupported states. Installation and
official upgrades remain a normal Plan followed by Apply. A modified copy
stops planning until the user chooses `retain-local` or `adopt-current`; the
Agent must not choose. Unsupported targets remain unchanged and are shown as
blocked. A `preview_ready` JSON result includes the same bounded impact,
operation groups, risk, reversibility, and exact-detail pointer as the Plan
summary. It never embeds operations, file content, or fingerprints; Agents use
`plan --show PLAN_ID --json` only for exact-detail questions.
An incomplete legacy Plan summary is never reused or rewritten. Setup returns a
new decision-complete Plan ID; Status can temporarily retain both pending Plans
as immutable audit records.

## 7. Confirmation language

Prompts name the object and consequence; generic `Continue?` is prohibited.

```text
Apply plan_01K... to 8 Agent Rosters?
12 links create · 7 replace · 9 Skills archive
No canonical Skill content will be deleted.

Enter confirm · Esc cancel
```

Cancellation is a successful no-change outcome. Drift or ambiguity is a blocked outcome, not another prompt and never an invitation to force execution.

## 8. Reference screens

```text
SkillRoster · Scan

  OK    Agents checked       8 / 8
  OK    Independent Skills     137
  OK    Placements              212
  WARN  Findings                 31

  High      4  broken or unsafe exposure
  Medium   18  duplicate or divergent copies
  Low       9  stale or unknown lifecycle

------------------------------------------------------------
Scan complete · snap_01K...
Read-only · no Agent files changed
Next: skillroster report
```

```text
SkillRoster · Apply plan_01K...

  12 links create · 7 replace · 9 Skills archive
  8 Agents affected · reversible · drift check passed

  WARN  No canonical Skill content will be deleted.
  Undo after Apply: skillroster undo <receipt-id>

Apply this Plan to 8 Agent Rosters?  Enter confirm · Esc cancel
```

## 9. Acceptance

- Snapshot tests cover styled 60/80/120-column output and plain fallback for representative commands.
- `NO_COLOR`, `TERM=dumb`, non-TTY, and Unicode fallback preserve every semantic fact.
- JSON contract tests prove stdout contains one parseable document with no presentation bytes.
- Spinner and cursor tests prove non-TTY output is static and interrupted TTY output restores the terminal.
- Read-only, no-change, applied, compensated-failure, recovery-required, and cancelled summaries each state their filesystem effect explicitly.
- Human output never contradicts the JSON generated from the same domain result.
