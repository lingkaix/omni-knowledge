# Change Execution

This document owns work coordination and change records. It does not authorize product design or external effects.

## Choose A Proportionate Method

Ordinary scoped work can proceed directly. Material work needs enough coordination to control consequence, uncertainty, reversibility, and shared ownership.

Use a record under `docs/changes/` when context must survive a handoff, a long task, or an engineer-requested plan. Do not create a record for every edit.

Record the source request, outcome, constraints, acceptance observations, exclusions, effect boundary, and owners. Separate engineer decisions from agent inferences. Preserve recorded intent revisions without rewriting or deleting them; append changes with their source and reason. Keep current facts, unknowns, method, and next action in a replaceable checkpoint.

A record is evidence. It cannot supply missing design authority. On resume, reconcile its claims with the actual files, Git state, and named observations.

## Execute The Next Useful Step

1. Read the owner, affected implementation, callers, and local guides.
2. State the unresolved question or expected behavior.
3. Choose the cheapest safe probe or sufficient regression.
4. Make one coherent change within the accepted scope.
5. Inspect the result and run focused checks.
6. Correct locally, revise the method, ask for a decision, or close.

Before a costly, delegated, repeated, or effectful action, state what artifact, belief, or decision should change. Name the observation that would defeat the route. Afterward, record what happened.

Change methods and task decomposition within accepted intent. Changes to intent, architecture, governing trade-offs, strict risk or reserved gates need the engineer.

When progress stops, inspect the premise before repeating the method. Obtain a fresh independent view when context loss, repeated failure, or a changed direction makes the current reasoning unreliable.

For material long-running work, obtain a fresh independent direction check after a reframe, long pause and resume, or primary replacement before renewed material investment. When the primary has compacted since its last independent direction check, obtain one before a direction-bearing commitment. Such commitments include changed scope or accepted design, substantial investment in a new route, strict external effects, or materially changed closure. An ordinary commit within an examined route is not itself a trigger. A meaningful evidence or stage trigger may be selected for the next independent direction check; once selected, reaching it requires that check before dependent work continues, even when the primary sees no drift. Do not add timers or activity quotas. Self-rereading does not establish independent recovery.

If a useful probe or independent intervention leaves no credible route, ask the engineer. State the unresolved choice, evidence, alternatives, and a recommendation when supported. Pause only dependent work.

## Replace Or Retire A Path

Plan by responsibility, not by file. Identify the owner, all callers and the retired code, tests, setup patterns and documentation. Use one mechanism and one responsible module for each kind of work.

1. Apply [test value and disposition](specs/test-strategy.md#test-authority-and-lifecycle) first. Record each deletion, the contract it served and the remaining witness or the reason for retirement in a ledger. Only the sole witness of a safety, permission, recovery or deletion guarantee needs its new public contract test before deletion.
2. Make the first cleanup commit deletion only, including retired production and test paths. Never keep both paths for migration later.
3. Observe compile failures and failing tests. Build only what a current contract or a failure against it requires. Change the owner and every caller together. Refactor after the checks pass.
4. Add one repository check for the retired files or unique symbols. Do not invent a pattern for setup without a unique identifier.

## Delegate By Responsibility

The primary owns integration and progress. Assign different people or agents to build, author tests and review. Follow the [role contracts](roles/README.md).

Dispatch along module or document ownership boundaries. State the task, source intent, accepted owners, exact inputs, writable paths, prohibited effects, completion evidence, and return format. Assign one writer per path. Stop the old writer before transferring ownership.

Name interfaces that cross owners. The test author derives checks from the public contracts on both sides. The reviewer reports all blockers together, with the obligation, scenario and consequence. Review the corrected parts and affected interfaces again. A second rejection on one premise requires a fresh independent derivation before further repair.

Use a model capable of the assigned judgment. A reviewer must be at least as capable as the producer. Use runtime restrictions where available; a prompt restriction alone is not containment. Keep model identifiers and machine-specific settings outside general engineering rules.

Never prescribe a passing verdict, conceal objections, or replace a disagreeing reviewer to obtain agreement. A report cannot substitute for inspecting the artifact.

## Land And Check The Final Head

Land one coherent change with its changed and directly related tests. Run the complete suite in [accounted batches](specs/test-strategy.md#keep-coverage-and-cost-honest) where needed. For content-only work, check meaning, retained criteria, local references and format. Do not require or claim runtime proof from a documentation check.

Recompute the gate from the actual final diff after integration and rebase. As a local addition, before pushing, gate the final HEAD, including the repository-wide check required by the changed surface. Record the reviewed base after integration and run `git diff --check <reviewed-base>..HEAD` over that committed range. Check staged changes with `git diff --cached --check` and unstaged changes with `git diff --check` separately; neither substitutes for the committed-range check. Any subsequent content change, conflict resolution, or rebase invalidates the affected evidence and requires that gate again. Retain exact HEAD identity, commands, outcomes, exclusions, and blocked checks. [Toolchain](toolchain.md) lists Cargo and documentation commands; no earlier head's green result substitutes for this gate.

Local additions: prefer fast, forward landings after sufficient evidence, not repeated broad gates without a changed question. A red result remains red until its cause is corrected; fix forward and rerun the affected gate without weakening its oracle. Do not retry to erase a measured result. A separately assigned post-landing quality assurance pass reports S1 critical, S2 material, and S3 minor findings under the [reviewer contract](roles/reviewer.md). That pass does not replace required pre-push checks or independent acceptance of governing documents. Strict safety may require pausing affected effects and seeking the engineer's decision instead of ordinary fix-forward work.

## Retain Decisions And Findings

Put current rules in their owners. Put durable decisions and reasons in `docs/decisions/` when there is a real decision to preserve. Do not create empty document collections in advance.

Record each finding's impact, evidence, owner, next action and status. Deferred work needs a receiver and activation condition. Closure requires evidence.

At each release, clear known technical debt and retire integrated branches and worktrees with authorization. Verify integration, uncommitted work and other writers first. Report unresolved debt, active work or missing cleanup authority before release; never discard unrelated work.

Keep raw output and experiments under untracked `temp/`. Before a pause or closeout, move useful conclusions into the appropriate owner or change record. Remove credentials and private data first. Untracked does not mean safe to delete without authority.

## Close With Evidence

Report the final diff's behavior or documentation changes, owners, files, test and production line counts, new concepts, exact checks and results, findings, effects, cleanup and uncertainty. Explain numbers rather than treating them as targets. Separate maintenance from behavior changes and state the simplification and surviving obligations.

Inspect actual files or named execution output before acceptance. A producer can repair its work but cannot provide independent acceptance of its own governing document or consequential result. Use a separate reviewer for that judgment.

Keep records accurate: planned, active, blocked, and complete describe actual work. Report implementation completion separately from engineer approval or a reserved release gate.

## Risk-Based Review

Scale review depth, not independence, to consequence. Inspect durability, no-clobber apply, recovery, Git transactions, hostile ZIP parsing, MCP or HTTP authority and exposure, admission and reservations directly when affected. A newly unexplained relevant failure blocks its slice.

A coordinator is required only for an ownership conflict or abandoned claim, a change outside agreed scope or to a shared contract, extra hosted budget or another scarce shared resource, or an unresolved relevant failure that needs an exception. Routine promotion and permission relays are not required. Ordinary reports stay within six lines. The coordinator cannot waive a security, durability, or retained-format guarantee.
