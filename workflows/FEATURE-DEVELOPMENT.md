# Feature Development Workflow

Standard workflow for delivering a feature or wishlist target (a `WL-` item) on this
repository. It is derived from the WL-14 delivery (PR #27) and is written for the agent that
picks up the next item.

The owner is the decision authority. An agent may propose, implement, and verify; only the owner
approves plans, resolves open questions, and merges pull requests. Phase acceptance follows the
automatable-gate rule in section 4.

## 1. Start a new branch

- Branch from the parent planning branch, not `main`. For v3.0.0 work the parent is
  `v3.0.0-planning`.
- Use the item id as the branch name, for example `WL-14`.
- Start from a clean working tree. Do not carry uncommitted changes from another item.
- Confirm the base is current before branching (`git fetch origin`).

## 2. Write the phased plan and get owner approval

- Create a temporary working document for the item, for example `WL-14-Plan.md` at the
  repository root. Do not put the working plan in the durable specification tree.
- Split the work into phases. Each phase states its goal, the work, the exit criteria, and the
  evidence it will produce.
- Include the locked scope and the explicit exclusions, so the boundary is testable.
- Present the plan to the owner and wait for approval. Do not start implementation before the
  plan is approved.
- Keep the working plan updated as phases complete; it is deleted at closeout.

## 3. Close owner questions in Phase 0

- Make Phase 0 the question-closing phase: list every open question about scope, semantics,
  contracts, compatibility, or exclusions.
- Ask the owner and record the answers.
- Durable answers belong in the decisions register (`specification/Decisions.md`) with the next
  `D-` number, or as an amendment to an existing decision.
- Amend an existing decision when it is extended or narrowed: keep the original text and add the
  amendment. Mark a decision superseded rather than deleting or rewriting it, and keep it in the
  register with an explicit `Superseded by D-xxx` note.
- Phase 0 is complete when no open question blocks implementation.
- If a question appears later, stop and ask; do not guess on owner-reserved decisions.

## 4. Hand each phase to a subagent

- Hand one phase at a time to a subagent. Give it the plan, the phase goal, the locked scope,
  the constraints, and the definition of done.
- Require the subagent to return the changed files, the commands run, the test results, and any
  remaining questions.
- Review the result before accepting the phase. Record the acceptance in the plan with the date,
  the commit hash, and the CI link.
- Acceptance rule:
  - If every exit gate can be checked automatically (tests, CI, static checks), a green CI run
    plus the phase evidence is sufficient to accept the phase; the agent records the acceptance
    and continues.
  - If the phase includes UI interactions or anything that cannot be fully verified
    automatically, the owner must manually accept the phase before the next phase starts.
  - The owner may request manual acceptance of any phase regardless of the gates.
- Do not start the next phase until the previous phase is accepted and its CI is green.

## 5. Complete each phase with CI

- Every phase ends with pushed commits and a green CI run that covers the changed surface.
- Update the plan status with every phase completion: phase accepted, commit hash, CI run link.
- Do not write new code while CI is still running. Wait for the result before starting the next
  change.
- Before every push, run **every automated check the development host can run** against
  the candidate tree. This includes fixes after a failed run. Use the local gate below.
  A green local run is required even when CI will repeat the same checks.
- Use `gh workflow run ci.yml --ref <branch>` when a branch needs CI and the push did not
  trigger it.

### Local gate before pushing

Read [the CI jobs](../.github/workflows/ci.yml) for the candidate revision. Include
new checks as they appear. Start with inexpensive checks and the exact reproducer
for any failure. Run the affected suite before the broader checks. A failing local
check blocks the push. Fix the cause, rerun the failing check and repeat any checks
whose inputs changed. Keep prior results only for identical inputs and settings.

Use [check_local.py](../tools/ci/check_local.py) as the baseline, or run its steps
individually. It covers documentation, bridge pins, Markdown lint, formatting,
Clippy, workspace tests with Clang required and the separate fuzz workspace.
Include the following in the pre-push evidence, even for a narrow change.

- Run `cargo test --workspace --locked` with `STC_REQUIRE_CLANG=1` and the host
  inspection tools on PATH (including `llvm-readobj` on Windows). Use the CI
  warning policy and allow local debugger and loopback connections. If the
  Windows C vector harness cannot resolve `printf`, set
  `$env:LINK='/DEFAULTLIB:legacy_stdio_definitions.lib'` in a Visual Studio
  developer shell with the matching MSVC library directory on `LIB`. Standalone
  Clang fixtures also need that search path while `LINK` is set. Run
  `cargo xtask test --suite conformance --locked` explicitly. This exercises the
  ST files under `tests/conformance`. Inline execution tests cannot substitute
  for this corpus. Verify that the workspace run covers the UI, execution,
  projects, online change, debug and cross-target test targets. Run any missing
  suite or additional CI invocation with different flags, fixtures or environment.
  Include the ignored debug overhead check on supported hosts.
- Run `cargo xtask traceability --check`, `cargo xtask host-audit --check`,
  `cargo xtask cli-reference --check` and `git diff --check` for the full proposed
  change. Check staged changes too. If private or ignored files interfere with
  document or source-hash checks, use a clean export of the candidate index.
- Run local Rust coverage and enforce the project threshold in §11. Run the
  native package build, verify metadata and checksums and exercise the packaged
  compiler on a fresh project through clean and rebuild. Compile the cross-target
  smoke object with Clang.
- Run the Lean build, placeholder and verification registry checks, differential
  harness, interpreter tests and vector regeneration. Check generated files for
  drift. Run extension dependency installation, type checks, tests, packaging,
  VSIX contents checks and the Electron smoke where supported.
- Run any other host-supported jobs and phase-specific checks, including ignored
  acceptance matrices and fuzz smoke runs. If Windows cargo-fuzz forces
  `/include:main` into a runtime DLL, build only the runtime's `rlib` crate type
  for fuzzing in a temporary source export. Keep the tracked manifest intact
  and test the normal DLL in the workspace and package checks.
  Run each distinct check once per candidate. Equivalent
  duplicate matrix jobs on the same host need no extra run.

Record the commands, host, results and any checks left to CI with the concrete
reason in the phase evidence. For example, on Windows leave native Linux and
macOS execution, Linux-only instrumentation and hardware-specific jobs to their
matching environments. Use cross-compilation where available. Missing local
tooling or time cost alone does not justify skipping a supported check. Resolve
setup issues or raise the blocker under §7. Do not publish artifacts or update
remote badges during local checks.

## 6. Commit hygiene

- Make small, logical commits; keep one concern per commit.
- Use conventional prefixes: `feat:`, `fix:`, `ci:`, `docs:`, `test:`, `refactor:`.
- Explain what changed and why in the commit body when the subject is not enough.
- Never amend or rewrite pushed history. Supersede a commit with a new correcting commit.
- Do not revert an accepted change just to correct its documentation; add a superseding commit
  instead (the WL-14 documentation correction is the precedent).
- Keep the working tree clean before handing off or starting the next phase.

## 7. Pause and ask the owner

Stop and ask the owner when any of these happens:

- a question arises that changes scope, semantics, contracts, decisions, or user-visible
  behavior;
- two consecutive CI runs fail (do not keep retrying);
- a test or CI job fails intermittently, or a failure is dismissed as unrelated to the current
  change. A rerun may distinguish a flake from a deterministic failure, but the flaky result is
  still recorded and reported to the owner for follow-up; it is not ignored because it is
  outside the current item's scope;
- a phase cannot meet its exit criteria as written;
- a base-branch conflict requires a judgment about which side is authoritative.

Do not silently widen scope, delete user work, or rewrite pushed history to make a problem go
away.

## 8. Manual verification before the PR

- Before opening the PR, run the manual walkthrough for the user-visible surface: build from the
  branch, exercise the feature, and capture the evidence (commands, output, logs, screenshots,
  or package checks as applicable).
- Present the evidence to the owner and get approval.
- This gate is always required before the PR, even when every phase gate was automated.
  Phase-level manual acceptance is only required by section 4 for UI interactions or other
  non-automatable work.
- Do not open the PR or mark the item complete before this approval.

## 9. Open the pull request against the parent branch

- Open the PR against the parent planning branch (`v3.0.0-planning`), never against `main`
  unless the owner says otherwise.
- Keep the PR body concrete: summary, what changed, verification evidence, CI links, and any
  exclusions or known limitations.
- If the base advanced, merge the base into the feature branch and resolve conflicts in favor of
  the base's authoritative items; keep the feature's completion records.
- Get the PR CI green and report the run link.
- Leave merging to the owner. Do not merge the PR, delete the branch, or mark the item complete
  before the owner's approval.

## 10. Close out: documentation and branch cleanup

- After the owner approves the manual check, update the planning documents: the target row, the
  target status, the retirement checklist, and the change log in `v3.0.0-plan.md` and
  `FutureWishlist.md`.
- Delete the temporary phase plan from the tree.
- Record the PR number and merge hash in the planning documents.
- After the owner merges, delete the local and remote feature branches and prune stale
  remote-tracking refs.
- Verify the parent branch with a full CI run after the merge record is pushed.
- Leave the working tree clean.

## 11. Coverage expectations

- New code should target 95% line coverage so the change does not run into the CI coverage
  gate.
- The project coverage gate is currently 85%. Do not push if project coverage is below that
  limit.
- Check coverage locally before pushing on hosts that support instrumentation (§5).

## 12. General rules

- No timing threshold or CI timing gate is added unless the owner explicitly approves it.
- Do not dismiss a failing test or CI job as flaky or unrelated and continue silently. Record
  the failure and report it to the owner for follow-up, even when it is outside the current
  item's scope. A rerun may distinguish a flake from a deterministic failure, but a flaky
  result is still reported.
- The target set and scope are locked; adding, removing, or redefining an item requires an
  explicit owner re-plan.
- Investigate unfamiliar files and changes before deleting or overwriting them; they may be
  user work.
- Keep commits, plans, and evidence links accurate; do not claim a gate passed without the run
  to show it.

## Phase checklist

Use this checklist for every phase:

- [ ] The phase goal and exit criteria are in the working plan.
- [ ] The subagent has the plan, scope, constraints, and definition of done.
- [ ] The change is implemented and the relevant tests are added or updated.
- [ ] All host-supported checks in §5 passed before push, including the full workspace and
      conformance corpus. Evidence identifies any CI-only checks and why.
- [ ] The phase commit is pushed and CI is green.
- [ ] The plan status is updated with the acceptance date, commit, and CI link.
- [ ] No new code was written while CI was running.
- [ ] Owner acceptance is obtained when the phase has UI interactions or other non-automatable
      gates.
- [ ] Any owner question is recorded and answered before the next phase starts.
