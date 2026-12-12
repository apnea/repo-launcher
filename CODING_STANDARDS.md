# Coding standards

Rules the reviewer enforces that no tooling can carry. Read during review;
implementation agents do not need this file.

## Docs claim only what the code enforces

A doc comment names the mechanism behind each promise it makes. "Must finish
inside `budget`" holds only where something clamps to `budget`: say which
steps are clamped and name what is not, or soften the claim to the
enforcement. Inflating the enforcement to match the doc is the wrong
direction.

## A flag parameter earns both values

When a function takes a flag, walk every call site and confirm both values
occur. A flag only ever true (or only ever false) is dead interface: inline
it — unless it guards a race window between check and use, which gets a
comment naming the race it defends against.
