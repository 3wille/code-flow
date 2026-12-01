# ADR 001: Review the flows, then account for every changed file

**Status:** Accepted

## Decision

**Overview step**

> What flows are being created, added or removed?

**Then for each changed file**

> Why is this here? What does it add or what does it unblock or simplify? Then try to find which flow this fits into and why it is needed there.

## What this means for Code Flow

- Start with what changes in the behavior, not with a list of files or a diagram box for each file.
- When planning flows, use the number of added plus removed Git lines as a rough starting point. For `x` changed lines, the estimate is `round(1 + 9 × ln(1 + max(0, x − 200) / 5000))`. For example, 1,000 lines suggests two flows and 6,000 suggests eight. The distinct behaviors in the PR determine the final count.
- Account for every changed file in the pinned GitHub PR diff. Explain its role and connect it to a flow when the diff or source supports that connection. Tests, translations, fixtures, and re-exports can support a flow without becoming execution steps.
- Keep the complete diff reviewable even when a file cannot be tied to a flow. **Unassigned changes** is a safety net for cases we cannot explain confidently, not a substitute for asking why the file is there. Do not invent a connection just to empty that group.

This is the ground truth for the review experience, independent of how many model calls we use or which parts Code Flow can do without a model.
