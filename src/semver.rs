use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PreReleaseKind {
    Dev,
    Alpha,
    Beta,
    Rc,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PreRelease {
    pub kind: PreReleaseKind,
    pub num: u32,
}

impl Ord for PreRelease {
    fn cmp(&self, other: &Self) -> Ordering {
        self.kind
            .cmp(&other.kind)
            .then_with(|| self.num.cmp(&other.num))
    }
}

impl PartialOrd for PreRelease {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for PreRelease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            PreReleaseKind::Dev => write!(
                f,
                "dev{}",
                if self.num > 0 {
                    self.num.to_string()
                } else {
                    String::new()
                }
            ),
            PreReleaseKind::Alpha => write!(f, "alpha{}", self.num),
            PreReleaseKind::Beta => write!(f, "beta{}", self.num),
            PreReleaseKind::Rc => write!(f, "RC{}", self.num),
        }
    }
}

pub type ParsedPartial = (u32, Option<u32>, Option<u32>, Option<PreRelease>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PhpVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub pre: Option<PreRelease>,
}

impl PhpVersion {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self {
            major,
            minor,
            patch,
            pre: None,
        }
    }

    pub fn is_prerelease(&self) -> bool {
        self.pre.is_some()
    }

    pub fn minor_series(&self) -> String {
        format!("{}.{}", self.major, self.minor)
    }

    pub fn parse_partial(input: &str) -> Result<ParsedPartial, VersionError> {
        let s = input.trim();
        let s = s
            .strip_prefix('v')
            .or_else(|| s.strip_prefix('V'))
            .unwrap_or(s);
        let s = s.strip_prefix("php-").unwrap_or(s);
        if s.is_empty() {
            return Err(VersionError::InvalidVersion(input.to_owned()));
        }

        // Split off pre-release suffix (e.g., 8.4.0RC1, 8.4.0-alpha2, 8.4.0beta3, 8.4.0-dev)
        let (core, pre) = split_prerelease(s)?;
        let parts: Vec<&str> = core.split('.').collect();
        if parts.is_empty() || parts.len() > 4 {
            return Err(VersionError::InvalidVersion(input.to_owned()));
        }

        let major = parse_u32_part(parts[0], input)?;
        let minor = if parts.len() >= 2 && !is_wildcard(parts[1]) {
            Some(parse_u32_part(parts[1], input)?)
        } else {
            None
        };
        let patch = if parts.len() >= 3 && !is_wildcard(parts[2]) {
            Some(parse_u32_part(parts[2], input)?)
        } else {
            None
        };
        if parts.len() == 4 && !is_wildcard(parts[3]) {
            let _ = parse_u32_part(parts[3], input)?;
        }

        Ok((major, minor, patch, pre))
    }
}

fn is_wildcard(s: &str) -> bool {
    matches!(s, "*" | "x" | "X")
}

fn parse_u32_part(part: &str, full: &str) -> Result<u32, VersionError> {
    part.parse::<u32>()
        .map_err(|_| VersionError::InvalidVersion(full.to_owned()))
}

fn split_prerelease(s: &str) -> Result<(&str, Option<PreRelease>), VersionError> {
    let lower = s.to_ascii_lowercase();
    for (marker, kind) in [
        ("alpha", PreReleaseKind::Alpha),
        ("beta", PreReleaseKind::Beta),
        ("rc", PreReleaseKind::Rc),
        ("dev", PreReleaseKind::Dev),
    ] {
        if let Some(pos) = lower.find(marker) {
            let core_raw = &s[..pos];
            let core = core_raw.trim_end_matches(['-', '_', '.']);
            let rest = s[pos + marker.len()..].trim_start_matches(['-', '_', '.']);
            let num = if rest.is_empty() {
                0
            } else {
                rest.parse::<u32>()
                    .map_err(|_| VersionError::InvalidVersion(s.to_owned()))?
            };
            return Ok((core, Some(PreRelease { kind, num })));
        }
    }
    // Strip trailing `.0` style build metadata? Keep clean 3-part core.
    Ok((s, None))
}

impl Ord for PhpVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater, // stable > prerelease
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for PhpVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for PhpVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(ref pre) = self.pre {
            write!(f, "{pre}")?;
        }
        Ok(())
    }
}

impl FromStr for PhpVersion {
    type Err = VersionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (major, minor, patch, pre) = Self::parse_partial(s)?;
        Ok(Self {
            major,
            minor: minor.unwrap_or(0),
            patch: patch.unwrap_or(0),
            pre,
        })
    }
}

impl Serialize for PhpVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for PhpVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        PhpVersion::from_str(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Error)]
pub enum VersionError {
    #[error("Invalid PHP version: {0}")]
    InvalidVersion(String),
    #[error("Invalid Composer version constraint: {0}")]
    InvalidConstraint(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Eq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Comparator {
    op: Op,
    version: PhpVersion,
}

impl Comparator {
    fn matches(&self, v: &PhpVersion) -> bool {
        match self.op {
            Op::Eq => v == &self.version,
            Op::NotEq => v != &self.version,
            Op::Lt => v < &self.version,
            Op::Le => v <= &self.version,
            Op::Gt => v > &self.version,
            Op::Ge => v >= &self.version,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AndGroup {
    comparators: Vec<Comparator>,
    allows_prerelease: bool,
}

impl AndGroup {
    fn matches(&self, v: &PhpVersion) -> bool {
        if v.is_prerelease() && !self.allows_prerelease {
            return false;
        }
        self.comparators.iter().all(|c| c.matches(v))
    }
}

/// A Composer version constraint (e.g. `^8.2`, `~8.1.0`, `>=8.1 <8.4`, `8.2.* || 8.3.*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constraint {
    raw: String,
    or_groups: Vec<AndGroup>,
}

impl Constraint {
    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn any() -> Self {
        Self {
            raw: "*".to_owned(),
            or_groups: vec![AndGroup {
                comparators: Vec::new(),
                allows_prerelease: false,
            }],
        }
    }

    pub fn parse(input: &str) -> Result<Self, VersionError> {
        let trimmed = input.trim();
        if trimmed.is_empty() || trimmed == "*" {
            return Ok(Self::any());
        }

        // Split OR clauses on `||` or single `|`
        let normalized = trimmed.replace("||", "|");
        let mut or_groups = Vec::new();

        for part in normalized.split('|') {
            let branch = part.trim();
            if branch.is_empty() {
                return Err(VersionError::InvalidConstraint(input.to_owned()));
            }
            let group = parse_and_group(branch)?;
            or_groups.push(group);
        }

        if or_groups.is_empty() {
            return Err(VersionError::InvalidConstraint(input.to_owned()));
        }

        Ok(Self {
            raw: trimmed.to_owned(),
            or_groups,
        })
    }

    pub fn matches(&self, v: &PhpVersion) -> bool {
        self.or_groups.iter().any(|g| g.matches(v))
    }
}

impl fmt::Display for Constraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

impl FromStr for Constraint {
    type Err = VersionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

/// An intersection (logical AND) of multiple constraints, preserving provenance for diagnostics.
#[derive(Debug, Clone, Default)]
pub struct ConstraintSet {
    constraints: Vec<(String, Constraint)>,
}

impl ConstraintSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, source: impl Into<String>, constraint: Constraint) {
        self.constraints.push((source.into(), constraint));
    }

    pub fn entries(&self) -> &[(String, Constraint)] {
        &self.constraints
    }

    pub fn is_empty(&self) -> bool {
        self.constraints.is_empty()
    }

    pub fn matches(&self, v: &PhpVersion) -> bool {
        self.constraints.iter().all(|(_, c)| c.matches(v))
    }
}

fn strip_alias(clause: &str) -> &str {
    if let Some(pos) = clause.to_ascii_lowercase().find(" as ") {
        clause[..pos].trim()
    } else {
        clause.trim()
    }
}

fn strip_stability(token: &str) -> (&str, Option<PreReleaseKind>) {
    if let Some(pos) = token.find('@') {
        let base = token[..pos].trim();
        let stab = token[pos + 1..].trim().to_ascii_lowercase();
        let pre_kind = match stab.as_str() {
            "dev" => Some(PreReleaseKind::Dev),
            "alpha" => Some(PreReleaseKind::Alpha),
            "beta" => Some(PreReleaseKind::Beta),
            "rc" => Some(PreReleaseKind::Rc),
            _ => None,
        };
        (base, pre_kind)
    } else {
        (token.trim(), None)
    }
}

fn parse_and_group(raw: &str) -> Result<AndGroup, VersionError> {
    let without_alias = strip_alias(raw);
    if without_alias.is_empty() || matches!(without_alias, "*" | "x" | "X") {
        return Ok(AndGroup {
            comparators: Vec::new(),
            allows_prerelease: false,
        });
    }

    // Handle hyphen range: `8.1 - 8.3` or `8.1.2 - 8.3.4`
    if let Some((left, right)) = split_hyphen_range(without_alias) {
        let mut comps = Vec::new();
        let (left_clean, left_stab_pre) = strip_stability(left);
        let (right_clean, right_stab_pre) = strip_stability(right);
        let (lmaj, lmin, lpat, lpre) = PhpVersion::parse_partial(left_clean)?;
        let (rmaj, rmin, rpat, rpre) = PhpVersion::parse_partial(right_clean)?;
        let allows_pre =
            lpre.is_some() || rpre.is_some() || left_stab_pre.is_some() || right_stab_pre.is_some();

        let low = PhpVersion {
            major: lmaj,
            minor: lmin.unwrap_or(0),
            patch: lpat.unwrap_or(0),
            pre: lpre.or_else(|| left_stab_pre.map(|kind| PreRelease { kind, num: 0 })),
        };
        comps.push(Comparator {
            op: Op::Ge,
            version: low,
        });

        match (rmin, rpat) {
            (None, _) => {
                comps.push(Comparator {
                    op: Op::Lt,
                    version: PhpVersion::new(rmaj + 1, 0, 0),
                });
            }
            (Some(rm), None) => {
                comps.push(Comparator {
                    op: Op::Lt,
                    version: PhpVersion::new(rmaj, rm + 1, 0),
                });
            }
            (Some(rm), Some(rp)) => {
                comps.push(Comparator {
                    op: Op::Le,
                    version: PhpVersion {
                        major: rmaj,
                        minor: rm,
                        patch: rp,
                        pre: rpre,
                    },
                });
            }
        }

        return Ok(AndGroup {
            comparators: comps,
            allows_prerelease: allows_pre,
        });
    }

    // Split on comma or whitespace while keeping operators attached to the following version token.
    // Strip `@stability` per token so `>=8.1@stable <8.4` does not truncate `<8.4`.
    let tokens = tokenize_and_clause(without_alias);
    let mut comparators = Vec::new();
    let mut allows_prerelease = false;

    for token in tokens {
        let (tok, stab_pre) = strip_stability(&token);
        allows_prerelease |= stab_pre.is_some();
        if tok.is_empty() || matches!(tok, "*" | "x" | "X") {
            continue;
        }
        let (mut token_comps, token_pre) = parse_single_constraint(tok)?;
        if let Some(kind) = stab_pre {
            for comp in &mut token_comps {
                if comp.op == Op::Ge && comp.version.pre.is_none() {
                    comp.version.pre = Some(PreRelease { kind, num: 0 });
                }
            }
        }
        allows_prerelease |= token_pre;
        comparators.extend(token_comps);
    }

    Ok(AndGroup {
        comparators,
        allows_prerelease,
    })
}

fn split_hyphen_range(s: &str) -> Option<(&str, &str)> {
    // Only match spaced ` - ` as in Composer syntax (so `8.4.0-RC1` is not treated as a range).
    let (left, right) = s.split_once(" - ")?;
    let left = left.trim();
    let right = right.trim();
    if left.is_empty() || right.is_empty() || right.contains(' ') {
        return None;
    }
    Some((left, right))
}

fn tokenize_and_clause(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for comma_part in s.split(',') {
        let mut iter = comma_part.split_whitespace().peekable();
        while let Some(part) = iter.next() {
            if matches!(
                part,
                ">=" | "<=" | ">" | "<" | "=" | "==" | "!=" | "<>" | "^" | "~"
            ) {
                if let Some(next) = iter.next() {
                    tokens.push(format!("{part}{next}"));
                } else {
                    tokens.push(part.to_owned());
                }
            } else {
                tokens.push(part.to_owned());
            }
        }
    }
    tokens
}

fn parse_single_constraint(tok: &str) -> Result<(Vec<Comparator>, bool), VersionError> {
    // Caret: ^8.2 -> >=8.2.0 <9.0.0; ^0.2 -> >=0.2.0 <0.3.0
    if let Some(rest) = tok.strip_prefix('^') {
        let (maj, min, pat, pre) = PhpVersion::parse_partial(rest)?;
        let low = PhpVersion {
            major: maj,
            minor: min.unwrap_or(0),
            patch: pat.unwrap_or(0),
            pre: pre.clone(),
        };
        let high = if maj > 0 {
            PhpVersion::new(maj + 1, 0, 0)
        } else if let Some(m) = min {
            if m > 0 {
                PhpVersion::new(0, m + 1, 0)
            } else {
                PhpVersion::new(0, 0, pat.unwrap_or(0) + 1)
            }
        } else {
            PhpVersion::new(1, 0, 0)
        };
        return Ok((
            vec![
                Comparator {
                    op: Op::Ge,
                    version: low,
                },
                Comparator {
                    op: Op::Lt,
                    version: high,
                },
            ],
            pre.is_some(),
        ));
    }

    // Tilde: Composer semantics:
    // ~8.2 -> >=8.2.0 <9.0.0
    // ~8.2.0 -> >=8.2.0 <8.3.0
    // ~8 -> >=8.0.0 <9.0.0
    if let Some(rest) = tok.strip_prefix('~') {
        let (maj, min, pat, pre) = PhpVersion::parse_partial(rest)?;
        let low = PhpVersion {
            major: maj,
            minor: min.unwrap_or(0),
            patch: pat.unwrap_or(0),
            pre: pre.clone(),
        };
        let high = match (min, pat) {
            (Some(m), Some(_)) => PhpVersion::new(maj, m + 1, 0),
            _ => PhpVersion::new(maj + 1, 0, 0),
        };
        return Ok((
            vec![
                Comparator {
                    op: Op::Ge,
                    version: low,
                },
                Comparator {
                    op: Op::Lt,
                    version: high,
                },
            ],
            pre.is_some(),
        ));
    }

    // Explicit comparison operators
    for (prefix, op) in [
        (">=", Op::Ge),
        ("<=", Op::Le),
        ("!=", Op::NotEq),
        ("<>", Op::NotEq),
        ("==", Op::Eq),
        (">", Op::Gt),
        ("<", Op::Lt),
        ("=", Op::Eq),
    ] {
        if let Some(rest) = tok.strip_prefix(prefix) {
            let rest = rest.trim();
            if matches!(op, Op::Eq) && contains_wildcard(rest) {
                return parse_wildcard_eq(rest);
            }
            let (maj, min, pat, pre) = PhpVersion::parse_partial(rest)?;
            let v = match op {
                Op::Le if pat.is_none() => {
                    let upper = match min {
                        None => PhpVersion::new(maj + 1, 0, 0),
                        Some(m) => PhpVersion::new(maj, m + 1, 0),
                    };
                    return Ok((
                        vec![Comparator {
                            op: Op::Lt,
                            version: upper,
                        }],
                        pre.is_some(),
                    ));
                }
                Op::Gt if pat.is_none() => {
                    let lower = match min {
                        None => PhpVersion::new(maj + 1, 0, 0),
                        Some(m) => PhpVersion::new(maj, m + 1, 0),
                    };
                    return Ok((
                        vec![Comparator {
                            op: Op::Ge,
                            version: lower,
                        }],
                        pre.is_some(),
                    ));
                }
                _ => PhpVersion {
                    major: maj,
                    minor: min.unwrap_or(0),
                    patch: pat.unwrap_or(0),
                    pre: pre.clone(),
                },
            };
            return Ok((vec![Comparator { op, version: v }], pre.is_some()));
        }
    }

    // Wildcard or bare version (`8.*`, `8.2.*`, `8.2`, `8.2.15`)
    parse_wildcard_eq(tok)
}

fn contains_wildcard(s: &str) -> bool {
    s.split('.').any(is_wildcard)
}

fn parse_wildcard_eq(tok: &str) -> Result<(Vec<Comparator>, bool), VersionError> {
    let cleaned = tok
        .strip_prefix('v')
        .or_else(|| tok.strip_prefix('V'))
        .unwrap_or(tok);
    let parts: Vec<&str> = cleaned.split('.').collect();

    if parts.len() == 1 && is_wildcard(parts[0]) {
        return Ok((Vec::new(), false));
    }

    // Check wildcard at minor or patch position
    if parts.len() >= 2 && is_wildcard(parts[1]) {
        let maj = parse_u32_part(parts[0], tok)?;
        return Ok((
            vec![
                Comparator {
                    op: Op::Ge,
                    version: PhpVersion::new(maj, 0, 0),
                },
                Comparator {
                    op: Op::Lt,
                    version: PhpVersion::new(maj + 1, 0, 0),
                },
            ],
            false,
        ));
    }

    if parts.len() >= 3 && is_wildcard(parts[2]) {
        let maj = parse_u32_part(parts[0], tok)?;
        let min = parse_u32_part(parts[1], tok)?;
        return Ok((
            vec![
                Comparator {
                    op: Op::Ge,
                    version: PhpVersion::new(maj, min, 0),
                },
                Comparator {
                    op: Op::Lt,
                    version: PhpVersion::new(maj, min + 1, 0),
                },
            ],
            false,
        ));
    }

    let (maj, min, pat, pre) = PhpVersion::parse_partial(tok)?;
    match (min, pat) {
        (None, _) => Ok((
            vec![
                Comparator {
                    op: Op::Ge,
                    version: PhpVersion::new(maj, 0, 0),
                },
                Comparator {
                    op: Op::Lt,
                    version: PhpVersion::new(maj + 1, 0, 0),
                },
            ],
            false,
        )),
        (Some(m), None) => Ok((
            vec![
                Comparator {
                    op: Op::Ge,
                    version: PhpVersion::new(maj, m, 0),
                },
                Comparator {
                    op: Op::Lt,
                    version: PhpVersion::new(maj, m + 1, 0),
                },
            ],
            false,
        )),
        (Some(m), Some(p)) => Ok((
            vec![Comparator {
                op: Op::Eq,
                version: PhpVersion {
                    major: maj,
                    minor: m,
                    patch: p,
                    pre: pre.clone(),
                },
            }],
            pre.is_some(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> PhpVersion {
        PhpVersion::from_str(s).unwrap()
    }

    fn c(s: &str) -> Constraint {
        Constraint::parse(s).unwrap()
    }

    #[test]
    fn version_ordering_handles_prereleases() {
        assert!(v("8.4.0alpha1") < v("8.4.0beta1"));
        assert!(v("8.4.0beta1") < v("8.4.0RC1"));
        assert!(v("8.4.0RC1") < v("8.4.0RC2"));
        assert!(v("8.4.0RC2") < v("8.4.0"));
        assert!(v("8.4.0") < v("8.4.1"));
        assert!(v("7.4.33") < v("8.0.0"));
        assert!(v("8.6.1") < v("9.0.0"));
    }

    #[test]
    fn caret_and_tilde_constraints() {
        let caret = c("^8.2");
        assert!(!caret.matches(&v("8.1.30")));
        assert!(caret.matches(&v("8.2.0")));
        assert!(caret.matches(&v("8.4.5")));
        assert!(!caret.matches(&v("9.0.0")));
        assert!(!caret.matches(&v("8.4.0RC1")));

        let tilde_minor = c("~8.2");
        assert!(tilde_minor.matches(&v("8.2.0")));
        assert!(tilde_minor.matches(&v("8.5.0")));
        assert!(!tilde_minor.matches(&v("9.0.0")));

        let tilde_patch = c("~8.2.0");
        assert!(tilde_patch.matches(&v("8.2.0")));
        assert!(tilde_patch.matches(&v("8.2.99")));
        assert!(!tilde_patch.matches(&v("8.3.0")));
    }

    #[test]
    fn wildcard_hyphen_or_and_stability_suffixes() {
        assert!(c("8.3.*").matches(&v("8.3.12")));
        assert!(!c("8.3.*").matches(&v("8.4.0")));

        assert!(c("8.*").matches(&v("8.6.1")));
        assert!(!c("8.*").matches(&v("7.4.33")));

        let range = c("8.1 - 8.3");
        assert!(!range.matches(&v("8.0.30")));
        assert!(range.matches(&v("8.1.0")));
        assert!(range.matches(&v("8.3.15")));
        assert!(!range.matches(&v("8.4.0")));

        let or_c = c("^7.4 || ^8.2");
        assert!(or_c.matches(&v("7.4.33")));
        assert!(!or_c.matches(&v("8.1.20")));
        assert!(or_c.matches(&v("8.3.10")));

        let and_c = c(">=8.1, <8.4, !=8.2.5");
        assert!(and_c.matches(&v("8.2.4")));
        assert!(!and_c.matches(&v("8.2.5")));
        assert!(!and_c.matches(&v("8.4.0")));

        let with_stability = c("^8.3@stable");
        assert!(with_stability.matches(&v("8.3.9")));
        assert!(!with_stability.matches(&v("8.4.0RC1")));

        let spaced_op = c(">= 8.2 < 8.5");
        assert!(spaced_op.matches(&v("8.2.0")));
        assert!(!spaced_op.matches(&v("8.5.0")));

        // Stability suffix on first token must not truncate the second comparator.
        let stab_and = c(">=8.1@stable <8.4");
        assert!(stab_and.matches(&v("8.2.5")));
        assert!(!stab_and.matches(&v("8.4.0")));
    }

    #[test]
    fn constraint_set_intersects_all() {
        let mut set = ConstraintSet::new();
        set.push("composer.json", c(">=8.1"));
        set.push("pkg/a", c("^8.2 || ^8.3"));
        set.push("pkg/b", c("<8.4"));

        assert!(!set.matches(&v("8.1.20")));
        assert!(set.matches(&v("8.2.15")));
        assert!(set.matches(&v("8.3.12")));
        assert!(!set.matches(&v("8.4.0")));
    }

    #[test]
    fn partial_le_and_gt_bounds_match_composer_semantics() {
        let le = c("<=8.3");
        assert!(le.matches(&v("8.3.99")));
        assert!(!le.matches(&v("8.4.0")));

        let gt = c(">8.2");
        assert!(!gt.matches(&v("8.2.99")));
        assert!(gt.matches(&v("8.3.0")));
    }

    #[test]
    fn rejects_empty_or_branches_and_validates_fourth_segment() {
        assert!(Constraint::parse("^8.3 || ").is_err());
        assert!(Constraint::parse("|| ^8.3").is_err());
        assert!(Constraint::parse("^8.1 || || ^8.3").is_err());

        assert!(PhpVersion::from_str("8.1.0.0").is_ok());
        assert!(PhpVersion::from_str("8.1.0.abc").is_err());
    }

    #[test]
    fn stability_flags_allow_prereleases_when_requested() {
        let dev = c(">=8.4@dev");
        assert!(dev.matches(&v("8.4.0RC1")));
        assert!(dev.matches(&v("8.4.5")));

        let rc = c("^8.4@RC");
        assert!(rc.matches(&v("8.4.0RC2")));
        assert!(!rc.matches(&v("8.3.9")));

        let stable = c(">=8.4@stable");
        assert!(!stable.matches(&v("8.4.0RC1")));
        assert!(stable.matches(&v("8.4.0")));
    }
}
