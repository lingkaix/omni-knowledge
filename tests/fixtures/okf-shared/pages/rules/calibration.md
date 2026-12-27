---
type: Rule
title: Calibration
status: stable
sources:
  - id: weight
    resource: "openkit:page/workspace/ws_d953712d-d6e7-56e6-ac64-f3b17f59f442/kb_018fd2fb-90e5-7000-8000-000000000001/basis"
    x-lab: {lot: 42}
generated: {by: "process:omni", at: "2026-01-02T12:00:00Z", x-lab: {batch: 7}}
x-openkit-schema-version: openkit-scope-knowledge-schema-v2
x-openkit-scope: {kind: workspace, workspaceId: ws_d953712d-d6e7-56e6-ac64-f3b17f59f442}
x-openkit-required-features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]
x-openkit-review-state: accepted
x-openkit-sensitivity: normal
x-openkit-freshness: evergreen
x-openkit-applies-to: ["task:calibrate"]
---
# Calibration

Use the reference weight before each batch.[^weight]

[^weight]: [Reference weight](../basis.md)

See the [previous rule](/retired.md).
