# repo-launcher

One button per repository. The launcher watches directory trees for git
repositories and opens each one as a ready-made tiled COSMIC workspace.

## Language

**Tree**:
A directory root the launcher watches for git repositories, listed by the user in the declaration. A Tree may live anywhere, including on another disk.
_Avoid_: group, root, watch path

**Scan**:
One walk of every **Tree**, finding git repositories that have an `origin` remote. Scans repeat on a fixed interval; the launcher never contacts the network during a Scan.
_Avoid_: import, sync, poll

**Discovered**:
A repository that a **Scan** found on disk. It appears on the page while it exists and vanishes when its folder does; nothing about it is stored anywhere.
_Avoid_: detected, auto-added

**Declared**:
A repository the user asserts in the declaration, whether or not it is on disk yet. A Declared repository that is missing shows as "cloned on first open" and is cloned on first launch.
_Avoid_: seed, manual entry, wishlist entry

**Section**:
The page grouping a repository belongs to, derived from its parent-directory chain inside its **Tree**. Repositories at the Tree's root belong to the Tree's named Section. Sections exist only when non-empty.
_Avoid_: group, category

**Upstream**:
The `origin` URL of a repository, used to clone it on first launch. A repository without one is never listed.
_Avoid_: remote, source URL

**Blocked**:
The state of a folder that exists but is neither an empty directory nor a git repository. The launcher will not touch it. The one exception: if a clone the launcher started fails and leaves a partial folder behind, the launcher removes that folder so the next launch can retry.
_Avoid_: broken, invalid
