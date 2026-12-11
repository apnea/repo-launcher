# Sections are derived from disk, not configured

Buttons used to be grouped by hand-maintained `[[group]]` blocks whose roots
were also scan roots; keeping two trees from overlapping depended on shallow
scan depths, and nested repos needed hand-written slashed names that broke
lookup (the `tmp/repo-launcher` bug).

We decided a repository's **Section** is its parent-directory chain inside
its **Tree** — `~/src/upstream/x` renders under section `src/upstream`,
repos at the root under the tree's own name — with no per-section or
per-tree depth configuration (fixed scan depth). Sections follow the disk;
renaming or regrouping means moving folders.

Considered and rejected: per-tree named groups with explicit depth keys
(cannot express a layout like `upstream` inside `src` without duplicates),
and one-flat-section per tree (loses the structure the old page had).

Consequence: multiple trees may safely overlap (discoveries dedupe by path,
first tree wins); a repo buried in scratch folders gets its own micro-section,
and an `ignore` list is the escape hatch if that ever annoys anyone.
