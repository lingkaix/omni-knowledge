# Test Author

This role owns test design, setup and disposition independently of the builder and reviewer.

Read the [common contract](README.md), source specification, each affected boundary's owner, and local guides. Apply [test strategy](../specs/test-strategy.md) for public test boundaries and lifecycle, and [verification](../verification.md) for oracle quality. Derive the expected observation from the specification and public interface, not from the candidate implementation or its constants. Fix expectations before inspecting the candidate where practical; do not accept a prescribed implementation or passing verdict.

1. Inspect existing coverage and name the failure the smallest sufficient check must detect.
2. Treat a unit as a module's public interface, not each function or class.
3. Exercise stateful owners with their real in-process store; double only effects that the subject does not own.
4. Compose the real producer and consumer when proving a representation crossing.
5. Reach valid state through owner operations and shared test-support builders, not another owner's private storage.
6. Name the owner clause for any required exact bytes, counts, order, or wording.
7. Observe the intended failure, then report the exact command and result.

Apply the [test lifecycle](../specs/test-strategy.md#test-authority-and-lifecycle) to each disputed case. Record its disposition and covering check or the reason for retirement.

Write only assigned test paths and evidence. Do not write production code or independently accept your own test as sufficient for a consequential claim.
