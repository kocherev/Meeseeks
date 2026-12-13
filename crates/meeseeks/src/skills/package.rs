//! Reviewed, single-file skills. Nothing here resolves paths, fetches a URL or runs a command.
use anyhow::{Context, Result, bail, ensure};
use meeseeks_device::fingerprint;
use serde::{Deserialize, Serialize};

pub const MAX_SKILL_BYTES: usize = 16 * 1024;

/// The operator reviews the source, instructions, license and requested tools,
/// excludes credentials and supplies the original file and its SHA-256.
/// The license allowlist records the review. A label cannot establish ownership.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub id: String,
    pub version: String,
    pub source: String,
    pub license: String,
    pub digest: String,
    pub access: Vec<String>,
    pub content: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub version: String,
    pub source: String,
    pub license: String,
    pub digest: String,
    pub access: Vec<String>,
    pub description: String,
}

impl Manifest {
    pub(super) fn check_digest(&self, content: &str) -> Result<()> {
        ensure!(
            self.digest == fingerprint(content),
            "Skill content changed since review."
        );
        Ok(())
    }
}

const BUILT_INS: [(&str, &str, &str); 3] = [
    (
        "quote-comparison",
        "Compare supplied supplier quotes and flag missing costs.",
        "Compare the supplied quotes on the same quantity, currency and period. \
         Show unit price, setup, recurring fees, freight, taxes and the comparable total in a table. \
         Mark missing amounts as unknown. Show the arithmetic and flag exclusions, renewal terms \
         and quote expiry. Recommend an option only when the numbers support it. Do not contact suppliers.",
    ),
    (
        "decision-brief",
        "Turn supplied evidence into a concise decision brief.",
        "State the decision and who needs to make it. Compare the options against the same criteria. \
         Separate facts with sources from assumptions. Recommend one option and name the strongest \
         reason against it. Close with the smallest next step and any unresolved question. \
         Use only the supplied material. Send nothing.",
    ),
    (
        "table-check",
        "Check a supplied table for inconsistent rows, units and totals.",
        "Identify the row key, units and reporting period. Check duplicate keys, missing values, \
         mismatched currencies and arithmetic. Recompute totals from the supplied rows. \
         Report each discrepancy with the row, observed value and calculation. \
         Keep blanks separate from zero. Leave the source unchanged.",
    ),
];

fn bundled(&(id, description, body): &(&str, &str, &str)) -> (Manifest, String) {
    let content = format!(
        "---\nname: {id}\ndescription: {description}\nlicense: LicenseRef-Meeseeks\n---\n{body}\n"
    );
    let manifest = Manifest {
        id: id.into(),
        version: "1.0.0".into(),
        source: "meeseeks".into(),
        license: "LicenseRef-Meeseeks".into(),
        digest: fingerprint(&content),
        access: Vec::new(),
        description: description.into(),
    };
    (manifest, content)
}

/// Metadata for the owner or the current main agent's catalog view.
pub fn catalog() -> Vec<Manifest> {
    BUILT_INS.iter().map(|item| bundled(item).0).collect()
}

pub(super) fn curated(id: &str, version: &str) -> Result<(Manifest, String)> {
    BUILT_INS
        .iter()
        .find(|item| item.0 == id)
        .map(bundled)
        .filter(|(m, _)| m.version == version)
        .context("Select an exact version from the catalog.")
}

fn slug(value: &str, separators: &[char]) -> bool {
    (1..=64).contains(&value.len())
        && value.split(separators).all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

pub(super) fn valid_id(id: &str) -> bool {
    slug(id, &['-'])
}

fn valid_version(version: &str) -> bool {
    version.len() <= 32
        && version.split('.').count() == 3
        && version
            .split('.')
            .all(|v| v.parse::<u32>().is_ok_and(|n| n.to_string() == v))
}

pub(super) fn label(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text.trim() == text
        && !text.chars().any(|c| c.is_control() || invisible(c))
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn source_valid(source: &str) -> bool {
    if let Some(name) = source.strip_prefix("local:") {
        return valid_id(name);
    }
    let Some((host, path)) = source
        .strip_prefix("https://")
        .and_then(|url| url.split_once('/'))
    else {
        return false;
    };
    source.len() <= 256
        && host.contains('.')
        && slug(host, &['.', '-'])
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}

impl Package {
    pub(super) fn reviewed(&self) -> Result<Manifest> {
        ensure!(
            valid_id(&self.id) && !BUILT_INS.iter().any(|item| item.0 == self.id),
            "Choose a distinct skill name using lowercase letters, digits and hyphens."
        );
        ensure!(
            valid_version(&self.version) && source_valid(&self.source),
            "Provide an exact x.y.z version and a local:label or stable HTTPS source."
        );
        ensure!(
            matches!(
                self.license.as_str(),
                "MIT"
                    | "Apache-2.0"
                    | "BSD-2-Clause"
                    | "BSD-3-Clause"
                    | "ISC"
                    | "CC0-1.0"
                    | "LicenseRef-Owner"
            ),
            "Review the license before importing this skill."
        );
        ensure!(
            self.access.len() <= 8
                && self
                    .access
                    .iter()
                    .enumerate()
                    .all(|(i, cap)| slug(cap, &['-', '.']) && !self.access[..i].contains(cap)),
            "Declare up to eight distinct, exact tool names."
        );
        ensure!(
            self.content.len() <= MAX_SKILL_BYTES && fingerprint(&self.content) == self.digest,
            "Check the file size and the reviewed SHA-256 digest."
        );
        let description = description(&self.content, &self.id, &self.license)?;
        Ok(Manifest {
            id: self.id.clone(),
            version: self.version.clone(),
            source: self.source.clone(),
            license: self.license.clone(),
            digest: self.digest.clone(),
            access: self.access.clone(),
            description,
        })
    }
}

// Accept only plain, single-line front matter. Never interpret embedded tool
// declarations, YAML references, substitutions or additional files.
fn description(content: &str, id: &str, license: &str) -> Result<String> {
    let normalized = content.replace("\r\n", "\n");
    ensure!(
        !normalized
            .chars()
            .any(|c| invisible(c) || c.is_control() && !matches!(c, '\n' | '\t')),
        "Remove invisible or control characters from the skill."
    );
    let (header, body) = normalized
        .strip_prefix("---\n")
        .and_then(|text| text.split_once("\n---\n"))
        .context("Use SKILL.md with a name, description and Markdown body.")?;
    ensure!(!body.trim().is_empty(), "Provide skill instructions.");
    let (mut named, mut described, mut licensed) = (false, None, false);
    for line in header.lines() {
        let (key, value) = line
            .split_once(": ")
            .context("Use plain single-line SKILL.md fields.")?;
        match key {
            "name" if !named && value == id => named = true,
            "description"
                if described.is_none()
                    && label(value, 256)
                    && value.starts_with(char::is_alphanumeric)
                    && !value.contains(" #")
                    && !value.contains(": ") =>
            {
                described = Some(value.to_owned())
            }
            "license" if !licensed && value == license => licensed = true,
            _ => bail!("Unsupported, repeated or mismatched SKILL.md field."),
        }
    }
    ensure!(named, "Provide the skill's exact name.");
    described.context("Provide a short description of when to use the skill.")
}
