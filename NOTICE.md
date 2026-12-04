# Notices

What Ate My Disk is free software under the GNU General Public License, version 3 only
(see `LICENSE`).

## Borrowed from MangoDisk

The cleanup rules in `crates/wamd-core/rules/windows/` and their English names, descriptions and
impact texts in `crates/wamd-core/rules/texts.en.json` come from
[MangoDisk](https://github.com/harry0703/MangoDisk) by harry0703, licensed GPL-3.0-only, taken
from commit `129231653689994d7483d7423f8de65437f9ea0d` (27 November 2026). The rule files are
unchanged; the texts were extracted from MangoDisk's `src/locales/en-US.json` (`cleanupRules.entries`).
The code that reads and applies the rules (`crates/wamd-core/src/rules.rs`) is this project's own,
following MangoDisk's documented schema version 3.

## Approaches from other projects

- Duplicate finding follows the size, partial-hash, full-hash approach described by
  [Czkawka](https://github.com/qarmin/czkawka) (MIT); no Czkawka code is included.
- The "full by" forecast follows Chamness, *Capacity Forecasting in a Backup Storage Environment*,
  USENIX LISA 2011.
