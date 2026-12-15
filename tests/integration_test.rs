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
    let out = bin().arg(&ctl).output().unwrap();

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
