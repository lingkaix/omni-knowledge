# Test Strategy

This specification owns test boundaries, test authority and lifecycle, fixture hygiene, and regression selection. [Verification](../verification.md) owns oracle quality, harness admission, measurement evidence, and environment limits. Product contracts own expected behavior; this specification does not invent product requirements or change release authorization.

## Derive Tests From Owners

Tests project accepted owners and have no authority of their own. Derive expected values from the specification and public behavior, not the candidate implementation, constants, or helper output. Cite the owner clause for a production behavior change; a passing test is evidence, never the reason for that change. Return a check-contract conflict to its owner instead of bending production to an unsupported expectation.

Test value comes first. Name the current obligation, a reachable failure and the observation that distinguishes failure from success. Do not preserve a retired mechanism, duplicate coverage or unreachable setup. Put a new case in the existing test file for that fact and name it by the behavior.

The test author works independently of the builder and reviewer. Read both owners for a representation crossing. Establish the expectation before implementation. If the failure, environment or oracle is unknown, probe first.

Normally give each invariant one primary regression at the lowest sufficient boundary. Add at most one higher-layer check for a distinct integration risk, not another copy of the same assertion. Inspect existing coverage before adding a check; extend or replace an existing primary regression when it proves the same invariant.

## Units Are Public Module Interfaces

A unit is a module's public interface, not each function or class. A behavior-preserving internal refactor should leave its unit tests passing. A failure caused only by a changed internal mechanism is a test defect, not evidence for restoring that mechanism.

- Pure parsers, algorithms, and converters need fine-grained tests because their interface is their behavior.
- Stateful owners need tests through caller operations with the real in-process store and disposable filesystem state.
- Glue and adapters need contract or boundary tests rather than a test for every forwarding function.

Doubles replace effects the subject does not own, such as an external model, network, clock, or process. Do not double a stateful subject's own collaborators to claim storage, recovery, or concurrency proof. Use an in-memory substitute only when persistence, recovery, and concurrency are not the behavior under test. Observe internals only when no public result reveals a required responsibility, and name that responsibility.

Assert observable results, owner-read persisted facts, public status, required events, and refusals. Pin exact bytes, counts, ordering, or wording only when an owner requires them; name the clause beside the assertion. Do not freeze helper names, private layout, incidental call order, unordered result order, or diagnostic wording without such authority.

## Prove Boundaries With Real Owners

For a representation crossing, compose the real producer and real consumer in process without a double on either side. A double may stand further out for an effect neither side owns. Shared schemas and fixtures prove shape; they do not alone prove agreement in behavior.

Exercise encoding, identity, ordering, chunk splitting, or durable handoff where the changed contract requires them. Inject relevant failures between steps, restart with reopened state, duplicate delivery, and reordering. Assert the crossing's invariant rather than accumulating isolated examples or one disconnected test per side. Do not import private implementation into a black-box process test to bypass the public boundary it claims to prove.

## Test Authority And Lifecycle

The independent test author decides each case before changing setup or assertions. The builder must not change existing expectations, bounds or helper assertions, retire a test or generate an oracle from the implementation.

| Disposition | Decision and action |
| --- | --- |
| FINDING | The product violates a current contract. Keep the failure visible. Fix the product, not the expectation. |
| KEEP | A required scenario needs different setup or a different boundary. Rewrite through public or owner interfaces. Preserve the preconditions, real subject, injected faults and deciding assertions for unchanged behavior. Show that the assertions execute. |
| DELETE | The case protects a retired mechanism, conflicts with the accepted owner, cannot occur or duplicates a passing check at an equal or lower sufficient boundary. Record the reason and the surviving check or ended obligation. |

A test-caused failure is cleanup, not permission to copy more private setup. Follow [deletion order](../change-execution.md#replace-or-retire-a-path), including its sole-witness exception. Report cases deleted, rewritten and ported. Do not require paired runs to retire internal coupling or add a replacement where no public obligation remains.

For intended behavior changes, observe a specification-derived failure before implementation and success for the same reason afterward. Before refactoring uncovered behavior, characterize the public result and report conflicts with accepted intent separately. Never freeze a conflict as a new requirement or weaken a check to obtain a pass.

## Reach State Through Shared Builders

Outside an owner's own tests, reach state through owner operations or shared test-support builders over those operations. Do not write another owner's raw storage, use private setters, or fabricate durable records and receipts. When an owner changes setup, change the shared builder once instead of hand-writing setup in every file. A valid state no owner can produce is a missing operation or an impossible state; report it. Deliberate corruption or interruption after valid setup remains allowed when it proves a required refusal or recovery.

Use disposable roots, fake secret markers, dynamic ports, deterministic inputs, and state-based waits. Do not depend on user libraries, persistent application data, existing profiles, or real credentials in the ordinary suite. Close files and stores, remove owned temporary directories, and settle child processes on success and failure. A killed process may require separately authorized temporary-storage reclamation. Real models, subscriptions, external networks, and quota-consuming tests remain explicit opt-ins. Once selected, a test fails when a prerequisite is missing; a runtime error is not permission to skip.

## Choose A Proof Boundary

Keep repeatable Omni acceptance checks in committed test targets.

| Boundary | What it proves | Omni application |
| --- | --- | --- |
| Static and repository | Formatting, lint, structure, links, and contract consistency. | Cargo formatting and lint; documentation checks. |
| Module | Public behavior of one owner. | Rust tests through public operations and real local stores. |
| Contract | Agreement across real producers and consumers. | Library, CLI, MCP, storage, and retrieval crossings where affected. |
| Process | Boot, transport, persistence, and restart. | Built CLI or stdio MCP with disposable roots. |
| Native interface | Visible user workflows and native integration. | Actual supported macOS application; source inspection is insufficient. |
| Artifact smoke | Minimal startup and useful health. | Exact built CLI or app artifact, not a development-only substitute. |
| Real use | A realistic user outcome beyond deterministic coverage. | Authorized native or model workflow, reported separately. |

These are proof boundaries, not a mandatory checklist or a new runner architecture. Use existing Rust test and build infrastructure. Reduce a confirmed real-use defect to the lowest sufficient deterministic regression, or record why reduction is unavailable. A shallow smoke test must not grow into the full workflow suite.

## Match Depth To Consequence

Authorization, credentials, containment, data loss, durable authority, and irreversible effects need strict negative and adversarial coverage. Persistence, migrations, idempotency, and duplicate-effect prevention need focused transition and restart evidence. Ordinary availability, cleanup, and diagnostics need representative success and the documented safe fallback, not every state permutation. Deferred scale, compatibility, or transparent recovery needs no implementation or tests until an accepted current contract requires it. Do not add dependencies or broader effect access merely to make a test convenient.

## Keep Coverage And Cost Honest

A suite's value is fault detection, not test count or line coverage. Coverage thresholds do not justify meaningless tests around generated output or forwarding glue. Report changed test and production lines; explain a test-to-production ratio above three to one. This ratio is a review signal, not a target or gate. For documentation-only work, report both code counts as zero rather than inventing a ratio.

For complete suites, including local batches, use disjoint partitions that cover the inventory. Account for each case, code identity, result and declared opt-in exclusion. Missing, uncollected, failed or undeclared-skipped suites fail the gate. Merge actual observations under the original whole-suite thresholds. Partial or mixed-commit evidence is not a complete pass. [Change execution](../change-execution.md) owns landing checks and fix-forward handling.
