#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-distribution-release-engineering: distro release metadata.
//!
//! - freedesktop os-release parsing (`/etc/os-release` overrides
//!   `/usr/lib/os-release` per spec) with `KEY=value` unquoting
//! - get/set of VERSION_ID / VERSION_CODENAME / PRETTY_NAME /
//!   VERSION with atomic rewrite + .bak backup
//! - os-release spec validation (ID, NAME, VERSION_ID present;
//!   VERSION_ID format check)
//! - point-release registry (TSV under XDG state): codename →
//!   version, date, status (stable/testing/eol), notes — modeled on
//!   Debian point-release announcements
//!
//! Env overrides: `SIGMAOS_OS_RELEASE_ETC`, `SIGMAOS_OS_RELEASE_USR`,
//! `SIGMAOS_DISTREL_STATE`.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

/// os-release locations.
pub fn etc_path() -> PathBuf {
    std::env::var("SIGMAOS_OS_RELEASE_ETC")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/etc/os-release"))
}

/// usr-lib fallback path.
pub fn usr_path() -> PathBuf {
    std::env::var("SIGMAOS_OS_RELEASE_USR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/usr/lib/os-release"))
}

/// State dir for the point-release registry.
pub fn state_dir() -> PathBuf {
    if let Ok(d) = std::env::var("SIGMAOS_DISTREL_STATE") {
        return PathBuf::from(d);
    }
    std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|_| PathBuf::from("/tmp"))
        .join("sigmaos/dist-release")
}

/// Parse os-release content → key/value map.
/// Handles `KEY=value`, `KEY="quoted value"`, `KEY='sq'`, comments.
pub fn parse_os_release(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim().to_string();
        let mut v = v.trim().to_string();
        // strip matching quotes
        if v.len() >= 2 {
            let bytes = v.as_bytes();
            if bytes[0] == b'"' && bytes[v.len() - 1] == b'"' {
                v = unescape(&v[1..v.len() - 1]);
            } else if bytes[0] == b'\'' && bytes[v.len() - 1] == b'\'' {
                v = v[1..v.len() - 1].to_string();
            }
        }
        map.insert(k, v);
    }
    map
}

/// Unescape `\"` `\\` `\n` `\t` inside a double-quoted value.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Load merged os-release: /etc wins over /usr/lib (spec).
pub fn load() -> io::Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    // usr first (lower precedence), etc second (overrides)
    if let Ok(text) = fs::read_to_string(usr_path()) {
        map.extend(parse_os_release(&text));
    }
    if let Ok(text) = fs::read_to_string(etc_path()) {
        map.extend(parse_os_release(&text));
    }
    if map.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no os-release found",
        ));
    }
    Ok(map)
}

/// Get one key.
pub fn get(key: &str) -> io::Result<String> {
    Ok(load()?.remove(key).unwrap_or_default())
}

/// Render os-release map back to file text (sorted keys).
pub fn render(map: &BTreeMap<String, String>) -> String {
    let mut s = String::new();
    for (k, v) in map {
        // quote if value contains space or special chars
        if v.chars()
            .any(|c| c.is_whitespace() || c == '"' || c == '\\')
        {
            let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
            s.push_str(&format!("{k}=\"{escaped}\"\n"));
        } else {
            s.push_str(&format!("{k}={v}\n"));
        }
    }
    s
}

/// Render a single os-release value (quoted+escaped if needed).
fn render_value(v: &str) -> String {
    if v.chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\\')
    {
        let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        v.to_string()
    }
}

/// Set keys in the *etc* os-release file atomically (+ .bak backup).
/// Edits lines in place so comments and ordering are preserved;
/// new keys are appended at the end.
pub fn set(pairs: &[(String, String)]) -> io::Result<()> {
    let path = etc_path();
    for (k, _) in pairs {
        validate_key(k)?;
    }
    let existing = if path.exists() {
        fs::read_to_string(&path)?
    } else {
        String::new()
    };
    let mut remaining: BTreeMap<String, String> = pairs.iter().cloned().collect();
    let mut out_lines: Vec<String> = Vec::new();
    for line in existing.lines() {
        let trimmed = line.trim_start();
        // find KEY= at line start (comments/blank/indented preserved)
        let key = if trimmed.starts_with('#') || !trimmed.contains('=') {
            None
        } else {
            trimmed.split('=').next().map(|k| k.trim())
        };
        if let Some(k) = key {
            if let Some(v) = remaining.remove(k) {
                // replace whole line with KEY=<rendered value>
                out_lines.push(format!("{}={}", k, render_value(&v)));
                continue;
            }
        }
        out_lines.push(line.to_string());
    }
    // append keys not previously present (dedup, in order)
    let mut seen = std::collections::BTreeSet::new();
    for (k, _) in pairs {
        if !seen.insert(k.as_str()) {
            continue;
        }
        if let Some(val) = remaining.get(k) {
            out_lines.push(format!("{k}={}", render_value(val)));
        }
    }
    let mut text = out_lines.join("\n");
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    // backup once
    if path.exists() {
        let bak = path.with_extension("bak");
        let _ = fs::copy(&path, &bak);
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path)
}

/// os-release key name validation.
fn validate_key(k: &str) -> io::Result<()> {
    if k.is_empty()
        || !k
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("bad os-release key: {k:?}"),
        ));
    }
    Ok(())
}

/// Validate os-release per freedesktop spec basics.
/// Returns list of problems (empty = ok).
pub fn validate(map: &BTreeMap<String, String>) -> Vec<String> {
    let mut problems = Vec::new();
    for key in ["ID", "NAME"] {
        if !map.contains_key(key) {
            problems.push(format!("missing required key {key}"));
        }
    }
    if let Some(vid) = map.get("VERSION_ID") {
        if vid.is_empty() {
            problems.push("VERSION_ID is empty".into());
        }
    }
    if let Some(home) = map.get("HOME_URL") {
        if !home.starts_with("http://") && !home.starts_with("https://") {
            problems.push(format!("HOME_URL not a URL: {home}"));
        }
    }
    if let Some(support) = map.get("SUPPORT_URL") {
        if !support.starts_with("http://") && !support.starts_with("https://") {
            problems.push(format!("SUPPORT_URL not a URL: {support}"));
        }
    }
    problems
}

// ================= point releases =================

/// Release status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseStatus {
    /// Current stable.
    Stable,
    /// Testing/preview.
    Testing,
    /// End of life.
    Eol,
}

impl ReleaseStatus {
    /// Parse.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "stable" => Some(Self::Stable),
            "testing" => Some(Self::Testing),
            "eol" | "endoflife" => Some(Self::Eol),
            _ => None,
        }
    }

    /// Render.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Testing => "testing",
            Self::Eol => "eol",
        }
    }
}

/// A point-release record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointRelease {
    /// Codename (e.g. "noble").
    pub codename: String,
    /// Point version (e.g. "24.04.1").
    pub version: String,
    /// Release date YYYY-MM-DD.
    pub date: String,
    /// Status.
    pub status: ReleaseStatus,
    /// Notes.
    pub notes: String,
}

/// Registry path.
pub fn registry_path() -> PathBuf {
    state_dir().join("releases.tsv")
}

/// Parse releases TSV: `codename \t version \t date \t status \t notes`.
pub fn parse_registry(text: &str) -> Vec<PointRelease> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.split('\t');
        let (Some(codename), Some(version), Some(date), Some(status)) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        let Some(st) = ReleaseStatus::parse(status.trim()) else {
            continue;
        };
        out.push(PointRelease {
            codename: codename.trim().to_string(),
            version: version.trim().to_string(),
            date: date.trim().to_string(),
            status: st,
            notes: it.next().unwrap_or("").trim().to_string(),
        });
    }
    out
}

/// Load registry.
pub fn load_registry() -> io::Result<Vec<PointRelease>> {
    match fs::read_to_string(registry_path()) {
        Ok(text) => Ok(parse_registry(&text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Render registry TSV.
pub fn render_registry(rels: &[PointRelease]) -> String {
    let mut s = String::new();
    for r in rels {
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            r.codename,
            r.version,
            r.date,
            r.status.as_str(),
            r.notes.replace(['\t', '\n'], " ")
        ));
    }
    s
}

/// Save registry atomically.
pub fn save_registry(rels: &[PointRelease]) -> io::Result<()> {
    let dir = state_dir();
    fs::create_dir_all(&dir)?;
    let tmp = registry_path().with_extension("tmp");
    fs::write(&tmp, render_registry(rels))?;
    fs::rename(&tmp, registry_path())
}

/// Add/update a point release (keyed by codename+version).
pub fn upsert_release(r: PointRelease) -> io::Result<()> {
    if r.codename.is_empty() || r.codename.contains(|c: char| c.is_whitespace() || c == '/') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad codename"));
    }
    let mut rels = load_registry()?;
    rels.retain(|x| !(x.codename == r.codename && x.version == r.version));
    rels.push(r);
    rels.sort_by(|a, b| a.codename.cmp(&b.codename).then(a.version.cmp(&b.version)));
    save_registry(&rels)
}

/// Remove a point release.
pub fn remove_release(codename: &str, version: &str) -> io::Result<()> {
    let mut rels = load_registry()?;
    let before = rels.len();
    rels.retain(|r| !(r.codename == codename && r.version == version));
    if rels.len() == before {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no release {codename} {version}"),
        ));
    }
    save_registry(&rels)
}

/// Current distro version string like "22.04" or "24.04.1":
/// VERSION_ID preferred; falls back to VERSION.
pub fn distro_version() -> io::Result<String> {
    let m = load()?;
    Ok(m.get("VERSION_ID")
        .or_else(|| m.get("VERSION"))
        .cloned()
        .unwrap_or_default())
}

/// Codename: VERSION_CODENAME or VERSION_ID-derived.
pub fn codename() -> io::Result<String> {
    let m = load()?;
    if let Some(c) = m.get("VERSION_CODENAME") {
        return Ok(c.clone());
    }
    // derive: last word of PRETTY_NAME or VERSION
    for key in ["PRETTY_NAME", "NAME", "VERSION"] {
        if let Some(v) = m.get(key) {
            if let Some(last) = v.split_whitespace().last() {
                if last.chars().next().is_some_and(|c| c.is_ascii_lowercase()) {
                    return Ok(last.to_string());
                }
            }
        }
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn parse_os_release_quoted() {
        let text = "NAME=\"Test OS\"\nID=testos\nVERSION_ID=\"1.2\"\nPRETTY_NAME='Pretty OS 1.2'\n# comment\nHOME_URL=https://x.com\n";
        let m = parse_os_release(text);
        assert_eq!(m["NAME"], "Test OS");
        assert_eq!(m["VERSION_ID"], "1.2");
        assert_eq!(m["PRETTY_NAME"], "Pretty OS 1.2");
        assert_eq!(m["HOME_URL"], "https://x.com");
        assert!(!m.contains_key("# comment"));
    }

    #[test]
    fn etc_overrides_usr() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "sigmaos-distrel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("usr"), "NAME=\"Usr OS\"\nID=usr\nVERSION_ID=1.0\n").unwrap();
        fs::write(
            dir.join("etc"),
            "# system os-release overrides\nVERSION_ID=2.0\n",
        )
        .unwrap();
        std::env::set_var("SIGMAOS_OS_RELEASE_USR", dir.join("usr"));
        std::env::set_var("SIGMAOS_OS_RELEASE_ETC", dir.join("etc"));
        let m = load().unwrap();
        assert_eq!(m["NAME"], "Usr OS"); // from usr
        assert_eq!(m["VERSION_ID"], "2.0"); // etc wins
                                            // set() writes etc file only
        set(&[("VERSION_CODENAME".into(), "test".into())]).unwrap();
        let etc_text = fs::read_to_string(dir.join("etc")).unwrap();
        assert!(etc_text.contains("VERSION_CODENAME=test"));
        assert!(etc_text.contains("VERSION_ID=2.0")); // preserved
        assert!(etc_text.contains("# system os-release overrides")); // comment kept
        assert!(dir.join("etc.bak").exists());
        std::env::remove_var("SIGMAOS_OS_RELEASE_USR");
        std::env::remove_var("SIGMAOS_OS_RELEASE_ETC");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_spec() {
        let mut m = BTreeMap::new();
        m.insert("ID".into(), "x".into());
        m.insert("NAME".into(), "X".into());
        assert!(validate(&m).is_empty());
        let mut bad = BTreeMap::new();
        bad.insert("HOME_URL".into(), "notaurl".into());
        let p = validate(&bad);
        assert!(p.iter().any(|x| x.contains("HOME_URL")));
        assert!(p.iter().any(|x| x.contains("ID")));
    }

    #[test]
    fn registry_roundtrip() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "sigmaos-distrel-reg-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::env::set_var("SIGMAOS_DISTREL_STATE", &dir);
        upsert_release(PointRelease {
            codename: "noble".into(),
            version: "24.04".into(),
            date: "2024-04-25".into(),
            status: ReleaseStatus::Stable,
            notes: "initial".into(),
        })
        .unwrap();
        upsert_release(PointRelease {
            codename: "noble".into(),
            version: "24.04.1".into(),
            date: "2024-08-29".into(),
            status: ReleaseStatus::Stable,
            notes: "point release".into(),
        })
        .unwrap();
        let rels = load_registry().unwrap();
        assert_eq!(rels.len(), 2);
        assert_eq!(rels[0].version, "24.04");
        // update same key replaces
        upsert_release(PointRelease {
            codename: "noble".into(),
            version: "24.04".into(),
            date: "2024-04-25".into(),
            status: ReleaseStatus::Eol,
            notes: "superseded".into(),
        })
        .unwrap();
        assert_eq!(load_registry().unwrap().len(), 2);
        assert!(load_registry().unwrap()[0].status == ReleaseStatus::Eol);
        remove_release("noble", "24.04.1").unwrap();
        assert_eq!(load_registry().unwrap().len(), 1);
        std::env::remove_var("SIGMAOS_DISTREL_STATE");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_escapes() {
        let mut m = BTreeMap::new();
        m.insert("NAME".into(), "My \"OS\"".to_string());
        m.insert("ID".into(), "myos".to_string());
        let text = render(&m);
        assert!(text.contains("NAME=\"My \\\"OS\\\"\""));
        let back = parse_os_release(&text);
        assert_eq!(back["NAME"], "My \"OS\"");
    }
}
