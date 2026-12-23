# AGENTS.md — SigmaOS-dpkg-checkbuilddeps

## Build & Test

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

## Rules

- No unsafe code (`#![forbid(unsafe_code)]`).
- No hardcoded secrets — env vars or secret manager only.
- GPL-3.0-or-later. SigmaOS identity only; no upstream project references.
- Single `main` branch; feature branches only for work needing tests.
- Tests follow AAA pattern.
- Component manifest: `COMPONENT.toml`. Interconnect: `tools-sigmaos.sh`.
- NO DEMO & NO STUB — real working code only.

## Component notes

- Faithful port of the reference `dpkg-checkbuilddeps` perl script +
  `Dpkg::Deps`/`Dpkg::Deps::{Simple,AND,OR,Union,KnownFacts}`/
  `BuildProfiles`/`Control::Info`/`Interface::Storable` (dpkg 1.22.x).
- Getopt::Long `posix_default bundling_values no_ignorecase` quirks:
  `-AB` bundling rejected, `--x` single-char resolves to short opts,
  no long-option abbreviation, `--opt=` empty value is a missing
  argument, `--` ends options, first operand wins.
- Deps engine: AND/OR/Union trees, `:native`/`:any` archquals,
  `[arch]`/`[!arch]` lists, `<profile>` DNF formulas vs
  `DEB_BUILD_PROFILES`, `>`/`<` deprecation warnings, union-mode
  Build-Conflicts, KnownFacts evaluation vs status Provides.
- Vendor hooks: `builtin-build-depends` (build-essential:native),
  `builtin-build-conflicts`, Ubuntu `update-buildprofiles` noudeb rule.
- Exit statuses replicate perl `die` `$!` semantics: ENOTTY(25) after
  the report color probe, 255 once successful reads/close clear errno;
  usageerr exits 2.
- Control::Info: perl-falsy filename (""/"0") skips load entirely.
- Differential-verified: 185/185 scenarios identical vs real
  dpkg-checkbuilddeps 1.22.6ubuntu6.6.

## Repository Skill

- Read `.agents/skills/sigmaos-dpkg-checkbuilddeps-maintenance/SKILL.md` before changing code, tests, manifests, or documentation.
- Also load `~/.agents/skills/sigmaos-universal-component-maintenance/SKILL.md` (universal rules for all SigmaOS repos).
- Also load `~/.agents/skills/sigmaos-engineering-principles-extended/SKILL.md` (domain-specific rules).
- Also load `.agents/skills/sigmaos-debian-mint-parity/SKILL.md`, `.agents/skills/sigmaos-testing-and-verification/SKILL.md`, and `.agents/skills/sigmaos-docs-wiki-and-security/SKILL.md`.
