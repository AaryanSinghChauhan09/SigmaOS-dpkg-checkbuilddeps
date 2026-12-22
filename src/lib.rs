#![forbid(unsafe_code)]
//! dpkg-checkbuilddeps — check Build-Depends/Build-Conflicts satisfiability.
//!
//! Faithful port of the reference `dpkg-checkbuilddeps` perl script
//! (dpkg 1.22.x) and the `Dpkg::Deps` / `Dpkg::Deps::*` /
//! `Dpkg::BuildProfiles` / `Dpkg::Control::Info` /
//! `Dpkg::Interface::Storable` modules it uses: Getopt::Long
//! (`posix_default bundling_values no_ignorecase`), deb822 control
//! parsing, the status-file `parse_status` reader, the dependency
//! object tree (AND/OR/Union/Simple) with `simplify_deps`,
//! `Dpkg::Deps::KnownFacts` evaluation against installed packages and
//! Provides, and vendor hooks (`builtin-build-depends`,
//! `builtin-build-conflicts`, `update-buildprofiles`).

/// Program name used in diagnostics (perl `$0` basename).
pub const PROG: &str = "dpkg-checkbuilddeps";

use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// perl $! / report model (same approach as the other dpkg ports)
// ---------------------------------------------------------------------------

static LAST_ERRNO: AtomicI32 = AtomicI32::new(0);
static USE_COLOR: OnceLock<bool> = OnceLock::new();

fn record_errno(e: &std::io::Error) {
    LAST_ERRNO.store(e.raw_os_error().unwrap_or(0), Ordering::Relaxed);
}

/// `setup_color()` — cached. Auto probes `-t *STDOUT or -t *STDERR`:
/// a non-tty stdout probe stores ENOTTY in `$!` before stderr is tried.
fn use_color() -> bool {
    *USE_COLOR.get_or_init(|| {
        let mode = std::env::var("DPKG_COLORS").unwrap_or_else(|_| "auto".to_string());
        if mode == "auto" {
            if std::io::stdout().is_terminal() {
                true
            } else {
                LAST_ERRNO.store(25, Ordering::Relaxed);
                std::io::stderr().is_terminal()
            }
        } else {
            mode == "always"
        }
    })
}

fn report_probe() {
    use_color();
}

/// `report_pretty` — Term::ANSIColor colored() output.
fn pretty(msg: &str, color: &str) -> String {
    if use_color() {
        format!("\x1b[{color}m{msg}\x1b[0m")
    } else {
        msg.to_string()
    }
}

/// perl `die` exit status: `$!` when nonzero, else 255.
fn die_status() -> i32 {
    let n = LAST_ERRNO.load(Ordering::Relaxed);
    if n != 0 {
        n
    } else {
        255
    }
}

/// Marker for perl `die` after the diagnostic was already printed.
/// Marker for perl `die` after the diagnostic was already printed.
pub struct Die;

/// `report(REPORT_ERROR, ...)` — progname 'bold', typename 'bold red'.
fn report_error(err: &mut dyn Write, prog: &str, msg: &str) {
    report_probe();
    let _ = writeln!(
        err,
        "{}{}: {msg}",
        pretty(&format!("{prog}: "), "1"),
        pretty("error", "1;31"),
    );
}

/// `error()`/`syserr()` — report then die.
fn fatal_error(err: &mut dyn Write, prog: &str, msg: &str) -> Die {
    report_error(err, prog, msg);
    Die
}

/// `warning()` — report, execution continues. 'bold yellow' typename.
fn warn(err: &mut dyn Write, prog: &str, msg: &str) {
    report_probe();
    let _ = writeln!(
        err,
        "{}{}: {msg}",
        pretty(&format!("{prog}: "), "1"),
        pretty("warning", "1;33"),
    );
}

/// `errormsg()` — report(REPORT_ERROR) to STDERR, execution continues.
fn err_msg(err: &mut dyn Write, prog: &str, msg: &str) {
    report_error(err, prog, msg);
}

fn errno_text(e: &std::io::Error) -> String {
    record_errno(e);
    let s = e.to_string();
    match s.find(" (os error") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

// ---------------------------------------------------------------------------
// perl helpers
// ---------------------------------------------------------------------------

/// perl `\s` on ASCII input.
fn is_pspace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

fn ws_byte(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn ptrim(s: &str) -> &str {
    s.trim_matches(is_pspace)
}

fn rtrim_ps(s: &str) -> &str {
    s.trim_end_matches(is_pspace)
}

fn ltrim_ps(s: &str) -> &str {
    s.trim_start_matches(is_pspace)
}

/// perl `split /\s*<sep>\s*/` — interior/leading empty fields kept,
/// trailing empty fields dropped (perl split default).
fn split_dep_list(s: &str, sep: u8) -> Vec<String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == sep {
            // separator match begins at the ws-run before sep — that
            // ws belongs to the match, not the previous field
            let mut ms = i;
            while ms > start && ws_byte(b[ms - 1]) {
                ms -= 1;
            }
            let mut e = i + 1;
            while e < b.len() && ws_byte(b[e]) {
                e += 1;
            }
            out.push(s[start..ms].to_string());
            i = e;
            start = e;
        } else {
            i += 1;
        }
    }
    out.push(s[start..].to_string());
    while out.last().is_some_and(|t| t.is_empty()) {
        out.pop();
    }
    out
}

/// perl `split ' '` — whitespace runs collapse, leading/trailing
/// ignored, no empty fields.
fn split_space(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

/// perl `split /,/, $s` — comma only, keeps interior empties, drops
/// trailing empties.
fn split_comma(s: &str) -> Vec<String> {
    let mut v: Vec<String> = s.split(',').map(str::to_string).collect();
    while v.last().is_some_and(|t| t.is_empty()) {
        v.pop();
    }
    v
}

/// perl `split ' ', $s` — awk-style: trims, collapses whitespace runs,
/// drops all empty fields.
fn split_space_perl(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

// ---------------------------------------------------------------------------
// Dpkg::Compression::FileHandle + Dpkg::Interface::Storable::load
// ---------------------------------------------------------------------------

fn compression_for(file: &str) -> Option<&'static str> {
    for (ext, prog) in [
        ("gz", "gzip"),
        ("bz2", "bzip2"),
        ("lzma", "lzma"),
        ("xz", "xz"),
    ] {
        if file.ends_with(&format!(".{ext}")) {
            return Some(prog);
        }
    }
    None
}

/// Decompressor exit status, checked by `close($fh)` → `_cleanup()` →
/// `wait_end_process` AFTER parse returns (perl `subprocerr` semantics:
/// SIGPIPE is tolerated, other failures die).
enum DecompStatus {
    Exit(i32),
    Signal(i32),
    /// spawn() itself failed
    SpawnFail,
}

struct DecompPending {
    cmdline: String,
    status: DecompStatus,
}

/// Spawn the decompressor on an already-open file; stderr is inherited
/// like perl's `exec` failure warning path. The exit status is returned
/// for the caller to check at "close" time (after parse).
fn decompress_file(f: std::fs::File, comp: &str) -> (Vec<u8>, DecompPending) {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};
    let (prog0, args): (&str, &[&str]) = match comp {
        "gzip" => ("gunzip", &[]),
        "bzip2" => ("bunzip2", &[]),
        "lzma" => ("unxz", &["--format=lzma"]),
        "xz" => ("unxz", &["-T0"]),
        _ => unreachable!(),
    };
    let cmdline = std::iter::once(prog0)
        .chain(args.iter().copied())
        .collect::<Vec<_>>()
        .join(" ");
    let mut child = Command::new(prog0)
        .args(args)
        .stdin(Stdio::from(f))
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn();
    let mut out = Vec::new();
    let status = match &mut child {
        Ok(c) => {
            if let Some(mut so) = c.stdout.take() {
                use std::io::Read;
                let _ = so.read_to_end(&mut out);
            }
            match c.wait() {
                Ok(st) if st.success() => DecompStatus::Exit(0),
                Ok(st) => {
                    if let Some(sig) = st.signal() {
                        DecompStatus::Signal(sig)
                    } else {
                        DecompStatus::Exit(st.code().unwrap_or(1))
                    }
                }
                Err(_) => DecompStatus::Exit(1),
            }
        }
        Err(e) => {
            // perl: the child's exec failure surfaces via wait_child
            eprintln!("{prog0}: {e}");
            record_errno(e);
            DecompStatus::SpawnFail
        }
    };
    (out, DecompPending { cmdline, status })
}

/// `Dpkg::Interface::Storable::load` + the parse description used in
/// errors. Returns (text, desc, pending-decompressor-status).
/// Errors are `syserr` messages already formatted for `error()`.
fn load_control(path: &str) -> Result<(String, String, Option<DecompPending>), String> {
    if path == "-" {
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin().lock(), &mut buf)
            .map_err(|e| format!("cannot read -: {}", errno_text(&e)))?;
        LAST_ERRNO.store(0, Ordering::Relaxed);
        return Ok((
            String::from_utf8_lossy(&buf).into_owned(),
            "<standard input>".into(),
            None,
        ));
    }
    let p = std::path::Path::new(path);
    if p.is_dir() {
        // open() succeeds on a dir; readline yields nothing; close()
        // fails EISDIR → syserr "cannot close".
        let e = std::io::Error::from_raw_os_error(21);
        return Err(format!("cannot close {path}: {}", errno_text(&e)));
    }
    let (bytes, pending) = if let Some(comp) = compression_for(path) {
        match std::fs::File::open(p) {
            Ok(f) => {
                let (b, pend) = decompress_file(f, comp);
                (b, Some(pend))
            }
            Err(e) => return Err(format!("cannot read {path}: {}", errno_text(&e))),
        }
    } else {
        match std::fs::read(p) {
            Ok(b) => (b, None),
            Err(e) => return Err(format!("cannot read {path}: {}", errno_text(&e))),
        }
    };
    LAST_ERRNO.store(0, Ordering::Relaxed);
    Ok((
        String::from_utf8_lossy(&bytes).into_owned(),
        path.to_string(),
        pending,
    ))
}

/// `close($fh)` → `_cleanup()` → `subprocerr` on decompressor failure.
fn check_decomp_pending(pend: &DecompPending, prog: &str, err: &mut dyn Write) -> Result<(), Die> {
    match pend.status {
        DecompStatus::Exit(0) => Ok(()),
        DecompStatus::Signal(13) => Ok(()), // SIGPIPE tolerated
        DecompStatus::Exit(n) => Err(fatal_error(
            err,
            prog,
            &format!("{} subprocess returned exit status {}", pend.cmdline, n),
        )),
        DecompStatus::Signal(s) => Err(fatal_error(
            err,
            prog,
            &format!("{} subprocess was killed by signal {}", pend.cmdline, s),
        )),
        DecompStatus::SpawnFail => Err(fatal_error(
            err,
            prog,
            &format!("{} subprocess returned exit status 127", pend.cmdline),
        )),
    }
}

// ---------------------------------------------------------------------------
// Dpkg::Control::HashCore::parse — deb822 stanza parser
// ---------------------------------------------------------------------------

/// A parsed stanza: fields keyed by lowercased name (the tied hash
/// `lc()`s every access), value `None` models perl `undef`.
#[derive(Default)]
struct Stanza {
    fields: BTreeMap<String, Option<String>>,
}

impl Stanza {
    fn has(&self, name: &str) -> bool {
        self.fields.contains_key(&name.to_lowercase())
    }
    /// `$self->{$name}` — undef for absent or undef-valued fields.
    fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .get(&name.to_lowercase())
            .and_then(|v| v.as_deref())
    }
}

struct Parser<'a, 'b> {
    pos: usize,
    /// `$.` — 1-based count of lines consumed (cumulative across
    /// parse() calls on the same filehandle)
    lno: usize,
    lines: Vec<&'a str>,
    desc: &'a str,
    prog: &'a str,
    err: &'b mut dyn Write,
}

impl<'a, 'b> Parser<'a, 'b> {
    /// `parse_error` — "syntax error in %s at line %d: %s" then die.
    fn parse_error(&mut self, msg: &str) -> Die {
        let full = format!(
            "syntax error in {} at line {}: {}",
            self.desc, self.lno, msg
        );
        fatal_error(self.err, self.prog, &full)
    }

    /// One `Dpkg::Control->parse` call: consumes a single stanza,
    /// stopping at the first blank line or EOF. Returns None when no
    /// field was seen (`return defined($cf)`).
    fn parse_stanza(&mut self) -> Result<Option<Stanza>, Die> {
        let mut st = Stanza::default();
        let mut paraborder = true;
        let mut cf: Option<String> = None; // lc'd current field key
        while self.pos < self.lines.len() {
            let raw = self.lines[self.pos];
            self.pos += 1;
            self.lno += 1;
            let armor = raw;
            let line = rtrim_ps(raw); // chomp + s/\s+$//

            if line.is_empty() && paraborder {
                continue;
            }
            let lead = line.chars().next();
            if lead == Some('#') {
                continue;
            }
            paraborder = false;

            // field attempt: split /\s*:\s*/, line, 2. With no colon
            // the split yields the whole line as $name (undef value);
            // with a colon, name = text before it minus the \s* run,
            // value = text after it minus leading \s*.
            let (name, value) = match line.find(':') {
                Some(colon) => (rtrim_ps(&line[..colon]), ltrim_ps(&line[colon + 1..])),
                None => (line, ""),
            };
            // $name =~ /^\S+?$/ — single non-whitespace token
            if !name.is_empty() && !name.chars().any(is_pspace) {
                if lead == Some('-') {
                    return Err(self.parse_error("field cannot start with a hyphen"));
                }
                let lc = name.to_lowercase();
                if st.fields.contains_key(&lc) {
                    return Err(self.parse_error(&format!("duplicate field {name} found")));
                }
                // split drops the trailing empty field → undef value
                let v = if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
                st.fields.insert(lc.clone(), v);
                cf = Some(lc);
                continue;
            }

            // continuation: m/^\s(\s*\S.*)$/ — first char ws; rstripped
            // line of len ≥ 2 always has a non-ws char in the capture.
            if lead.is_some_and(is_pspace) && line.len() > 1 {
                let Some(cfkey) = cf.clone() else {
                    return Err(self.parse_error("continued value line not in field"));
                };
                let mut cont = &line[1..];
                if !cont.is_empty() && cont.chars().all(|c| c == '.') {
                    cont = &cont[1..]; // ^\.+$ → substr(.,1)
                }
                let cur = st.fields.entry(cfkey).or_insert(None);
                let mut nv = cur.take().unwrap_or_default();
                nv.push('\n');
                nv.push_str(cont);
                *cur = Some(nv);
                continue;
            }

            if line.is_empty() {
                break; // Finished parsing one stanza.
            }
            // allow_pgp is 0 → "-----BEGIN PGP SIGNED MESSAGE-----"
            // (allowing trailing [\r\t ]*) is always an error.
            if armor
                .trim_end_matches(['\r', '\t', ' '])
                .starts_with("-----BEGIN PGP SIGNED MESSAGE-----")
            {
                return Err(self.parse_error("OpenPGP signature not allowed here"));
            }
            return Err(self.parse_error("line with unknown format (not field-colon-value)"));
        }
        Ok(cf.map(|_| st))
    }
}

/// `Dpkg::Control::Info->parse` — first stanza is the source control,
/// following stanzas are binary packages. Returns the source stanza's
/// fields (tied-hash semantics); `None` models `source = undef`.
fn parse_info(
    text: &str,
    desc: &str,
    prog: &str,
    err: &mut dyn Write,
) -> Result<Option<Stanza>, Die> {
    let mut p = Parser {
        pos: 0,
        lno: 0,
        lines: text.lines().collect(),
        desc,
        prog,
        err,
    };
    let Some(source) = p.parse_stanza()? else {
        return Ok(None);
    };
    if !source.has("Source") {
        return Err(p.parse_error("first stanza lacks a 'Source' field"));
    }
    while let Some(pkg) = p.parse_stanza()? {
        if !pkg.has("Package") {
            return Err(p.parse_error("stanza lacks the 'Package' field"));
        }
        if !pkg.has("Architecture") {
            return Err(p.parse_error("stanza lacks the 'Architecture' field"));
        }
    }
    Ok(Some(source))
}

// ---------------------------------------------------------------------------
// Dpkg::Version — epoch/upstream/revision, version_check, compare parts
// ---------------------------------------------------------------------------

/// Relation constants exported by Dpkg::Version.
const REL_LT: &str = "<<";
const REL_LE: &str = "<=";
const REL_EQ: &str = "=";
const REL_GE: &str = ">=";
const REL_GT: &str = ">>";

#[derive(Clone, Debug)]
pub struct DpkgVersion {
    /// epoch string ("" only when input had an empty epoch part)
    epoch: String,
    no_epoch: bool,
    /// upstream version
    upstream: String,
    /// revision string ("" when input had an empty revision part)
    revision: String,
    no_revision: bool,
}

impl DpkgVersion {
    /// `Dpkg::Version->new($ver)` — no validation.
    pub fn new(ver: &str) -> Self {
        let (epoch, no_epoch, rest) = match ver.split_once(':') {
            // /^([^:]*):(.+)$/ — epoch may be empty, rest must be nonempty
            Some((e, r)) if !r.is_empty() => (e.to_string(), false, r),
            _ => (String::new(), true, ver),
        };
        let (upstream, revision, no_revision) = match rest.rsplit_once('-') {
            // /(.*)-(.*)$/ — greedy first group → split at last '-'
            Some((u, r)) => (u.to_string(), r.to_string(), false),
            None => (rest.to_string(), String::new(), true),
        };
        DpkgVersion {
            epoch,
            no_epoch,
            upstream,
            revision,
            no_revision,
        }
    }

    /// `as_string()` — omits epoch/revision when absent in input.
    fn as_string(&self) -> String {
        self.as_string_opts(false, false)
    }

    /// `as_string(%opts)` — `omit_epoch`/`omit_revision` force omission.
    pub fn as_string_opts(&self, omit_epoch: bool, omit_revision: bool) -> String {
        let no_epoch = omit_epoch || self.no_epoch;
        let no_revision = omit_revision || self.no_revision;
        let mut s = String::new();
        if !no_epoch {
            s.push_str(&self.epoch);
            s.push(':');
        }
        s.push_str(&self.upstream);
        if !no_revision {
            s.push('-');
            s.push_str(&self.revision);
        }
        s
    }

    /// `is_native()` — true when the input had no revision part.
    pub fn is_native(&self) -> bool {
        self.no_revision
    }

    /// `epoch()` — "0" when the input had no epoch part.
    pub fn epoch(&self) -> &str {
        if self.no_epoch {
            "0"
        } else {
            &self.epoch
        }
    }

    /// `version()` — the upstream part.
    pub fn version(&self) -> &str {
        &self.upstream
    }

    /// `revision()` — "0" when the input had no revision part.
    pub fn revision(&self) -> &str {
        if self.no_revision {
            "0"
        } else {
            &self.revision
        }
    }

    /// `is_valid()` → `version_check($self)` on the string form.
    fn is_valid(&self) -> bool {
        version_check(&self.as_string())
    }
}

/// `version_check($version)` in list context — Ok(()) models perl's
/// `(1, '')`, Err(msg) models `(0, $msg)`.
pub fn version_check_full(ver: &str) -> Result<(), String> {
    if ver.is_empty() {
        return Err("version number cannot be empty".to_string());
    }
    let v = DpkgVersion::new(ver);
    if v.epoch().is_empty() {
        return Err("epoch part of the version number cannot be empty".to_string());
    }
    if v.version().is_empty() {
        return Err("upstream version cannot be empty".to_string());
    }
    if v.revision().is_empty() {
        return Err("revision cannot be empty".to_string());
    }
    if v.version()
        .chars()
        .next()
        .is_some_and(|c| !c.is_ascii_digit())
    {
        return Err("version number does not start with digit".to_string());
    }
    if let Some(c) = ver
        .chars()
        .find(|&c| !matches!(c, '-' | '+' | ':' | '.' | '0'..='9' | 'a'..='z' | 'A'..='Z' | '~'))
    {
        return Err(format!("version number contains illegal character '{c}'"));
    }
    if !v.epoch().chars().all(|c| c.is_ascii_digit()) {
        return Err(format!(
            "epoch part of the version number is not a number: '{}'",
            v.epoch()
        ));
    }
    Ok(())
}

/// `version_check($version)` on a plain string.
fn version_check(ver: &str) -> bool {
    if ver.is_empty() {
        return false; // 'version number cannot be empty'
    }
    let v = DpkgVersion::new(ver);
    // epoch() — "0" when absent, the raw string otherwise
    let epoch = if v.no_epoch { "0" } else { v.epoch.as_str() };
    if epoch.is_empty() {
        return false;
    }
    if v.upstream.is_empty() {
        return false;
    }
    let revision = if v.no_revision {
        "0"
    } else {
        v.revision.as_str()
    };
    if revision.is_empty() {
        return false;
    }
    if !v.upstream.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    // $str =~ m/([^-+:.0-9a-zA-Z~])/
    if ver
        .chars()
        .any(|c| !matches!(c, '-' | '+' | ':' | '.' | '0'..='9' | 'a'..='z' | 'A'..='Z' | '~'))
    {
        return false;
    }
    // epoch !~ /^\d*$/
    if !epoch.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    true
}

/// `version_split_digits` — split at digit/non-digit boundaries.
fn split_digits(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_digit: Option<bool> = None;
    for c in s.chars() {
        let d = c.is_ascii_digit();
        if let Some(cd) = cur_digit {
            if cd != d {
                out.push(std::mem::take(&mut cur));
            }
        }
        cur_digit = Some(d);
        cur.push(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `_version_order` — char ordering for version_compare_string.
fn version_order(x: Option<char>) -> i64 {
    match x {
        None => 0,
        Some('~') => -1,
        Some(c) if c.is_ascii_digit() => c as i64 - '0' as i64 + 1,
        Some(c) if c.is_ascii_alphabetic() => c as i64,
        Some(c) => c as i64 + 256,
    }
}

/// `version_compare_string($a, $b)` — char-wise with version_order.
fn version_compare_string(a: &str, b: &str) -> i32 {
    let mut ac = a.chars();
    let mut bc = b.chars();
    loop {
        let (x, y) = (version_order(ac.next()), version_order(bc.next()));
        if x == 0 && y == 0 {
            return 0;
        }
        if x > y {
            return 1;
        }
        if x < y {
            return -1;
        }
    }
}

/// `version_compare_part($a, $b)` — split_digits then pairwise compare.
fn version_compare_part(a: &str, b: &str) -> i32 {
    let mut ai = split_digits(a).into_iter();
    let mut bi = split_digits(b).into_iter();
    loop {
        let (x, y) = (ai.next(), bi.next());
        if x.is_none() && y.is_none() {
            return 0;
        }
        // $a ||= 0 — undef/''/'0' all behave as "0"
        let xs = x.as_deref().unwrap_or("");
        let ys = y.as_deref().unwrap_or("");
        let xs = if xs.is_empty() || xs == "0" { "0" } else { xs };
        let ys = if ys.is_empty() || ys == "0" { "0" } else { ys };
        let xn = xs.bytes().all(|b| b.is_ascii_digit());
        let yn = ys.bytes().all(|b| b.is_ascii_digit());
        if xn && yn {
            // numerical comparison — compare by value; perl <=> on
            // digit strings is numeric so "01" == "1"
            let cmp = cmp_digit_str(xs, ys);
            if cmp != 0 {
                return cmp;
            }
        } else {
            let c = version_compare_string(xs, ys);
            if c != 0 {
                return c;
            }
        }
    }
}

/// Numeric compare of two all-digit strings (arbitrary precision via
/// length-then-lexicographic on leading-zero-stripped forms).
fn cmp_digit_str(a: &str, b: &str) -> i32 {
    let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
    let (a, b) = (
        if a.is_empty() { "0" } else { a },
        if b.is_empty() { "0" } else { b },
    );
    match a.len().cmp(&b.len()).then_with(|| a.cmp(b)) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// `_comparison` — epoch, upstream, revision parts in order.
fn version_compare_parts(a: &DpkgVersion, b: &DpkgVersion) -> i32 {
    let ae = if a.no_epoch { "0" } else { a.epoch.as_str() };
    let be = if b.no_epoch { "0" } else { b.epoch.as_str() };
    let r = version_compare_part(ae, be);
    if r != 0 {
        return r;
    }
    let r = version_compare_part(&a.upstream, &b.upstream);
    if r != 0 {
        return r;
    }
    let ar = if a.no_revision {
        "0"
    } else {
        a.revision.as_str()
    };
    let br = if b.no_revision {
        "0"
    } else {
        b.revision.as_str()
    };
    version_compare_part(ar, br)
}

/// `version_normalize_relation` — maps input relation strings to REL_*
/// consts; emits deprecation warnings for '>' and '<'.
fn normalize_relation(rel: &str, prog: &str, err: &mut dyn Write) -> &'static str {
    match rel {
        ">" => {
            warn(err, prog, "relation > is deprecated: use >> or >=");
            REL_GE
        }
        "<" => {
            warn(err, prog, "relation < is deprecated: use << or <=");
            REL_LE
        }
        ">>" | "gt" => REL_GT,
        ">=" | "ge" => REL_GE,
        "=" | "eq" => REL_EQ,
        "<=" | "le" => REL_LE,
        "<<" | "lt" => REL_LT,
        _ => unreachable!("bad relation"),
    }
}

/// `version_compare_relation($a, $rel, $b)` — compares installed
/// version string $a against required version object $b under $rel.
/// Dies (error()) when either version is invalid.
fn version_compare_relation(
    prog: &str,
    err: &mut dyn Write,
    installed: &str,
    rel: &str,
    required: &DpkgVersion,
) -> Result<bool, Die> {
    // version_compare(installed, required): check=>1 on both string
    // forms — the required object stringifies via as_string first.
    let req_str = required.as_string();
    if !version_check(installed) {
        return Err(fatal_error(
            err,
            prog,
            &format!("{installed} is not a valid version"),
        ));
    }
    if !version_check(&req_str) {
        return Err(fatal_error(
            err,
            prog,
            &format!("{req_str} is not a valid version"),
        ));
    }
    let vi = DpkgVersion::new(installed);
    let vr = DpkgVersion::new(&req_str);
    let res = version_compare_parts(&vi, &vr);
    Ok(match rel {
        REL_GT => res > 0,
        REL_GE => res >= 0,
        REL_EQ => res == 0,
        REL_LE => res <= 0,
        REL_LT => res < 0,
        _ => unreachable!("unsupported relation"),
    })
}

// ---------------------------------------------------------------------------
// Dpkg::Arch helpers used by deps parsing
// ---------------------------------------------------------------------------

/// `debarch_is_illegal($arch)` — ^!?[a-zA-Z0-9][a-zA-Z0-9-]*$
fn arch_item_illegal(item: &str) -> bool {
    let body = item.strip_prefix('!').unwrap_or(item);
    if body.is_empty() {
        return true;
    }
    let mut chars = body.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    !chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// `debarch_to_debtuple($arch)` validity — the arch must exist in the
/// tuple table ('all'/'any'/'linux-any' are not valid here).
fn arch_is_valid_tuple(arch: &str) -> bool {
    sigmaos_dpkg_architecture::arch_to_gnutriplet(arch).is_some()
}

// ---------------------------------------------------------------------------
// Dpkg::BuildProfiles
// ---------------------------------------------------------------------------

/// `parse_build_profiles($string)` — [[restr...], ...] conjunctions.
fn parse_build_profiles(string: &str) -> Vec<Vec<String>> {
    // $string =~ s/^\s*<\s*(.*)\s*>\s*$/$1/
    let s = {
        let t = string.trim_matches(is_pspace);
        if t.len() >= 2 && t.starts_with('<') && t.ends_with('>') {
            // (.*) is greedy: captures between the first '<' and the
            // last '>', with \s* absorbing edge whitespace.
            t[1..t.len() - 1].trim_matches(is_pspace).to_string()
        } else {
            string.to_string()
        }
    };
    // split /\s*>\s+<\s*/ — '>' then REQUIRED whitespace then '<'
    let bytes = s.as_bytes();
    let n = bytes.len();
    let mut groups: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'>' {
            // try to match \s+<\s* after this '>'
            let mut k = i + 1;
            let ws_start = k;
            while k < n && ws_byte(bytes[k]) {
                k += 1;
            }
            if k > ws_start && k < n && bytes[k] == b'<' {
                let mut m = k + 1;
                while m < n && ws_byte(bytes[m]) {
                    m += 1;
                }
                groups.push(std::mem::take(&mut cur));
                i = m;
                continue;
            }
        }
        // byte-wise copy is fine: input is ASCII dep text
        cur.push(bytes[i] as char);
        i += 1;
    }
    groups.push(cur);
    groups.iter().map(|g| split_space(g)).collect()
}

/// `evaluate_restriction_formula(\@formula, \@profiles)`.
fn evaluate_restriction_formula(formula: &[Vec<String>], profiles: &[String]) -> bool {
    for restrlist in formula {
        let mut seen_profile = true;
        for restriction in restrlist {
            // next if $restriction !~ m/^(!)?(.+)/
            let (negated, profile) = if let Some(rest) = restriction.strip_prefix('!') {
                if rest.is_empty() {
                    continue;
                }
                (true, rest)
            } else if restriction.is_empty() {
                continue;
            } else {
                (false, restriction.as_str())
            };
            let found = profiles.iter().any(|p| p == profile);
            // If a negative set profile is encountered, stop processing.
            // If a positive unset profile is encountered, stop processing.
            if found == negated {
                seen_profile = false;
                break;
            }
        }
        // This conjunction evaluated to true so we don't have to
        // evaluate the others.
        if seen_profile {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Vendor hooks — builtin-build-depends / builtin-build-conflicts /
// update-buildprofiles
// ---------------------------------------------------------------------------

/// Origins file name candidates for a vendor name (mirrors
/// Dpkg::Vendor::get_vendor_file candidate resolution, simplified to
/// the common cases).
fn vendor_file_candidates(origins_dir: &str, vendor: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let lc = vendor.to_lowercase();
    let sep_clean: String = lc.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let dashed: String = vendor
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    for name in [lc.clone(), vendor.to_string(), dashed, sep_clean] {
        let p = format!("{origins_dir}/{name}");
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

fn read_vendor_field(origins_dir: &str, vendor: &str, field: &str) -> Option<String> {
    for cand in vendor_file_candidates(origins_dir, vendor) {
        if let Ok(text) = std::fs::read_to_string(&cand) {
            for line in text.lines() {
                if let Some(v) = line.strip_prefix(&format!("{field}:")) {
                    let v = v.trim();
                    if !v.is_empty() {
                        return Some(v.to_string());
                    }
                }
            }
        }
    }
    None
}

/// `get_current_vendor()` — DEB_VENDOR → origins/default Vendor field.
fn current_vendor(origins_dir: &str) -> Option<String> {
    if let Ok(v) = std::env::var("DEB_VENDOR") {
        if let Some(vendor) = read_vendor_field(origins_dir, &v, "Vendor") {
            return Some(vendor);
        }
    }
    read_vendor_field(origins_dir, "default", "Vendor")
}

/// Module-name candidates for Dpkg::Vendor::<Name> lookup.
fn vendor_module_names(vendor: &str) -> Vec<String> {
    let parts: Vec<&str> = vendor
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
        .collect();
    let cap = |lower: bool| -> String {
        parts
            .iter()
            .map(|p| {
                let l = if lower {
                    p.to_lowercase()
                } else {
                    p.to_string()
                };
                let mut c = l.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                    None => String::new(),
                }
            })
            .collect()
    };
    let mut names: Vec<String> = Vec::new();
    for n in [cap(false), cap(true)] {
        if !n.is_empty() && !names.contains(&n) {
            names.push(n);
        }
    }
    // obsolete lookups (ucfirst, ucfirst-lc, as-is, lc)
    let lc = vendor.to_lowercase();
    let mut uc = vendor.chars();
    let ucfirst = match uc.next() {
        Some(f) => f.to_uppercase().collect::<String>() + uc.as_str(),
        None => vendor.to_string(),
    };
    let mut ulc = lc.chars();
    let ucfirst_lc = match ulc.next() {
        Some(f) => f.to_uppercase().collect::<String>() + ulc.as_str(),
        None => lc.clone(),
    };
    for n in [ucfirst, ucfirst_lc, vendor.to_string(), lc] {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

/// Known vendor module behaviors: (builtin_build_depends,
/// builtin_build_conflicts, noudeb_profile_hook).
fn vendor_behavior(vendor: &str) -> (Vec<String>, Vec<String>, bool) {
    // get_vendor_object: module lookup by name candidates, then
    // Parent chain from the origins file, else Default.
    let mut current = vendor.to_string();
    for _ in 0..8 {
        for name in vendor_module_names(&current) {
            match name.as_str() {
                "Default" => return (vec![], vec![], false),
                "Debian" => return (vec!["build-essential:native".into()], vec![], false),
                "Ubuntu" => return (vec!["build-essential:native".into()], vec![], true),
                "Devuan" => return (vec![], vec![], false),
                _ => {}
            }
        }
        let origins =
            std::env::var("DPKG_ORIGINS_DIR").unwrap_or_else(|_| "/etc/dpkg/origins".to_string());
        match read_vendor_field(&origins, &current, "Parent") {
            Some(p) => current = p,
            None => return (vec![], vec![], false),
        }
    }
    (vec![], vec![], false)
}

/// `run_vendor_hook('update-buildprofiles', \@profiles)` — Ubuntu
/// prepends 'noudeb' unless a noudeb-family profile exists, and strips
/// '!noudeb'.
fn update_build_profiles(profiles: &mut Vec<String>, noudeb_hook: bool) {
    if !noudeb_hook {
        return;
    }
    if !profiles.iter().any(|p| p == "noudeb" || p == "!noudeb") {
        profiles.insert(0, "noudeb".to_string());
    } else {
        profiles.retain(|p| p != "!noudeb");
    }
}

// ---------------------------------------------------------------------------
// Build profiles state
// ---------------------------------------------------------------------------

struct ProfileState {
    cache_profiles: bool,
    build_profiles: Vec<String>,
    vendor: (Vec<String>, Vec<String>, bool), // (builtin deps, conflicts, noudeb)
}

impl ProfileState {
    fn new() -> Self {
        let origins =
            std::env::var("DPKG_ORIGINS_DIR").unwrap_or_else(|_| "/etc/dpkg/origins".to_string());
        let vendor_name = current_vendor(&origins).unwrap_or_else(|| "Default".into());
        ProfileState {
            cache_profiles: false,
            build_profiles: Vec::new(),
            vendor: vendor_behavior(&vendor_name),
        }
    }

    /// `set_build_profiles(@profiles)` — -P comma-split values; env
    /// fallback when empty; vendor hook; sets DEB_BUILD_PROFILES.
    fn set_build_profiles(&mut self, profiles: Vec<String>) {
        self.cache_profiles = true;
        let mut profiles = profiles;
        if profiles.is_empty() && std::env::var_os("DEB_BUILD_PROFILES").is_some() {
            profiles = split_space_perl(&std::env::var("DEB_BUILD_PROFILES").unwrap_or_default());
        }
        update_build_profiles(&mut profiles, self.vendor.2);
        std::env::set_var("DEB_BUILD_PROFILES", profiles.join(" "));
        self.build_profiles = profiles;
    }

    /// `get_build_profiles()` — cached or DEB_BUILD_PROFILES env
    /// (exists-check, split ' ') + vendor hook, then cached.
    fn get_build_profiles(&mut self) -> Vec<String> {
        if self.cache_profiles {
            return self.build_profiles.clone();
        }
        self.build_profiles = if std::env::var_os("DEB_BUILD_PROFILES").is_some() {
            split_space_perl(&std::env::var("DEB_BUILD_PROFILES").unwrap_or_default())
        } else {
            Vec::new()
        };
        self.cache_profiles = true;
        update_build_profiles(&mut self.build_profiles, self.vendor.2);
        self.build_profiles.clone()
    }
}

// ---------------------------------------------------------------------------
// Dpkg::Deps::Simple — single dependency parse + arch/profile reduction
// ---------------------------------------------------------------------------

/// Tri-state evaluation result: `Some(true)`/`Some(false)`/`None` (undef).
pub type Tri = Option<bool>;

/// `Dpkg::Deps::Simple` — one package dependency.
#[derive(Clone)]
pub struct Simple {
    /// Package name — `None` models the reset/empty dependency.
    pub package: Option<String>,
    /// `:any`, `:native`, or an explicit arch qualifier
    archqual: Option<String>,
    /// normalized REL_* relation (only meaningful with `version`)
    relation: Option<&'static str>,
    /// Dpkg::Version object (constructed without validation)
    version: Option<DpkgVersion>,
    /// `[arch ...]` list — kept as parsed; '!' entries retain the bang
    arches: Option<Vec<String>>,
    /// `<...>` restriction formula: disjunction of profile conjunctions
    restrictions: Option<Vec<Vec<String>>>,
    host_arch: Option<String>,
    build_arch: Option<String>,
}

impl Simple {
    fn blank(host_arch: Option<String>, build_arch: Option<String>) -> Self {
        Simple {
            package: None,
            archqual: None,
            relation: None,
            version: None,
            arches: None,
            restrictions: None,
            host_arch,
            build_arch,
        }
    }

    fn reset(&mut self) {
        self.package = None;
        self.archqual = None;
        self.relation = None;
        self.version = None;
        self.arches = None;
        self.restrictions = None;
    }

    /// `is_empty` — package field undef.
    pub fn is_empty(&self) -> bool {
        self.package.is_none()
    }

    /// `$dep->{relation}` — the normalized REL_* constant or None.
    pub fn relation(&self) -> Option<&'static str> {
        self.relation
    }

    /// `$dep->{version}` stringified (full as_string form).
    pub fn version_string(&self) -> String {
        self.version
            .as_ref()
            .map(|v| v.as_string())
            .unwrap_or_default()
    }

    /// `arch_is_concerned($host_arch)`.
    fn arch_is_concerned(&self, host_arch: &str) -> bool {
        if self.package.is_none() {
            return false;
        }
        match &self.arches {
            None => true,
            Some(a) => sigmaos_dpkg_architecture::arch_is_concerned(host_arch, a),
        }
    }

    /// `reduce_arch($host_arch)` — unconcerned deps are reset, concerned
    /// deps lose their arch list.
    fn reduce_arch(&mut self, host_arch: &str) {
        if !self.arch_is_concerned(host_arch) {
            self.reset();
        } else {
            self.arches = None;
        }
    }

    /// `profile_is_concerned(\@build_profiles)`.
    fn profile_is_concerned(&self, build_profiles: &[String]) -> bool {
        if self.package.is_none() {
            return false;
        }
        match &self.restrictions {
            None => true,
            Some(f) => evaluate_restriction_formula(f, build_profiles),
        }
    }

    /// `reduce_profiles(\@build_profiles)`.
    fn reduce_profiles(&mut self, build_profiles: &[String]) {
        if !self.profile_is_concerned(build_profiles) {
            self.reset();
        } else {
            self.restrictions = None;
        }
    }

    /// `output()` — "pkg[:qual] [(rel ver)] [[arches]] [<restr>...]"
    pub fn output(&self) -> String {
        let mut res = self.package.clone().unwrap_or_default();
        if let Some(aq) = &self.archqual {
            res.push(':');
            res.push_str(aq);
        }
        if let (Some(rel), Some(v)) = (self.relation, &self.version) {
            res.push_str(&format!(" ({rel} {})", v.as_string()));
        }
        if let Some(arches) = &self.arches {
            res.push_str(&format!(" [{}]", arches.join(" ")));
        }
        if let Some(restr) = &self.restrictions {
            for restrlist in restr {
                res.push_str(&format!(" <{}>", restrlist.join(" ")));
            }
        }
        res
    }

    /// `_arch_is_superset(\@p, \@q)`.
    fn arch_is_superset(p: &Option<Vec<String>>, q: &Option<Vec<String>>) -> bool {
        let (Some(p), Some(q)) = (p, q) else {
            // undef p is a superset of anything; defined p vs undef q is not
            return p.is_none();
        };
        let p_neg = p.first().is_some_and(|a| a.starts_with('!'));
        let q_neg = q.first().is_some_and(|a| a.starts_with('!'));
        if !p_neg && !q_neg {
            let pset: std::collections::HashSet<&String> = p.iter().collect();
            q.iter().all(|a| pset.contains(a))
        } else if p_neg && q_neg {
            let qset: std::collections::HashSet<&String> = q.iter().collect();
            p.iter().all(|a| qset.contains(a))
        } else if !p_neg && q_neg {
            false
        } else {
            // p negated, q positive: fail if any negated p arch (sans '!')
            // appears in q
            let qset: std::collections::HashSet<&str> = q.iter().map(String::as_str).collect();
            !p.iter().any(|a| qset.contains(&a[1..]))
        }
    }

    /// `_arch_qualifier_implies($p, $q)` — equal or both undef.
    fn arch_qualifier_implies(p: &Option<String>, q: &Option<String>) -> bool {
        match (p, q) {
            (Some(a), Some(b)) => a == b,
            (None, None) => true,
            _ => false,
        }
    }

    /// `_restrictions_imply($p, \@q)` — every q conjunction must appear
    /// in p (compared as sorted, space-joined strings).
    fn restrictions_imply(p: &Option<Vec<Vec<String>>>, q: &Option<Vec<Vec<String>>>) -> bool {
        let (Some(p), Some(q)) = (p, q) else {
            return p.is_none();
        };
        let key = |list: &[String]| {
            let mut v = list.to_vec();
            v.sort();
            v.join(" ")
        };
        let mut restr: std::collections::HashSet<String> = q.iter().map(|l| key(l)).collect();
        for l in p {
            restr.remove(&key(l));
        }
        restr.is_empty()
    }

    /// `Dpkg::Deps::Simple::parse_string` — sequential port of the
    /// upstream regex with perl backtracking semantics.
    /// Ok(true) = parsed; Ok(false) = no match (caller warns).
    fn parse_string(
        &mut self,
        dep: &str,
        build_dep: bool,
        tests_dep: bool,
        prog: &str,
        err: &mut dyn Write,
    ) -> Result<bool, Die> {
        let b = dep.as_bytes();
        let n = b.len();
        let mut i = 0usize;
        while i < n && ws_byte(b[i]) {
            i += 1;
        }
        // package name: [a-zA-Z0-9][a-zA-Z0-9+.-]* — tests_dep also
        // allows '@' anywhere in the name (pkgname_re
        // qr/[\@a-zA-Z0-9][\@a-zA-Z0-9+.-]*/).
        let pkg_char = |c: u8| {
            c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-') || (tests_dep && c == b'@')
        };
        if i >= n || !(b[i].is_ascii_alphanumeric() || (tests_dep && b[i] == b'@')) {
            return Ok(false);
        }
        let ps = i;
        i += 1;
        while i < n && pkg_char(b[i]) {
            i += 1;
        }
        let package = dep[ps..i].to_string();

        // optional :archqual — ':' immediately after the name
        let mut archqual: Option<String> = None;
        if i < n && b[i] == b':' {
            let mut j = i + 1;
            if j < n && b[j].is_ascii_alphanumeric() {
                let s = j;
                j += 1;
                while j < n && (b[j].is_ascii_alphanumeric() || b[j] == b'-') {
                    j += 1;
                }
                archqual = Some(dep[s..j].to_string());
                i = j;
            }
            // invalid archqual → group fails → ':' remains → tail fails
        }

        // version-group candidates in perl alternation order
        let vsave = i;
        let mut cands: Vec<(&'static str, &str, usize)> = Vec::new();
        {
            let mut j = i;
            while j < n && ws_byte(b[j]) {
                j += 1;
            }
            if j < n && b[j] == b'(' {
                let mut k = j + 1;
                while k < n && ws_byte(b[k]) {
                    k += 1;
                }
                for rel in ["<<", "<=", "=", ">=", ">>", "<", ">"] {
                    if !dep[k..].starts_with(rel) {
                        continue;
                    }
                    let mut m = k + rel.len();
                    while m < n && ws_byte(b[m]) {
                        m += 1;
                    }
                    let vs = m;
                    while m < n && b[m] != b')' && !ws_byte(b[m]) {
                        m += 1;
                    }
                    if m == vs {
                        continue;
                    }
                    let mut e = m;
                    while e < n && ws_byte(b[e]) {
                        e += 1;
                    }
                    if e < n && b[e] == b')' {
                        cands.push((rel, &dep[vs..m], e + 1));
                    }
                }
            }
        }

        for (rel, ver, epos) in cands {
            if let Some((arches, restr_raw)) = match_tail(dep, epos) {
                return self.finish(
                    package,
                    archqual,
                    Some((rel, ver)),
                    arches,
                    restr_raw,
                    build_dep,
                    prog,
                    err,
                );
            }
        }
        if let Some((arches, restr_raw)) = match_tail(dep, vsave) {
            return self.finish(
                package, archqual, None, arches, restr_raw, build_dep, prog, err,
            );
        }
        Ok(false)
    }

    /// Populate fields after a successful full-string match.
    #[allow(clippy::too_many_arguments)]
    fn finish(
        &mut self,
        package: String,
        archqual: Option<String>,
        ver: Option<(&'static str, &str)>,
        arches: Option<(String, Vec<String>)>,
        restr_raw: Option<String>,
        build_dep: bool,
        prog: &str,
        err: &mut dyn Write,
    ) -> Result<bool, Die> {
        // `:native` is rejected unless build_dep — parse fails so the
        // caller emits "can't parse dependency".
        if archqual.as_deref() == Some("native") && !build_dep {
            return Ok(false);
        }
        self.package = Some(package);
        self.archqual = archqual;
        if let Some((rel, v)) = ver {
            self.relation = Some(normalize_relation(rel, prog, err));
            self.version = Some(DpkgVersion::new(v));
        }
        if let Some((raw, list)) = arches {
            for it in &list {
                if arch_item_illegal(it) {
                    return Err(fatal_error(
                        err,
                        prog,
                        &format!("'{}' is not a legal architecture in list '{}'", it, raw),
                    ));
                }
            }
            self.arches = Some(list);
        }
        if let Some(raw) = restr_raw {
            self.restrictions = Some(parse_build_profiles(&raw));
        }
        Ok(true)
    }

    /// `implies($o)` — tri-state; recursive over And/Or arguments.
    fn implies(&self, o: &Dep) -> Tri {
        match o {
            Dep::Simple(os) => {
                // An implication is only possible on the same package
                if self.package != os.package {
                    return None;
                }
                if !Self::arch_is_superset(&self.arches, &os.arches) {
                    return None;
                }
                if !Self::arch_qualifier_implies(&self.archqual, &os.archqual) {
                    return None;
                }
                if !Self::restrictions_imply(&self.restrictions, &os.restrictions) {
                    return None;
                }
                // o has no version clause → self is stronger
                let Some(rel_q) = os.relation else {
                    return Some(true);
                };
                // o has a clause but self doesn't → no implication
                let rel_p = self.relation?;
                deps_eval_implication(rel_p, self.version.as_ref(), rel_q, os.version.as_ref())
            }
            Dep::And(ov) => {
                // TRUE: imply all; FALSE: disprove at least one
                let mut res: Tri = Some(true);
                for dep in ov.iter() {
                    let imp = self.implies(dep);
                    if imp != Some(true) {
                        res = imp;
                        if imp.is_some() {
                            break;
                        }
                    }
                }
                res
            }
            Dep::Or(ov) => {
                // TRUE: imply at least one; FALSE: disprove all
                let mut res: Tri = None;
                for dep in ov.iter() {
                    let imp = self.implies(dep);
                    if let Some(iv) = imp {
                        if res.is_none() {
                            res = Some(iv);
                        } else if iv {
                            res = Some(true);
                        } else {
                            res = Some(false);
                        }
                        if res == Some(true) {
                            break;
                        }
                    }
                }
                res
            }
            // upstream croaks — unreachable (Union never nests)
            Dep::Union(_) => None,
        }
    }

    /// `merge_union($o)` — mutate self to cover both deps; true on merge.
    fn merge_union(&mut self, o: &Dep) -> bool {
        let Dep::Simple(os) = o else {
            return false;
        };
        if self.is_empty() || os.is_empty() {
            return false;
        }
        if self.package != os.package {
            return false;
        }
        if self.arches.is_some() || os.arches.is_some() {
            return false;
        }
        if os.relation.is_none() && self.relation.is_some() {
            // union is the non-versioned dependency
            self.relation = None;
            self.version = None;
            return true;
        }
        match self.implies(o) {
            Some(true) => {
                self.relation = os.relation;
                self.version = os.version.clone();
                true
            }
            Some(false) => false,
            None => {
                let me = Dep::Simple(Box::new(self.clone()));
                matches!(os.implies(&me), Some(true))
            }
        }
    }
}

/// Tail matcher for parse_string: optional `[arches]`, optional
/// `<restrictions>` groups, then `\s*$`.
/// Returns (arches_raw+list, restrictions_raw).
/// (arches capture, restrictions raw) from match_tail.
type TailMatch = (Option<(String, Vec<String>)>, Option<String>);

fn match_tail(dep: &str, pos: usize) -> Option<TailMatch> {
    let b = dep.as_bytes();
    let n = b.len();
    let mut p = pos;

    // (?: \s* \[ \s* ([^\]]+) \s* \] )?
    let mut arches: Option<(String, Vec<String>)> = None;
    {
        let mut j = p;
        while j < n && ws_byte(b[j]) {
            j += 1;
        }
        if j < n && b[j] == b'[' {
            let mut k = j + 1;
            while k < n && b[k] != b']' {
                k += 1;
            }
            if k < n {
                let inner = &dep[j + 1..k];
                if !inner.is_empty() {
                    // \s*([^\]]+)\s* — leading ws eaten by \s*; the
                    // capture keeps trailing ws; all-ws inner
                    // backtracks to the final ws char.
                    let mut cap = inner.trim_start_matches(is_pspace);
                    if cap.is_empty() {
                        cap = &inner[inner.len() - 1..];
                    }
                    arches = Some((cap.to_string(), split_space(cap)));
                    p = k + 1;
                }
            }
        }
    }

    // ((?: \s* < \s* [^>]+ \s* > )+ )? — $6 is the whole matched span
    let mut restr_raw: Option<String> = None;
    {
        let start = p;
        let mut j = p;
        loop {
            let mut k = j;
            while k < n && ws_byte(b[k]) {
                k += 1;
            }
            if k < n && b[k] == b'<' {
                let mut m = k + 1;
                while m < n && ws_byte(b[m]) {
                    m += 1;
                }
                let is = m;
                while m < n && b[m] != b'>' {
                    m += 1;
                }
                if m > is {
                    let mut e = m;
                    while e < n && ws_byte(b[e]) {
                        e += 1;
                    }
                    if e < n && b[e] == b'>' {
                        j = e + 1;
                        continue;
                    }
                }
            }
            break;
        }
        if j > start {
            restr_raw = Some(dep[start..j].to_string());
            p = j;
        }
    }

    let mut e = p;
    while e < n && ws_byte(b[e]) {
        e += 1;
    }
    if e != n {
        return None;
    }
    Some((arches, restr_raw))
}

// ---------------------------------------------------------------------------
// Dependency tree: AND / OR / Union containers
// ---------------------------------------------------------------------------

/// A dependency node — AND (comma list), OR (`|` alternates), Union
/// (top-level comma list for Build-Conflicts), or Simple.
#[derive(Clone)]
pub enum Dep {
    Simple(Box<Simple>),
    And(Vec<Dep>),
    Or(Vec<Dep>),
    Union(Vec<Dep>),
}

impl Dep {
    /// Child dependencies (empty for Simple).
    pub fn children(&self) -> &[Dep] {
        match self {
            Dep::Simple(_) => &[],
            Dep::And(v) | Dep::Or(v) | Dep::Union(v) => v,
        }
    }

    fn children_mut(&mut self) -> Option<&mut Vec<Dep>> {
        match self {
            Dep::Simple(_) => None,
            Dep::And(v) | Dep::Or(v) | Dep::Union(v) => Some(v),
        }
    }

    /// `is_empty` — Multiple: empty list; Simple: package undef.
    pub fn is_empty(&self) -> bool {
        match self {
            Dep::Simple(s) => s.is_empty(),
            _ => self.children().is_empty(),
        }
    }

    /// `get_deps` — Simple returns itself unconditionally; containers
    /// return non-empty children.
    pub fn get_deps(&self) -> Vec<&Dep> {
        match self {
            Dep::Simple(_) => vec![self],
            _ => self.children().iter().filter(|d| !d.is_empty()).collect(),
        }
    }

    /// `output()` — AND/Union join ", ", OR joins " | ".
    pub fn output(&self) -> String {
        match self {
            Dep::Simple(s) => s.output(),
            Dep::Or(_) => self
                .get_deps()
                .iter()
                .map(|d| d.output())
                .collect::<Vec<_>>()
                .join(" | "),
            _ => self
                .get_deps()
                .iter()
                .map(|d| d.output())
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    /// `get_evaluation(\@facts)` — tri-state.
    fn get_evaluation(&self, facts: &Facts, prog: &str, err: &mut dyn Write) -> Result<Tri, Die> {
        match self {
            Dep::Simple(s) => {
                if s.package.is_none() {
                    Ok(None)
                } else {
                    facts.evaluate_simple_dep(s, prog, err)
                }
            }
            Dep::And(_) => {
                // 0 if any dep is 0; undef if any is undef; else 1
                let mut result: Tri = Some(true);
                for dep in self.get_deps() {
                    let eval = dep.get_evaluation(facts, prog, err)?;
                    if eval.is_none() {
                        result = None;
                    } else if eval == Some(false) {
                        result = Some(false);
                        break;
                    }
                }
                Ok(result)
            }
            Dep::Or(_) => {
                // 1 if any dep is 1; undef if any is undef; else 0
                let mut result: Tri = Some(false);
                for dep in self.get_deps() {
                    let eval = dep.get_evaluation(facts, prog, err)?;
                    if eval.is_none() {
                        result = None;
                    } else if eval == Some(true) {
                        result = Some(true);
                        break;
                    }
                }
                Ok(result)
            }
            Dep::Union(_) => Ok(None),
        }
    }

    /// `simplify_deps(\@facts)`.
    pub fn simplify_deps(
        &mut self,
        facts: &Facts,
        prog: &str,
        err: &mut dyn Write,
    ) -> Result<(), Die> {
        match self {
            Dep::Simple(s) => {
                if s.package.is_some() && facts.evaluate_simple_dep(s, prog, err)? == Some(true) {
                    s.reset();
                }
                Ok(())
            }
            Dep::And(_) => self.simplify_and(facts, prog, err),
            Dep::Or(_) => self.simplify_or(facts, prog, err),
            Dep::Union(_) => {
                self.simplify_union();
                Ok(())
            }
        }
    }

    /// AND::simplify_deps — drop satisfied deps, skip deps implied by
    /// already-kept or later deps.
    fn simplify_and(&mut self, facts: &Facts, prog: &str, err: &mut dyn Write) -> Result<(), Die> {
        let Some(list) = self.children_mut() else {
            return Ok(());
        };
        let mut new: Vec<Dep> = Vec::new();
        let mut rest: std::collections::VecDeque<Dep> = std::mem::take(list).into_iter().collect();
        while let Some(dep) = rest.pop_front() {
            if dep.get_evaluation(facts, prog, err)? == Some(true) {
                continue;
            }
            if new.iter().any(|o| o.implies(&dep) == Some(true)) {
                continue;
            }
            // an implying dep later in the list is moved to the front
            // and this dep is dropped
            let mut found = false;
            for idx in 0..rest.len() {
                if rest[idx].implies(&dep) == Some(true) {
                    let odep = rest.remove(idx).unwrap();
                    rest.push_front(odep);
                    found = true;
                    break;
                }
            }
            if found {
                continue;
            }
            new.push(dep);
        }
        *list = new;
        Ok(())
    }

    /// OR::simplify_deps — a satisfied member clears everything;
    /// otherwise drop members implied by kept or later members.
    fn simplify_or(&mut self, facts: &Facts, prog: &str, err: &mut dyn Write) -> Result<(), Die> {
        let Some(list) = self.children_mut() else {
            return Ok(());
        };
        let mut new: Vec<Dep> = Vec::new();
        let mut rest: std::collections::VecDeque<Dep> = std::mem::take(list).into_iter().collect();
        while let Some(dep) = rest.pop_front() {
            if dep.get_evaluation(facts, prog, err)? == Some(true) {
                rest.clear();
                new.clear();
                break;
            }
            if new
                .iter()
                .chain(rest.iter())
                .any(|o| o.implies(&dep) == Some(true))
            {
                continue;
            }
            new.push(dep);
        }
        *list = new;
        Ok(())
    }

    /// Union::simplify_deps — merge members pairwise via merge_union
    /// (no evaluation — pure union construction).
    fn simplify_union(&mut self) {
        let Some(list) = self.children_mut() else {
            return;
        };
        let mut new: Vec<Dep> = Vec::new();
        'outer: for odep in std::mem::take(list) {
            for dep in &mut new {
                if dep.merge_union(&odep) {
                    continue 'outer;
                }
            }
            new.push(odep);
        }
        *list = new;
    }

    /// `implies($o)` dispatch.
    fn implies(&self, o: &Dep) -> Tri {
        match self {
            Dep::Simple(s) => s.implies(o),
            Dep::And(v) => {
                // any member implying (or disproving) $o decides
                for dep in v.iter().filter(|d| !d.is_empty()) {
                    match dep.implies(o) {
                        Some(true) => return Some(true),
                        Some(false) => return Some(false),
                        None => {}
                    }
                }
                // o-And subset check
                if let Dep::And(ov) = o {
                    let mut subset = true;
                    'outer: for odep in ov.iter().filter(|d| !d.is_empty()) {
                        let mut found = false;
                        for dep in v.iter().filter(|d| !d.is_empty()) {
                            if dep.implies(odep) == Some(true) {
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            subset = false;
                            break 'outer;
                        }
                    }
                    if subset {
                        return Some(true);
                    }
                }
                None
            }
            Dep::Or(v) => {
                // single-member AND unwraps to its member
                let mut target: &Dep = o;
                if let Dep::And(ov) = o {
                    let deps: Vec<&Dep> = ov.iter().filter(|d| !d.is_empty()).collect();
                    if deps.len() == 1 {
                        target = deps[0];
                    }
                }
                if let Dep::Or(ov) = target {
                    let mut subset = true;
                    'outer: for dep in v.iter().filter(|d| !d.is_empty()) {
                        let mut found = false;
                        for odep in ov.iter().filter(|d| !d.is_empty()) {
                            if dep.implies(odep) == Some(true) {
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            subset = false;
                            break 'outer;
                        }
                    }
                    if subset {
                        return Some(true);
                    }
                }
                None
            }
            Dep::Union(_) => None,
        }
    }

    /// `merge_union` dispatch — only Simple supports it upstream.
    fn merge_union(&mut self, o: &Dep) -> bool {
        match self {
            Dep::Simple(s) => s.merge_union(o),
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// deps_eval_implication — 5x5 relation matrix (Dpkg::Deps)
// ---------------------------------------------------------------------------

/// `deps_eval_implication($rel_p, $v_p, $rel_q, $v_q)` — tri-state.
fn deps_eval_implication(
    rel_p: &str,
    v_p: Option<&DpkgVersion>,
    rel_q: &str,
    v_q: Option<&DpkgVersion>,
) -> Tri {
    let (Some(vp), Some(vq)) = (v_p, v_q) else {
        return None;
    };
    if !vp.is_valid() || !vq.is_valid() {
        return None;
    }
    let cmp = version_compare_parts(vp, vq);
    let le = cmp <= 0;
    let lt = cmp < 0;
    let ge = cmp >= 0;
    let gt = cmp > 0;
    let eq = cmp == 0;

    if rel_q == REL_EQ {
        if rel_p == REL_LT {
            return if le { Some(false) } else { None };
        } else if rel_p == REL_LE {
            return if lt { Some(false) } else { None };
        } else if rel_p == REL_GT {
            return if ge { Some(false) } else { None };
        } else if rel_p == REL_GE {
            return if gt { Some(false) } else { None };
        } else if rel_p == REL_EQ {
            return Some(eq);
        }
    }
    if rel_q == REL_LE {
        if rel_p == REL_GT {
            return if ge { Some(false) } else { None };
        } else if rel_p == REL_GE {
            return if gt { Some(false) } else { None };
        } else if rel_p == REL_EQ {
            return Some(le);
        } else {
            // <<, <=
            return if le { Some(true) } else { None };
        }
    }
    if rel_q == REL_LT {
        if rel_p == REL_GT || rel_p == REL_GE {
            // upstream quirk: ($v_p >= $v_p) is always true → 0
            return Some(false);
        } else if rel_p == REL_LT {
            return if le { Some(true) } else { None };
        } else if rel_p == REL_EQ {
            return Some(lt);
        } else {
            // <<, <=
            return if lt { Some(true) } else { None };
        }
    }
    if rel_q == REL_GE {
        if rel_p == REL_LT {
            return if le { Some(false) } else { None };
        } else if rel_p == REL_LE {
            return if lt { Some(false) } else { None };
        } else if rel_p == REL_EQ {
            return Some(ge);
        } else {
            // >>, >=
            return if ge { Some(true) } else { None };
        }
    }
    if rel_q == REL_GT {
        if rel_p == REL_LT || rel_p == REL_LE {
            return if le { Some(false) } else { None };
        } else if rel_p == REL_GT {
            return if ge { Some(true) } else { None };
        } else if rel_p == REL_EQ {
            return Some(gt);
        } else {
            // >>, >=
            return if gt { Some(true) } else { None };
        }
    }
    None
}

// ---------------------------------------------------------------------------
// deps_parse — line → dependency tree
// ---------------------------------------------------------------------------

/// Options for [`deps_parse`], mirroring `Dpkg::Deps::deps_parse`'s
/// `%options`. `use_arch`/`use_profiles`/`tests_dep` default to perl's
/// values at the call sites that set them explicitly.
pub struct DepsOpts<'a> {
    pub union: bool,
    pub r#virtual: bool,
    pub build_dep: bool,
    /// option values as passed (pre-default); resolved internally when
    /// reduce_arch is set
    pub host_arch: Option<String>,
    pub build_arch: Option<String>,
    pub reduce_arch: bool,
    pub reduce_profiles: bool,
    pub build_profiles: &'a [String],
    /// `$options{use_arch}` — keep `[arch]` restrictions (default 1).
    pub use_arch: bool,
    /// `$options{use_profiles}` — keep `<profile>` restrictions.
    pub use_profiles: bool,
    /// `$options{tests_dep}` — tests dependency; forces `build_dep`
    /// and allows `@`-prefixed package names.
    pub tests_dep: bool,
}

/// `deps_parse($dep_line, %options)` — Ok(None) models undef (a warning
/// was already emitted).
/// `deps_parse($dep_line, %options)` — Ok(None) models undef (a warning
/// was already emitted).
pub fn deps_parse(
    dep_line: &str,
    o: &DepsOpts,
    prog: &str,
    err: &mut dyn Write,
) -> Result<Option<Dep>, Die> {
    // $dep_line =~ s/\s*[\r\n]\s*/ /g — each \r\n run collapses to one
    // space, absorbing surrounding whitespace.
    let chars: Vec<char> = dep_line.chars().collect();
    let mut merged = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\r' || chars[i] == '\n' {
            while merged.ends_with(is_pspace) {
                merged.pop();
            }
            merged.push(' ');
            i += 1;
            while i < chars.len() && is_pspace(chars[i]) {
                i += 1;
            }
        } else {
            merged.push(chars[i]);
            i += 1;
        }
    }
    let dep_line = ptrim(&merged).to_string();

    // host/build arch defaults applied before %deps_options is built
    let host_arch = if o.reduce_arch {
        Some(
            o.host_arch
                .clone()
                .unwrap_or_else(sigmaos_dpkg_architecture::get_host_arch),
        )
    } else {
        o.host_arch.clone()
    };
    let build_arch = if o.reduce_arch {
        Some(
            o.build_arch
                .clone()
                .unwrap_or_else(sigmaos_dpkg_architecture::get_build_arch),
        )
    } else {
        o.build_arch.clone()
    };

    // $options{tests_dep} implicitly (and forcibly) enables build_dep.
    let build_dep = o.build_dep || o.tests_dep;
    let mut dep_list: Vec<Dep> = Vec::new();
    for dep_and in split_dep_list(&dep_line, b',') {
        let mut or_list: Vec<Dep> = Vec::new();
        for dep_or in split_dep_list(&dep_and, b'|') {
            let mut s = Simple::blank(host_arch.clone(), build_arch.clone());
            if !s.parse_string(&dep_or, build_dep, o.tests_dep, prog, err)? {
                warn(err, prog, &format!("can't parse dependency {dep_or}"));
                return Ok(None);
            }
            if o.r#virtual && s.relation.is_some() && s.relation != Some(REL_EQ) {
                warn(
                    err,
                    prog,
                    &format!(
                        "virtual dependency contains invalid relation: {}",
                        s.output()
                    ),
                );
                return Ok(None);
            }
            // $dep_simple->{arches} = undef unless $options{use_arch};
            // $dep_simple->{restrictions} = undef unless
            // $options{use_profiles}.
            if !o.use_arch {
                s.arches = None;
            }
            if !o.use_profiles {
                s.restrictions = None;
            }
            // use_arch=1 → arches are never blanket-undef'd here
            if o.reduce_arch {
                let ha = host_arch.clone().unwrap_or_default();
                s.reduce_arch(&ha);
                if !s.arch_is_concerned(&ha) {
                    continue;
                }
            }
            if o.reduce_profiles {
                s.reduce_profiles(o.build_profiles);
                if !s.profile_is_concerned(o.build_profiles) {
                    continue;
                }
            }
            or_list.push(Dep::Simple(Box::new(s)));
        }
        if or_list.is_empty() {
            continue;
        }
        if or_list.len() == 1 {
            dep_list.push(or_list.pop().unwrap());
        } else {
            dep_list.push(Dep::Or(or_list));
        }
    }

    let mut container = if o.union {
        Dep::Union(Vec::new())
    } else {
        Dep::And(Vec::new())
    };
    for dep in dep_list {
        if o.union && !matches!(dep, Dep::Simple(_)) {
            warn(
                err,
                prog,
                "an union dependency can only contain simple dependencies",
            );
            return Ok(None);
        }
        container.children_mut().unwrap().push(dep);
    }
    Ok(Some(container))
}

// ---------------------------------------------------------------------------
// Dpkg::Deps::deps_iterate / deps_compare / Multiple::sort
// ---------------------------------------------------------------------------

/// `deps_iterate($deps, $callback)` — depth-first visit of every
/// `Dpkg::Deps::Simple` leaf; stops early when the callback returns
/// a falsy value. Returns perl's truth value.
pub fn deps_iterate<'a>(dep: &'a Dep, cb: &mut dyn FnMut(&'a Simple) -> bool) -> bool {
    match dep {
        Dep::Simple(s) => cb(s),
        _ => {
            let children = dep.get_deps();
            // children: Vec<&'a Dep> — recurse over the dep list itself
            let mut ok = true;
            for c in &children {
                if !deps_iterate(c, cb) {
                    ok = false;
                    break;
                }
            }
            ok
        }
    }
}

/// `%relation_ordering` from Dpkg::Deps.
fn relation_ordering(rel: Option<&'static str>) -> i64 {
    match rel {
        None => 0,
        Some(REL_GE) => 1,
        Some(REL_GT) => 2,
        Some(REL_EQ) => 3,
        Some(REL_LT) => 4,
        Some(REL_LE) => 5,
        _ => 0,
    }
}

/// `deps_compare($a, $b)` — perl comparison; negative/zero/positive.
pub fn deps_compare(a: &Dep, b: &Dep) -> i32 {
    let mut as_: Vec<&Simple> = Vec::new();
    let mut bs: Vec<&Simple> = Vec::new();
    deps_iterate(a, &mut |s| {
        as_.push(s);
        true
    });
    deps_iterate(b, &mut |s| {
        bs.push(s);
        true
    });
    let mut i = 0usize;
    loop {
        let a = as_.get(i).copied();
        let b = bs.get(i).copied();
        i += 1;
        let aundef = a.is_none_or(|s| s.is_empty());
        let bundef = b.is_none_or(|s| s.is_empty());
        if aundef && bundef {
            return 0;
        }
        if aundef {
            return -1;
        }
        if bundef {
            return 1;
        }
        let (a, b) = (a.unwrap(), b.unwrap());
        let res = (a.package.clone().unwrap_or_default())
            .cmp(&b.package.clone().unwrap_or_default())
            .then(relation_ordering(a.relation()).cmp(&relation_ordering(b.relation())))
            .then(a.version_string().cmp(&b.version_string()));
        let r = match res {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        };
        if r != 0 {
            return r;
        }
    }
}

impl Dep {
    /// `Multiple::sort()` — sorts the internal dependency list with
    /// `deps_compare`; a no-op for Simple.
    pub fn sort(&mut self) {
        if let Some(children) = self.children_mut() {
            children.sort_by(|a, b| deps_compare(a, b).cmp(&0));
        }
    }
}

// ---------------------------------------------------------------------------
// Dpkg::Deps::KnownFacts + parse_status
// ---------------------------------------------------------------------------

/// One installed-package instance from the status file.
struct InstalledPkg {
    version: Option<String>,
    architecture: Option<String>,
    multiarch: String, // 'no' when Multi-Arch absent
}

/// One Provides entry.
struct Provided {
    relation: Option<&'static str>,
    version: Option<DpkgVersion>,
    #[allow(dead_code)]
    provider: String,
}

/// `Dpkg::Deps::KnownFacts` — installed package + virtual package DB.
#[derive(Default)]
pub struct Facts {
    /// package name → instances in status-file order
    pkg: BTreeMap<String, Vec<InstalledPkg>>,
    /// virtual name → providers
    virtualpkg: BTreeMap<String, Vec<Provided>>,
}

impl Facts {
    /// `add_installed_package`.
    fn add_installed_package(
        &mut self,
        package: Option<String>,
        version: Option<String>,
        arch: Option<String>,
        multiarch: Option<String>,
    ) {
        let key = package.clone().unwrap_or_default();
        self.pkg.entry(key).or_default().push(InstalledPkg {
            version,
            architecture: arch,
            multiarch: multiarch.unwrap_or_else(|| "no".to_string()),
        });
    }

    /// `add_provided_package`.
    fn add_provided_package(
        &mut self,
        pkg: Option<String>,
        relation: Option<&'static str>,
        version: Option<DpkgVersion>,
        provider: String,
    ) {
        let key = pkg.unwrap_or_default();
        self.virtualpkg.entry(key).or_default().push(Provided {
            relation,
            version,
            provider,
        });
    }

    /// `_find_package($dep, \$lackinfos)`.
    fn find_package<'a>(&'a self, dep: &Simple, lackinfos: &mut bool) -> Option<&'a InstalledPkg> {
        let pkg = dep.package.as_ref()?;
        let instances = self.pkg.get(pkg)?;
        let host = dep
            .host_arch
            .clone()
            .unwrap_or_else(sigmaos_dpkg_architecture::get_host_arch);
        let build = dep
            .build_arch
            .clone()
            .unwrap_or_else(sigmaos_dpkg_architecture::get_build_arch);
        for p in instances {
            let Some(a) = p.architecture.as_ref() else {
                *lackinfos = true;
                continue;
            };
            match dep.archqual.as_deref() {
                None => {
                    if p.multiarch == "foreign" || a == &host || a == "all" {
                        return Some(p);
                    }
                }
                Some("any") => {
                    if p.multiarch == "allowed" {
                        return Some(p);
                    }
                }
                Some("native") => {
                    if p.multiarch == "foreign" {
                        return None;
                    }
                    if a == &build || a == "all" {
                        return Some(p);
                    }
                }
                Some(q) => {
                    if a == q {
                        return Some(p);
                    }
                }
            }
        }
        None
    }

    /// `_find_virtual_packages($pkg)`.
    fn find_virtual_packages(&self, pkg: &str) -> &[Provided] {
        self.virtualpkg.get(pkg).map(Vec::as_slice).unwrap_or(&[])
    }

    /// `evaluate_simple_dep($dep)` — tri-state; may die on invalid
    /// installed versions (error()).
    fn evaluate_simple_dep(
        &self,
        dep: &Simple,
        prog: &str,
        err: &mut dyn Write,
    ) -> Result<Tri, Die> {
        let mut lackinfos = false;
        if let Some(p) = self.find_package(dep, &mut lackinfos) {
            if let Some(rel) = dep.relation {
                match &p.version {
                    Some(pv) => {
                        // `return 1 if version_compare_relation(...)` —
                        // a false result falls through to virtuals
                        if version_compare_relation(
                            prog,
                            err,
                            pv,
                            rel,
                            dep.version.as_ref().unwrap(),
                        )? {
                            return Ok(Some(true));
                        }
                    }
                    None => lackinfos = true,
                }
            } else {
                return Ok(Some(true));
            }
        }
        for v in self.find_virtual_packages(dep.package.as_deref().unwrap_or("")) {
            // only '=' relations (or none) count for virtual packages
            if let Some(vrel) = v.relation {
                if vrel != REL_EQ {
                    continue;
                }
            }
            if let Some(drel) = dep.relation {
                let Some(vv) = &v.version else {
                    continue;
                };
                if version_compare_relation(
                    prog,
                    err,
                    &vv.as_string(),
                    drel,
                    dep.version.as_ref().unwrap(),
                )? {
                    return Ok(Some(true));
                }
            } else {
                return Ok(Some(true));
            }
        }
        Ok(if lackinfos { None } else { Some(false) })
    }
}

/// `parse_status($status)` — read $admindir/status, register installed
/// packages and Provides entries.
fn parse_status(path: &str, facts: &mut Facts, prog: &str, err: &mut dyn Write) -> Result<(), Die> {
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            return Err(fatal_error(
                err,
                prog,
                &format!("cannot open {path}: {}", errno_text(&e)),
            ));
        }
    };

    // paragraph mode ($/ = ''): records separated by blank lines —
    // a line that is empty or entirely perl-\s ends a record.
    let mut records: Vec<Vec<&str>> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        if line.chars().all(is_pspace) {
            if !cur.is_empty() {
                records.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(line);
        }
    }
    if !cur.is_empty() {
        records.push(cur);
    }

    for rec in &records {
        // /^Status: .*ok installed$/m — per-line equivalent
        let status_ok = rec
            .iter()
            .any(|l| l.starts_with("Status: ") && l.ends_with("ok installed"));
        if !status_ok {
            continue;
        }
        let mut package: Option<String> = None;
        let mut version: Option<String> = None;
        let mut arch: Option<String> = None;
        let mut multiarch: Option<String> = None;
        let mut provides: Option<String> = None;
        for l in rec {
            let grab = |name: &str| -> Option<String> {
                l.strip_prefix(&format!("{name}: ")).map(str::to_string)
            };
            if package.is_none() {
                package = grab("Package");
            }
            if version.is_none() {
                version = grab("Version");
            }
            if arch.is_none() {
                arch = grab("Architecture");
            }
            if multiarch.is_none() {
                multiarch = grab("Multi-Arch");
            }
            if provides.is_none() {
                provides = grab("Provides");
            }
        }
        facts.add_installed_package(package.clone(), version, arch, multiarch);
        if let Some(prov) = provides {
            // deps_parse($provides, reduce_arch=>1, virtual=>1, union=>1)
            let o = DepsOpts {
                union: true,
                r#virtual: true,
                build_dep: false,
                host_arch: None,
                build_arch: None,
                reduce_arch: true,
                reduce_profiles: false,
                build_profiles: &[],
                use_arch: true,
                use_profiles: true,
                tests_dep: false,
            };
            if let Some(dep) = deps_parse(&prov, &o, prog, err)? {
                for child in dep.get_deps() {
                    if let Dep::Simple(s) = child {
                        facts.add_provided_package(
                            s.package.clone(),
                            s.relation,
                            s.version.clone(),
                            package.clone().unwrap_or_default(),
                        );
                    }
                }
            }
        }
    }
    // close($status_fh) success leaves $! clear
    LAST_ERRNO.store(0, Ordering::Relaxed);
    Ok(())
}
// ---------------------------------------------------------------------------
// deps_concat / build_depends / build_conflicts (script subs)
// ---------------------------------------------------------------------------

/// `deps_concat(@dep_list)` — join ', ' of defined values.
fn deps_concat(list: &[Option<String>]) -> String {
    list.iter()
        .filter_map(|x| x.clone())
        .collect::<Vec<_>>()
        .join(", ")
}

/// perl truthiness for a string: false for undef, "", "0".
fn perl_truthy(s: Option<&str>) -> bool {
    s.is_some_and(|v| !v.is_empty() && v != "0")
}

/// `build_depends($dep_list, $facts)` — simplify then return unmet deps.
fn build_depends(
    dep: &mut Dep,
    facts: &Facts,
    prog: &str,
    err: &mut dyn Write,
) -> Result<Vec<Dep>, Die> {
    dep.simplify_deps(facts, prog, err)?;
    if dep.is_empty() {
        Ok(Vec::new())
    } else {
        Ok(dep.get_deps().into_iter().cloned().collect())
    }
}

/// `build_conflicts($dep_list, $facts)` — deps evaluating true.
fn build_conflicts(
    dep: &Dep,
    facts: &Facts,
    prog: &str,
    err: &mut dyn Write,
) -> Result<Vec<Dep>, Die> {
    let mut conflicts = Vec::new();
    for d in dep.get_deps() {
        if d.get_evaluation(facts, prog, err)? == Some(true) {
            conflicts.push(d.clone());
        }
    }
    Ok(conflicts)
}

// ---------------------------------------------------------------------------
// Getopt::Long — posix_default bundling_values no_ignorecase
// ---------------------------------------------------------------------------

struct Cli {
    ignore_bd_arch: bool,
    ignore_bd_indep: bool,
    ignore_bd_builtin: bool,
    bd_value: Option<String>,
    bc_value: Option<String>,
    bp_value: Option<String>,
    host_arch: String,
    admindir: String,
    operands: Vec<String>,
}

enum GetoptOut {
    Cli(Cli),
    /// help/version (0) or usage error (2) — already printed
    Done(i32),
}

const USAGE: &str = "Usage: %s [<option>…] [<control-file>]\n\nOptions:\n  -A             ignore Build-Depends-Arch and Build-Conflicts-Arch.\n  -B             ignore Build-Depends-Indep and Build-Conflicts-Indep.\n  -I             ignore built-in build dependencies and conflicts.\n  -d build-deps  use given string as build dependencies instead of\n                 retrieving them from control file\n  -c build-conf  use given string for build conflicts instead of\n                 retrieving them from control file\n  -a arch        assume given host architecture\n  -P profiles    assume given build profiles (comma-separated list)\n  --admindir=<directory>\n                 change the administrative directory.\n  -?, --help     show this help message.\n      --version  show the version.\n\n<control-file> is the control file to process (default: debian/control).\n";

/// `usage()` — printf to stdout.
fn print_usage(out: &mut dyn Write, prog: &str) {
    let _ = write!(out, "{}", USAGE.replace("%s", prog));
}

/// `version()` — "Debian %s version %s.\n" with PROGNAME/PROGVERSION.
fn print_version(out: &mut dyn Write, prog: &str) {
    let _ = writeln!(out, "Debian {prog} version 1.22.6.");
}

fn getopt(args: &[String], prog: &str, out: &mut dyn Write, err: &mut dyn Write) -> GetoptOut {
    let mut cli = Cli {
        ignore_bd_arch: false,
        ignore_bd_indep: false,
        ignore_bd_builtin: false,
        bd_value: None,
        bc_value: None,
        bp_value: None,
        host_arch: sigmaos_dpkg_architecture::get_host_arch(),
        admindir: "/var/lib/dpkg".to_string(),
        operands: Vec::new(),
    };
    let mut i = 0usize;
    macro_rules! usageerr {
        ($($t:tt)*) => {{
            report_error(err, prog, &format!($($t)*));
            let _ = writeln!(err, "\n\nUse --help for program usage information.");
            return GetoptOut::Done(2);
        }};
    }
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            i += 1;
            cli.operands.extend_from_slice(&args[i..]);
            break;
        }
        if a.len() > 2 && a.starts_with("--") {
            let body = &a[2..];
            let (name, attached) = match body.find('=') {
                Some(p) => (&body[..p], Some(&body[p + 1..])),
                None => (body, None),
            };
            // single-char names resolve to the short option
            if name.chars().count() == 1 {
                let nc = name.chars().next().unwrap();
                match nc {
                    'A' | 'B' | 'I' => {
                        if attached.is_some() {
                            usageerr!("Option {} does not take an argument", nc);
                        }
                        match nc {
                            'A' => cli.ignore_bd_arch = true,
                            'B' => cli.ignore_bd_indep = true,
                            _ => cli.ignore_bd_builtin = true,
                        }
                    }
                    '?' => {
                        if attached.is_some() {
                            usageerr!("Option ? does not take an argument");
                        }
                        print_usage(out, prog);
                        return GetoptOut::Done(0);
                    }
                    'd' | 'c' | 'a' | 'P' => {
                        let val = match attached {
                            Some("") => usageerr!("Option {} requires an argument", nc),
                            Some(v) => v.to_string(),
                            None => {
                                i += 1;
                                match args.get(i) {
                                    Some(v) => v.clone(),
                                    None => usageerr!("Option {} requires an argument", nc),
                                }
                            }
                        };
                        match nc {
                            'd' => cli.bd_value = Some(val),
                            'c' => cli.bc_value = Some(val),
                            'a' => cli.host_arch = val,
                            _ => cli.bp_value = Some(val),
                        }
                    }
                    _ => usageerr!("Unknown option: {}", nc),
                }
            } else {
                match name {
                    "help" => {
                        if attached.is_some() {
                            usageerr!("Option help does not take an argument");
                        }
                        print_usage(out, prog);
                        return GetoptOut::Done(0);
                    }
                    "version" => {
                        if attached.is_some() {
                            usageerr!("Option version does not take an argument");
                        }
                        print_version(out, prog);
                        return GetoptOut::Done(0);
                    }
                    "admindir" => {
                        let val = match attached {
                            Some("") => usageerr!("Option admindir requires an argument"),
                            Some(v) => v.to_string(),
                            None => {
                                i += 1;
                                match args.get(i) {
                                    Some(v) => v.clone(),
                                    None => usageerr!("Option admindir requires an argument"),
                                }
                            }
                        };
                        cli.admindir = val;
                    }
                    _ => usageerr!("Unknown option: {}", name),
                }
            }
        } else if a.len() > 1 && a.starts_with('-') {
            let nc = a[1..].chars().next().unwrap();
            let rest = &a[2..];
            match nc {
                'A' | 'B' | 'I' => {
                    if !rest.is_empty() {
                        usageerr!("Option {} does not take an argument", nc);
                    }
                    match nc {
                        'A' => cli.ignore_bd_arch = true,
                        'B' => cli.ignore_bd_indep = true,
                        _ => cli.ignore_bd_builtin = true,
                    }
                }
                '?' => {
                    if !rest.is_empty() {
                        usageerr!("Option ? does not take an argument");
                    }
                    print_usage(out, prog);
                    return GetoptOut::Done(0);
                }
                'd' | 'c' | 'a' | 'P' => {
                    let val = if !rest.is_empty() {
                        rest.to_string()
                    } else {
                        i += 1;
                        match args.get(i) {
                            Some(v) => v.clone(),
                            None => usageerr!("Option {} requires an argument", nc),
                        }
                    };
                    match nc {
                        'd' => cli.bd_value = Some(val),
                        'c' => cli.bc_value = Some(val),
                        'a' => cli.host_arch = val,
                        _ => cli.bp_value = Some(val),
                    }
                }
                _ => usageerr!("Unknown option: {}", nc),
            }
        } else {
            // posix_default: first non-option stops option processing
            cli.operands.extend_from_slice(&args[i..]);
            break;
        }
        i += 1;
    }
    GetoptOut::Cli(cli)
}

// ---------------------------------------------------------------------------
// run() — the script body
// ---------------------------------------------------------------------------

fn run(args: &[String], prog: &str, out: &mut dyn Write, err: &mut dyn Write) -> Result<i32, Die> {
    let cli = match getopt(args, prog, out, err) {
        GetoptOut::Done(rc) => return Ok(rc),
        GetoptOut::Cli(c) => c,
    };
    // perl $0 — raw argv[0] (used in croak locations)
    let argv0 = std::env::args().next().unwrap_or_else(|| prog.to_string());

    let mut ps = ProfileState::new();
    if let Some(bp) = &cli.bp_value {
        ps.set_build_profiles(split_comma(bp));
    }
    let build_profiles = ps.get_build_profiles();

    let controlfile = cli
        .operands
        .first()
        .map(String::as_str)
        .unwrap_or("debian/control");

    // Dpkg::Control::Info::new: `load()` only runs `if $opts{filename}` —
    // perl-falsy names ("" or "0") skip loading entirely, leaving
    // get_source() undef.
    let perl_falsy_name = controlfile.is_empty() || controlfile == "0";
    let (text, desc, pending) = if perl_falsy_name {
        (String::new(), String::new(), None)
    } else {
        match load_control(controlfile) {
            Ok(t) => t,
            Err(m) => return Err(fatal_error(err, prog, &m)),
        }
    };
    let source = if perl_falsy_name {
        None
    } else {
        parse_info(&text, &desc, prog, err)?
    };
    if let Some(p) = &pending {
        check_decomp_pending(p, prog, err)?;
    }
    let empty = Stanza::default();
    let fields = source.as_ref().unwrap_or(&empty);

    let mut facts = Facts::default();
    parse_status(&format!("{}/status", cli.admindir), &mut facts, prog, err)?;

    let (bd_value, bc_value): (Option<String>, Option<String>) =
        if cli.bd_value.is_some() || cli.bc_value.is_some() {
            (cli.bd_value.clone(), cli.bc_value.clone())
        } else {
            let mut bd: Vec<Option<String>> = Vec::new();
            if !cli.ignore_bd_builtin {
                bd.extend(ps.vendor.0.iter().map(|s| Some(s.clone())));
            }
            bd.push(fields.get("Build-Depends").map(str::to_string));
            if !cli.ignore_bd_arch {
                bd.push(fields.get("Build-Depends-Arch").map(str::to_string));
            }
            if !cli.ignore_bd_indep {
                bd.push(fields.get("Build-Depends-Indep").map(str::to_string));
            }
            let mut bc: Vec<Option<String>> = Vec::new();
            if !cli.ignore_bd_builtin {
                bc.extend(ps.vendor.1.iter().map(|s| Some(s.clone())));
            }
            bc.push(fields.get("Build-Conflicts").map(str::to_string));
            if !cli.ignore_bd_arch {
                bc.push(fields.get("Build-Conflicts-Arch").map(str::to_string));
            }
            if !cli.ignore_bd_indep {
                bc.push(fields.get("Build-Conflicts-Indep").map(str::to_string));
            }
            (Some(deps_concat(&bd)), Some(deps_concat(&bc)))
        };

    let mut unmet: Vec<Dep> = Vec::new();
    let mut conflicts: Vec<Dep> = Vec::new();

    if perl_truthy(bd_value.as_deref()) {
        // deps_parse croaks on invalid host_arch (script line 122)
        if !arch_is_valid_tuple(&cli.host_arch) {
            let _ = writeln!(
                err,
                "invalid host_arch {} at {} line 122.",
                cli.host_arch, argv0
            );
            return Ok(die_status());
        }
        let o = DepsOpts {
            union: false,
            r#virtual: false,
            build_dep: true,
            host_arch: Some(cli.host_arch.clone()),
            build_arch: None,
            reduce_arch: true,
            reduce_profiles: true,
            build_profiles: &build_profiles,
            use_arch: true,
            use_profiles: true,
            tests_dep: false,
        };
        let Some(mut dep) = deps_parse(bd_value.as_deref().unwrap(), &o, prog, err)? else {
            return Err(fatal_error(
                err,
                prog,
                "cannot parse Build-Depends/Build-Depends-Arch/Build-Depends-Indep field",
            ));
        };
        unmet = build_depends(&mut dep, &facts, prog, err)?;
    }
    if perl_truthy(bc_value.as_deref()) {
        // deps_parse croaks on invalid host_arch (script line 131)
        if !arch_is_valid_tuple(&cli.host_arch) {
            let _ = writeln!(
                err,
                "invalid host_arch {} at {} line 131.",
                cli.host_arch, argv0
            );
            return Ok(die_status());
        }
        let o = DepsOpts {
            union: true,
            r#virtual: false,
            build_dep: true,
            host_arch: Some(cli.host_arch.clone()),
            build_arch: None,
            reduce_arch: true,
            reduce_profiles: true,
            build_profiles: &build_profiles,
            use_arch: true,
            use_profiles: true,
            tests_dep: false,
        };
        let Some(dep) = deps_parse(bc_value.as_deref().unwrap(), &o, prog, err)? else {
            return Err(fatal_error(
                err,
                prog,
                "cannot parse Build-Conflicts/Build-Conflicts-Arch/Build-Conflicts-Indep field",
            ));
        };
        conflicts = build_conflicts(&dep, &facts, prog, err)?;
    }

    if !unmet.is_empty() {
        err_msg(
            err,
            prog,
            &format!(
                "Unmet build dependencies: {}",
                unmet
                    .iter()
                    .map(|d| d.output())
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        );
    }
    if !conflicts.is_empty() {
        err_msg(
            err,
            prog,
            &format!(
                "Build conflicts: {}",
                conflicts
                    .iter()
                    .map(|d| d.output())
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        );
    }
    Ok(if !unmet.is_empty() || !conflicts.is_empty() {
        1
    } else {
        0
    })
}

/// CLI entry point — mirrors `execute` in sibling dpkg ports.
pub fn execute(args: &[String], prog: &str, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match run(args, prog, out, err) {
        Ok(rc) => rc,
        Err(Die) => die_status(),
    }
}
