//! Parsing of saved Cargo build-script output.
//!
//! Cargo passes a build script's stdout through a tiny instruction language.
//! Only two instructions describe the cache contract:
//!
//! ```text
//! cargo::rerun-if-changed=PATH
//! cargo::rerun-if-env-changed=NAME
//! ```
//!
//! plus the legacy single-colon spelling `cargo:rerun-if-changed=..`.
//! Everything else (`cargo::rustc-link-lib`, `cargo::metadata`, plain
//! `println!` noise) is irrelevant here and is only counted.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Rule {
    Path { value: String, legacy: bool },
    Env { value: String, legacy: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Malformed {
    pub line: u64,
    pub detail: String,
    /// The offending text, truncated and with control bytes escaped.
    pub excerpt: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ParsedOutput {
    pub rules: Vec<Rule>,
    pub malformed: Vec<Malformed>,
    /// Number of non-directive `cargo::` lines (link flags, metadata, ...).
    pub other_directives: u64,
    /// Number of lines that were not cargo directives at all.
    pub plain_lines: u64,
    pub bytes: u64,
    pub digest: String,
}

/// Locate the saved build-script output inside a Cargo build-script directory.
///
/// Cargo has used two layouts:
///
///   * `build/<pkg>-<hash>/output`             (long-standing)
///   * `build/<pkg>/<hash>/run/stdout`         (current)
///
/// Both are the exact bytes the build script wrote to stdout.
pub fn locate_output(build_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let legacy = build_dir.join("output");
    if legacy.is_file() {
        return Some(legacy);
    }
    let modern = build_dir.join("run").join("stdout");
    if modern.is_file() {
        return Some(modern);
    }
    None
}

/// Strip one trailing `\r` so CRLF build scripts parse identically.
fn trim_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

fn excerpt(line: &str) -> String {
    let mut s: String = line
        .chars()
        .take(120)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if line.chars().count() > 120 {
        s.push('…');
    }
    s
}

pub fn parse(bytes: &[u8]) -> ParsedOutput {
    let text = String::from_utf8_lossy(bytes);
    let mut out = ParsedOutput {
        rules: Vec::new(),
        malformed: Vec::new(),
        other_directives: 0,
        plain_lines: 0,
        bytes: bytes.len() as u64,
        digest: crate::util::sha256_hex(bytes),
    };

    for (idx, raw) in text.split('\n').enumerate() {
        let line = trim_cr(raw);
        let (rest, legacy) = if let Some(rest) = line.strip_prefix("cargo::") {
            (rest, false)
        } else if let Some(rest) = line.strip_prefix("cargo:") {
            (rest, true)
        } else {
            if !line.trim().is_empty() {
                out.plain_lines += 1;
            }
            continue;
        };

        let (key, value) = match rest.split_once('=') {
            Some(kv) => kv,
            None => {
                // `cargo::KEY` without a value is legal for a few keys but
                // never for rerun-*, so only flag the ones we understand.
                if rest.trim_start().starts_with("rerun-if") {
                    out.malformed.push(Malformed {
                        line: idx as u64 + 1,
                        detail: "rerun directive is missing '=VALUE'".to_string(),
                        excerpt: excerpt(line),
                    });
                } else {
                    out.other_directives += 1;
                }
                continue;
            }
        };

        match key.trim_end() {
            "rerun-if-changed" => {
                if value.trim().is_empty() {
                    out.malformed.push(Malformed {
                        line: idx as u64 + 1,
                        detail: "rerun-if-changed has an empty path".to_string(),
                        excerpt: excerpt(line),
                    });
                } else if value.contains('\0') {
                    out.malformed.push(Malformed {
                        line: idx as u64 + 1,
                        detail: "rerun-if-changed path contains a NUL byte".to_string(),
                        excerpt: excerpt(line),
                    });
                } else {
                    out.rules.push(Rule::Path {
                        value: value.to_string(),
                        legacy,
                    });
                }
            }
            "rerun-if-env-changed" => {
                if value.trim().is_empty() {
                    out.malformed.push(Malformed {
                        line: idx as u64 + 1,
                        detail: "rerun-if-env-changed has an empty name".to_string(),
                        excerpt: excerpt(line),
                    });
                } else {
                    out.rules.push(Rule::Env {
                        value: value.to_string(),
                        legacy,
                    });
                }
            }
            _ => out.other_directives += 1,
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_spellings() {
        let p = parse(b"cargo::rerun-if-changed=a.txt\ncargo:rerun-if-env-changed=CC\n");
        assert_eq!(p.rules.len(), 2);
        assert_eq!(
            p.rules[0],
            Rule::Path {
                value: "a.txt".into(),
                legacy: false
            }
        );
        assert_eq!(
            p.rules[1],
            Rule::Env {
                value: "CC".into(),
                legacy: true
            }
        );
        assert!(p.malformed.is_empty());
    }

    #[test]
    fn ignores_unrelated_directives_and_noise() {
        let p = parse(b"cargo::rustc-link-lib=z\nhello\n\ncargo::metadata=x=y\n");
        assert!(p.rules.is_empty());
        assert_eq!(p.other_directives, 2);
        assert_eq!(p.plain_lines, 1);
    }

    #[test]
    fn flags_empty_and_valueless() {
        let p = parse(b"cargo::rerun-if-changed=\ncargo::rerun-if-changed\n");
        assert_eq!(p.malformed.len(), 2);
        assert!(p.rules.is_empty());
    }

    #[test]
    fn handles_crlf_and_nul() {
        let p = parse(b"cargo::rerun-if-changed=a\r\ncargo::rerun-if-changed=b\0c\r\n");
        assert_eq!(p.rules.len(), 1);
        assert_eq!(p.malformed.len(), 1);
    }

    #[test]
    fn digest_is_content_addressed() {
        let a = parse(b"cargo::rerun-if-changed=x\n");
        let b = parse(b"cargo::rerun-if-changed=y\n");
        assert_ne!(a.digest, b.digest);
        assert_eq!(a.digest, parse(b"cargo::rerun-if-changed=x\n").digest);
    }
}
