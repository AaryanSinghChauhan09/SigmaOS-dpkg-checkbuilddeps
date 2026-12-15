use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_dpkg-checkbuilddeps"))
}

#[test]
fn no_build_depends_reports_clean() {
    let dir = std::env::temp_dir().join(format!("cbd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ctl = dir.join("control");
    std::fs::write(
        &ctl,
        "Source: x\n\nPackage: x\nArchitecture: all\nDescription: x\n y\n",
    )
    .unwrap();

    // Arrange/Act: control file is a positional operand (real CLI).
    // -I ignores builtin vendor deps so host dpkg/vendor state cannot
    // make this environment-dependent.
    let out = bin().arg("-I").arg(&ctl).output().unwrap();

    // Assert: clean run — success, silent on both streams.
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
    assert!(out.stderr.is_empty());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unsatisfiable_dep_fails() {
    let dir = std::env::temp_dir().join(format!("cbd2-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("debian")).unwrap();
    let ctl = dir.join("debian/control");
    std::fs::write(
        &ctl,
        "Source: x\nBuild-Depends: sigmaos-definitely-missing-pkg-xyz (>= 1.0)\n\nPackage: x\nArchitecture: all\nDescription: x\n y\n",
    )
    .unwrap();

    // Arrange/Act: run with cwd=dir so default debian/control resolves.
    let out = Command::new(env!("CARGO_BIN_EXE_dpkg-checkbuilddeps"))
        .current_dir(&dir)
        .output()
        .unwrap();

    // Assert: failure with the unmet dependency reported on stderr.
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("sigmaos-definitely-missing-pkg-xyz"));
    assert!(err.contains("error"));

    std::fs::remove_dir_all(&dir).ok();
}

fn write_control(dir: &std::path::Path, name: &str, body: &str) {
    std::fs::create_dir_all(dir.join("debian")).unwrap();
    std::fs::write(dir.join("debian").join(name), body).unwrap();
}

#[test]
fn ignore_flags_skip_fields() {
    let dir = std::env::temp_dir().join(format!("cbd3-{}", std::process::id()));
    write_control(
        &dir,
        "control",
        "Source: x\nBuild-Depends-Arch: sigmaos-missing-arch-pkg\nBuild-Depends-Indep: sigmaos-missing-indep-pkg\n\nPackage: x\nArchitecture: all\nDescription: x\n",
    );

    // Arrange/Act: -A -B suppress arch/indep fields; -I suppresses builtins.
    let out = Command::new(env!("CARGO_BIN_EXE_dpkg-checkbuilddeps"))
        .args(["-A", "-B", "-I"])
        .current_dir(&dir)
        .output()
        .unwrap();

    // Assert: nothing left to check — success, silent.
    assert!(out.status.success());
    assert!(out.stderr.is_empty());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn d_override_and_unknown_option() {
    let dir = std::env::temp_dir().join(format!("cbd4-{}", std::process::id()));
    write_control(
        &dir,
        "control",
        "Source: x\n\nPackage: x\nArchitecture: all\nDescription: x\n",
    );

    // Arrange/Act: -d replaces field-derived deps entirely.
    let out = Command::new(env!("CARGO_BIN_EXE_dpkg-checkbuilddeps"))
        .args(["-d", "sigmaos-missing-override-pkg"])
        .current_dir(&dir)
        .output()
        .unwrap();

    // Assert: unmet dep reported, exit 1.
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("sigmaos-missing-override-pkg"));

    // Arrange/Act: unknown long option is a usage error (exit 2).
    let out2 = Command::new(env!("CARGO_BIN_EXE_dpkg-checkbuilddeps"))
        .arg("--bogus")
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(out2.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out2.stderr).contains("Unknown option"));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn help_prints_usage() {
    // Arrange/Act: --help exits 0 with usage on stdout.
    let out = bin().arg("--help").output().unwrap();

    // Assert
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Usage: dpkg-checkbuilddeps"));
    assert!(stdout.contains("--admindir"));
}
