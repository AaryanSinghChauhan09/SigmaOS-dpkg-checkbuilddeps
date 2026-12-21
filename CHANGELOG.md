# Changelog

## Unreleased

### Added

- ship changelog.Debian.gz in .deb payload (2026-12-20, `867ba98`)
- add .deb packaging for the SigmaOS Debian overlay (2026-12-20, `969ecdf`)
- faithful dpkg-checkbuilddeps perl-port (Dpkg::Deps engine) (2026-12-15, `a0aa920`)
- Add AI-AGENT-STATUS.md and AGENTS.md (2026-12-09, `cad90a1`)

### Fixed

- strip ELF payload and repair changelog test (2026-12-20, `1970549`)
- reference common-licenses/GPL-3 in copyright (2026-12-20, `d42952f`)
- close remaining parity gaps vs dpkg-checkbuilddeps 1.22.6 (2026-12-15, `9a42a15`)
- --help prints usage to stdout and exits 0 (2026-12-15, `969a953`)

### Changed

- fix verrevcmp + revision-vs-absent ordering (2026-12-09, `f63938e`)
- letters sort before punctuation per dpkg order() (2026-12-09, `366b6f8`)
- dpkg-checkbuilddeps: Build-Depends satisfiability checker (2026-12-09, `9f37704`)
