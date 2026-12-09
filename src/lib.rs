#![forbid(unsafe_code)]
//! SigmaOS-dpkg-checkbuilddeps: `dpkg-checkbuilddeps`-compatible
//! Build-Depends satisfiability checker.
//!
//! Parses debian/control Build-Depends* fields (deb822, `|` alternatives,
//! `(rel ver)` version relations, `[arch]` qualifiers, `<profile>`
//! restrictions), queries installed packages, and reports unsatisfied
//! dependencies using the Debian version-comparison algorithm.

use std::cmp::Ordering;
use std::collections::BTreeMap;

// ---------- Debian version ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebianVersion {
    pub epoch: u64,
    pub upstream: String,
    pub revision: Option<String>,
}

impl DebianVersion {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.is_empty() {
            return Err("empty version".into());
        }
        let (epoch, rest) = match s.split_once(':') {
            Some((e, r)) => {
                let ep: u64 = e.parse().map_err(|_| format!("bad epoch in '{}'", s))?;
                (ep, r)
            }
            None => (0, s),
        };
        // Split at LAST '-' for revision.
        let (upstream, revision) = match rest.rsplit_once('-') {
            Some((u, r)) => (u.to_string(), Some(r.to_string())),
            None => (rest.to_string(), None),
        };
        if upstream.is_empty() {
            return Err(format!("empty upstream in '{}'", s));
        }
        Ok(Self {
            epoch,
            upstream,
            revision,
        })
    }
}

/// Debian policy §5.6.12 comparison: `~` sorts before everything incl.
/// end-of-string; digits compare numerically and before non-digits;
/// non-digit runs compare bytewise.
fn verrevcmp(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let (mut i, mut j) = (0usize, 0usize);
    loop {
        // skip leading non-digit? Debian compares char-by-char with rules.
        if i >= ab.len() && j >= bb.len() {
            return Ordering::Equal;
        }
        // '~' handling
        let ca = if i < ab.len() { ab[i] } else { 0 };
        let cb = if j < bb.len() { bb[j] } else { 0 };
        if ca == b'~' || cb == b'~' {
            if ca != cb {
                return if ca == b'~' {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
            i += 1;
            j += 1;
            continue;
        }
        let a_digit = ca.is_ascii_digit();
        let b_digit = cb.is_ascii_digit();
        if a_digit && b_digit {
            // numeric run compare (strip leading zeros)
            let mut ai = i;
            let mut bj = j;
            while ai < ab.len() && ab[ai] == b'0' {
                ai += 1;
            }
            while bj < bb.len() && bb[bj] == b'0' {
                bj += 1;
            }
            let astart = ai;
            while ai < ab.len() && ab[ai].is_ascii_digit() {
                ai += 1;
            }
            let bstart = bj;
            while bj < bb.len() && bb[bj].is_ascii_digit() {
                bj += 1;
            }
            let alen = ai - astart;
            let blen = bj - bstart;
            if alen != blen {
                return alen.cmp(&blen);
            }
            for k in 0..alen {
                if ab[astart + k] != bb[bstart + k] {
                    return ab[astart + k].cmp(&bb[bstart + k]);
                }
            }
            // equal numeric value; continue from end of digit runs
            i = ai;
            j = bj;
            continue;
        }
        if a_digit != b_digit {
            // digits sort before non-digits
            return if a_digit {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        if ca == 0 || cb == 0 {
            // one string exhausted
            return ca.cmp(&cb);
        }
        if ca != cb {
            // dpkg verrevcmp order(): letters sort before other
            // non-digit chars ('+' is 43+256 > 'z'), end-of-string is 0.
            return char_order(ca).cmp(&char_order(cb));
        }
        i += 1;
        j += 1;
    }
}

/// dpkg `order()`: NUL→0, alpha→ASCII, other→ASCII+256.
/// '~' and digits never reach this (handled earlier in the loop).
fn char_order(c: u8) -> i64 {
    if c == 0 {
        0
    } else if c.is_ascii_alphabetic() {
        c as i64
    } else {
        c as i64 + 256
    }
}

impl Ord for DebianVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.epoch
            .cmp(&other.epoch)
            .then_with(|| verrevcmp(&self.upstream, &other.upstream))
            .then_with(|| match (&self.revision, &other.revision) {
                (None, None) => Ordering::Equal,
                // no revision sorts before any revision
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
                (Some(a), Some(b)) => verrevcmp(a, b),
            })
    }
}
impl PartialOrd for DebianVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// ---------- dependency parsing ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Lt,
    Le,
    Eq,
    Ne,
    Ge,
    Gt,
}

impl Relation {
    pub fn satisfied_by(self, cand: &DebianVersion, req: &DebianVersion) -> bool {
        match self {
            Self::Lt => cand < req,
            Self::Le => cand <= req,
            Self::Eq => cand == req,
            Self::Ne => cand != req,
            Self::Ge => cand >= req,
            Self::Gt => cand > req,
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "<<" => Self::Lt,
            "<=" => Self::Le,
            "=" => Self::Eq,
            "!=" | "<>" => Self::Ne,
            ">=" => Self::Ge,
            ">>" => Self::Gt,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Alternative {
    pub package: String,
    pub relation: Option<Relation>,
    pub version: Option<DebianVersion>,
    /// Architecture restriction list e.g. [amd64 linux-any]; empty = all.
    pub archs: Vec<String>,
    /// Build-profile restriction <...>; dep only needed when profile on.
    /// We treat unknown profiles as inactive → dep skipped.
    pub profile: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Dependency {
    /// `|`-separated alternatives; satisfied if any is.
    pub alternatives: Vec<Alternative>,
}

/// Parse one comma-separated dependency entry (may contain `|`).
pub fn parse_dependency(entry: &str) -> Result<Dependency, String> {
    let mut alts = Vec::new();
    for part in entry.split('|') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        alts.push(parse_alternative(part)?);
    }
    if alts.is_empty() {
        return Err(format!("empty dependency '{}'", entry));
    }
    Ok(Dependency { alternatives: alts })
}

fn parse_alternative(s: &str) -> Result<Alternative, String> {
    // Strip arch qualifier [...] and profile <...> — they may appear in
    // either order after the version relation.
    let mut rest = s.trim().to_string();
    let mut archs = Vec::new();
    let mut profile = None;
    // Extract [ ... ]
    if let Some(start) = rest.find('[') {
        if let Some(end) = rest[start..].find(']') {
            let inner = &rest[start + 1..start + end];
            archs = inner.split_whitespace().map(str::to_string).collect();
            rest = format!("{}{}", &rest[..start], &rest[start + end + 1..]);
        }
    }
    let mut r = rest.trim().to_string();
    if let Some(start) = r.find('<') {
        if let Some(end) = r[start..].find('>') {
            profile = Some(r[start + 1..start + end].trim().to_string());
            r = format!("{}{}", &r[..start], &r[start + end + 1..]);
        }
    }
    let r = r.trim();
    let mut toks = r.split_whitespace();
    let package = toks
        .next()
        .ok_or_else(|| format!("empty alternative '{}'", s))?
        .trim_end_matches(':')
        .to_string();
    // version relation: (op ver) possibly parenthesized
    let mut relation = None;
    let mut version = None;
    let rest_toks: Vec<&str> = toks.collect();
    if !rest_toks.is_empty() {
        // rejoin and strip parens
        let rel_str = rest_toks.join(" ");
        let rel_str = rel_str.trim_start_matches('(').trim_end_matches(')');
        let mut parts = rel_str.splitn(2, ' ');
        let op = parts.next().unwrap_or("");
        let ver = parts.next().unwrap_or("").trim();
        relation = Some(Relation::parse(op).ok_or_else(|| format!("bad relation '{}'", op))?);
        if ver.is_empty() {
            return Err(format!("missing version in '{}'", s));
        }
        version = Some(DebianVersion::parse(ver)?);
    }
    Ok(Alternative {
        package,
        relation,
        version,
        archs,
        profile,
    })
}

// ---------- deb822 control ----------

fn parse_stanza_fields(text: &str) -> Vec<(String, String)> {
    let stanza = text.split("\n\n").next().unwrap_or(text);
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut last: Option<usize> = None;
    for line in stanza.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(i) = last {
                fields[i].1.push(' ');
                fields[i].1.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            fields.push((k.trim().to_string(), v.trim().to_string()));
            last = Some(fields.len() - 1);
        }
    }
    fields
}

/// Extract Build-Depends* field values from debian/control source stanza.
pub fn build_depends_fields(control_text: &str) -> Vec<(String, String)> {
    parse_stanza_fields(control_text)
        .into_iter()
        .filter(|(k, _)| k.starts_with("Build-Depends"))
        .collect()
}

// ---------- arch matching ----------

/// Does `[arch-list]` include `arch`? Supports `any`, `all`, `linux-any`,
/// negation `!foo`, and comma/space lists.
pub fn arch_matches(list: &[String], arch: &str) -> bool {
    if list.is_empty() {
        return true;
    }
    // Debian arch wildcard families
    let families: &[(&str, &[&str])] = &[
        ("linux-any", &["linux-any"]),
        ("any", &["any"]),
        ("all", &["all"]),
    ];
    let _ = families;
    let mut positive = false;
    let mut negated = false;
    for item in list {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        if let Some(neg) = item.strip_prefix('!') {
            if arch_eq(neg, arch) {
                negated = true;
            }
        } else if arch_eq(item, arch) {
            positive = true;
        }
    }
    positive && !negated || (positive && list.iter().all(|i| i.starts_with('!')))
}

fn arch_eq(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    // linux-any matches any linux arch; treat any arch containing known
    // linux names as linux — conservative: match common set.
    if a == "linux-any" {
        return matches!(
            b,
            "amd64"
                | "i386"
                | "arm64"
                | "armhf"
                | "ppc64el"
                | "s390x"
                | "riscv64"
                | "loong64"
                | "armel"
                | "mips64el"
                | "alpha"
                | "hppa"
                | "m68k"
                | "sh4"
                | "sparc64"
        );
    }
    if a == "any" {
        return true;
    }
    false
}

// ---------- satisfiability ----------

/// Minimal installed-package view: name → (status, version, provides).
pub type InstalledDb = BTreeMap<String, (String, String, Vec<String>)>;

pub fn dep_satisfied(dep: &Dependency, db: &InstalledDb, arch: &str) -> Option<bool> {
    // Returns Some(true/false) if decidable, None if all alts skipped.
    let mut any_candidate = false;
    let mut any_satisfied = false;
    for alt in &dep.alternatives {
        // profile restriction: unknown profile → not required
        if alt.profile.is_some() {
            continue;
        }
        if !arch_matches(&alt.archs, arch) {
            continue;
        }
        any_candidate = true;
        if alternative_satisfied(alt, db) {
            any_satisfied = true;
            break;
        }
    }
    if !any_candidate {
        None
    } else {
        Some(any_satisfied)
    }
}

fn alternative_satisfied(alt: &Alternative, db: &InstalledDb) -> bool {
    // Pass 1: exact package name.
    if let Some((status, ver, _)) = db.get(&alt.package) {
        if status == "installed" && version_ok(ver, alt) {
            return true;
        }
    }
    // Pass 2: virtual Provides ("name" or "name=version").
    for (status, ver, provides) in db.values() {
        if status != "installed" {
            continue;
        }
        for p in provides {
            let (pname, pver) = match p.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (p.as_str(), None),
            };
            if pname != alt.package {
                continue;
            }
            // Provide with explicit version must itself satisfy relation.
            if let Some(pv) = pver {
                if let (Ok(iv), Ok(pvv)) = (DebianVersion::parse(ver), DebianVersion::parse(pv)) {
                    let _ = iv;
                    if let (Some(rel), Some(req)) = (&alt.relation, &alt.version) {
                        if !rel.satisfied_by(&pvv, req) {
                            continue;
                        }
                    }
                }
            }
            if version_ok(ver, alt) {
                return true;
            }
        }
    }
    false
}

fn version_ok(installed_ver: &str, alt: &Alternative) -> bool {
    match (&alt.relation, &alt.version) {
        (None, _) => true, // any version
        (Some(_), None) => true,
        (Some(rel), Some(req)) => match DebianVersion::parse(installed_ver) {
            Ok(iv) => rel.satisfied_by(&iv, req),
            Err(_) => false,
        },
    }
}

/// Evaluate all Build-Depends fields; returns unsatisfied dependency
/// descriptions (empty = all satisfied).
pub fn check(control_text: &str, db: &InstalledDb, arch: &str) -> Vec<String> {
    let mut missing = Vec::new();
    for (_field, value) in build_depends_fields(control_text) {
        // value may span continuation already joined with ' '
        for entry in split_dep_list(&value) {
            match parse_dependency(&entry) {
                Ok(dep) => match dep_satisfied(&dep, db, arch) {
                    Some(true) | None => {}
                    Some(false) => missing.push(entry),
                },
                Err(e) => missing.push(format!("<unparseable: {}>", e)),
            }
        }
    }
    missing
}

/// Split a dependency field on commas NOT inside parens/brackets.
fn split_dep_list(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrange_versions_act_cmp_assert_debian_rules() {
        let v = |s: &str| DebianVersion::parse(s).unwrap();
        assert!(v("1.0") < v("1.0-1")); // revision sorts after no-revision
        assert!(v("1.0~beta1") < v("1.0")); // ~ sorts before everything
        assert!(v("1:1.0") > v("2.0")); // epoch wins
        assert!(v("1.0-1") < v("1.0-2"));
        assert!(v("2:1.0-1") > v("1:9.9-9"));
        assert_eq!(v("1.0-1"), v("1.0-1"));
        // dpkg order(): letters sort before punctuation ('+' > 'z')
        assert!(v("1.0b") < v("1.0+a"));
        assert!(v("1.0+dfsg") > v("1.0a"));
    }

    #[test]
    fn arrange_dep_act_parse_assert_alternatives() {
        let d = parse_dependency("libc6 (>= 2.34) | libfakec6").unwrap();
        assert_eq!(d.alternatives.len(), 2);
        let q = parse_dependency("cmake [amd64] <nocheck>").unwrap();
        assert_eq!(q.alternatives[0].archs, vec!["amd64".to_string()]);
        assert_eq!(q.alternatives[0].profile.as_deref(), Some("nocheck"));
        let d2 = parse_dependency("a | b (<< 2.0)").unwrap();
        assert_eq!(d2.alternatives.len(), 2);
        assert_eq!(d2.alternatives[1].relation, Some(Relation::Lt));
    }

    #[test]
    fn arrange_check_act_eval_assert_missing() {
        let mut db = InstalledDb::new();
        db.insert(
            "libc6".into(),
            ("installed".into(), "2.36-9".into(), vec![]),
        );
        db.insert(
            "cmake".into(),
            ("installed".into(), "3.25.2".into(), vec![]),
        );
        let control = "Source: x\nBuild-Depends: libc6 (>= 2.34), cmake, missing-pkg (>= 1.0) | other-missing\n\nPackage: x\nArchitecture: all\nDescription: x\n y\n";
        let missing = check(control, &db, "amd64");
        assert_eq!(missing.len(), 1);
        assert!(missing[0].contains("missing-pkg"));
        // alternative satisfied → not missing
        let control2 = "Source: x\nBuild-Depends: missing-pkg | libc6\n\nPackage: x\nArchitecture: all\nDescription: x\n y\n";
        assert!(check(control2, &db, "amd64").is_empty());
        // version too old → missing
        let control3 = "Source: x\nBuild-Depends: cmake (>= 9.9)\n\nPackage: x\nArchitecture: all\nDescription: x\n y\n";
        assert_eq!(check(control3, &db, "amd64").len(), 1);
    }

    #[test]
    fn arrange_arch_act_match_assert_rules() {
        let l = vec!["amd64".to_string()];
        assert!(arch_matches(&l, "amd64"));
        assert!(!arch_matches(&l, "arm64"));
        let neg = vec!["!amd64".to_string(), "linux-any".to_string()];
        assert!(arch_matches(&neg, "arm64"));
        assert!(!arch_matches(&neg, "amd64"));
    }
}
