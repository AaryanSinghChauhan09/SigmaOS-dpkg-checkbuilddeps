# SigmaOS-dpkg-checkbuilddeps

dpkg-checkbuilddeps-compatible Build-Depends satisfiability checker

**Status:** Implemented · stability `beta` · rust · GPL-3.0-or-later

## Component Contract

- **Provides:** `dpkg-checkbuilddeps`, `sigmaos-dpkg-checkbuilddeps`
- **Depends on:** none declared
- **Test evidence:** `cargo test; differential vs dpkg-checkbuilddeps 1.22.6ubuntu6.6: 185/185 scenarios byte-identical (stdout/stderr/rc) across option parsing, dep evaluation, profiles, vendor builtins, status/control edge cases; tests/build-deb.sh PASS`
- **Next milestone:** dpkg-genchanges/dpkg-gencontrol family reuse of the Dpkg::Deps port

## Overview

> `dpkg-checkbuilddeps`-compatible Build-Depends satisfiability checker

Verifies whether the packages listed in a source package's
`Build-Depends`/`Build-Depends-Indep` fields are satisfied by the installed
package database — the same check `dpkg-buildpackage` runs before building.

## Details

- **Kind:** binary + library (`sigmaos-dpkg-checkbuilddeps`)
- **Language:** Rust
- **Maturity:** Implemented — `cargo test` plus a **differential suite**:
  185/185 scenarios byte-identical to `dpkg-checkbuilddeps 1.22.6ubuntu6.6`
  (stdout/stderr/exit-code) across option parsing, dependency evaluation,
  build profiles, vendor builtins, and status/control edge cases;
  `tests/build-deb.sh` PASS
- **License:** GPL-3.0-or-later

## Build & Test

```sh
cargo build --release
cargo test
cargo clippy -- -D warnings
cargo fmt --check
tests/build-deb.sh    # packs + smoke-tests the .deb
```

## Usage

Behaves like `dpkg-checkbuilddeps`: reads dependency fields from
`debian/control` (or stdin/`--admindir`), prints unsatisfied dependencies,
exits non-zero when any are missing. See `--help` for the full option set.

## What's next

Reuse of the `Dpkg::Deps` port by the `dpkg-genchanges`/`dpkg-gencontrol`
family.

## See Also

- [SigmaOS-meta](https://github.com/AaryanSinghChauhan09/SigmaOS-meta) — fleet registry
- Sibling tools: `SigmaOS-dpkg-gencontrol`, `SigmaOS-dpkg-source`,
  `SigmaOS-debhelper`

## Links

- [Repository](https://github.com/AaryanSinghChauhan09/SigmaOS-dpkg-checkbuilddeps)
- [README](../README.md) · [AGENTS](../AGENTS.md) · [COMPONENT.toml](../COMPONENT.toml)
- [SigmaOS Fleet Registry](https://github.com/AaryanSinghChauhan09/SigmaOS)
- [SigmaOS Documentation](https://github.com/AaryanSinghChauhan09/SigmaOS/wiki)
