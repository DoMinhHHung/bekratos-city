# Data assets

This directory is reserved for data-driven content definitions. The initial repository setup
intentionally introduces no game data or schema before the owning milestones define versioning,
validation, and compatibility rules.

- **buildings/** — building definitions and variants.
- **roads/** — road profiles, visual metadata, and related definitions.
- **services/** — public-service definitions and balancing data.
- **utilities/** — utility network definitions and balancing data.

Simulation code must validate asset data before it affects authoritative world state. Binary and
generated build outputs do not belong in source-controlled data directories.
