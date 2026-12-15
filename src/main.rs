#![forbid(unsafe_code)]
//! dpkg-checkbuilddeps — check Build-Depends satisfiability.

use sigmaos_dpkg_checkbuilddeps as cbd;
use std::process::ExitCode;

fn main() -> ExitCode {
    let prog = std::env::args()
        .next()
        .and_then(|a| {
            std::path::Path::new(&a)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| cbd::PROG.to_string());
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    ExitCode::from(cbd::execute(&args, &prog, &mut out, &mut err) as u8)
}
