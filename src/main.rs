#![forbid(unsafe_code)]
//! dpkg-checkbuilddeps — check Build-Depends satisfiability.

use sigmaos_dpkg_checkbuilddeps::{build_depends_fields, check, InstalledDb};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: dpkg-checkbuilddeps [-c control] [--arch ARCH] [--dumpdb] [pkg...]";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

/// Query installed packages via dpkg-query (fallback: empty db).
fn installed_db() -> InstalledDb {
    let mut db = InstalledDb::new();
    // One shot: name, status, version, provides.
    let out = std::process::Command::new("dpkg-query")
        .args([
            "-W",
            "-f=${Package}\t${db:Status-Status}\t${Version}\t${Provides}\\n",
        ])
        .output();
    if let Ok(o) = out {
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let mut it = line.split('\t');
            let name = it.next().unwrap_or("").to_string();
            let status = it.next().unwrap_or("").to_string();
            let ver = it.next().unwrap_or("").to_string();
            let provides: Vec<String> = it
                .next()
                .unwrap_or("")
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !name.is_empty() {
                db.insert(name, (status, ver, provides));
            }
        }
    }
    db
}

fn host_arch() -> String {
    // dpkg-architecture if present, else uname mapping.
    if let Ok(o) = std::process::Command::new("dpkg-architecture")
        .arg("-qDEB_HOST_ARCH")
        .output()
    {
        let a = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if !a.is_empty() {
            return a;
        }
    }
    match std::env::consts::ARCH {
        "x86_64" => "amd64".into(),
        "aarch64" => "arm64".into(),
        "arm" => "armhf".into(),
        "riscv64" => "riscv64".into(),
        other => other.to_string(),
    }
}

fn main() -> ExitCode {
    let mut control = PathBuf::from("debian/control");
    let mut arch = host_arch();
    let mut dumpdb = false;
    let mut pkgs: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1).peekable();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-c" | "--control" => control = PathBuf::from(args.next().unwrap_or_else(|| usage())),
            "--arch" | "--host-arch" => arch = args.next().unwrap_or_else(|| usage()),
            "--dumpdb" => dumpdb = true,
            "-h" | "--help" => help(),
            s if s.starts_with('-') => usage(),
            s => pkgs.push(s.to_string()),
        }
    }
    let _ = pkgs; // real tool accepts pkg dirs; we use -c

    let text = match std::fs::read_to_string(&control) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("dpkg-checkbuilddeps: {}: {}", control.display(), e);
            return ExitCode::FAILURE;
        }
    };

    let fields = build_depends_fields(&text);
    if fields.is_empty() {
        println!("# no Build-Depends fields");
        return ExitCode::SUCCESS;
    }

    let db = installed_db();
    if dumpdb {
        for (n, (s, v, p)) in &db {
            println!("{}\t{}\t{}\t{}", n, s, v, p.join(","));
        }
        return ExitCode::SUCCESS;
    }

    let missing = check(&text, &db, &arch);
    if missing.is_empty() {
        println!("# Build-Depends satisfied (arch={})", arch);
        ExitCode::SUCCESS
    } else {
        for m in &missing {
            println!("{}", m);
        }
        eprintln!(
            "dpkg-checkbuilddeps: {} unsatisfied build dependency(ies)",
            missing.len()
        );
        ExitCode::FAILURE
    }
}
