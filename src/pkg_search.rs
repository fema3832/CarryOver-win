use std::collections::HashSet;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use regex::Regex;

use crate::choco_match::{parse_choco_feed, search_url, url_query_encode, ChocoHit};
use crate::model::AppSource;
use crate::util;

const CHOCO_API: &str = "https://community.chocolatey.org/api/v2";

/// One package returned by a search or an existence check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageHit {
    pub source: AppSource,
    pub name: String,
    pub id: String,
    pub version: Option<String>,
}

pub fn search(source: AppSource, query: &str) -> Result<Vec<PackageHit>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    match source {
        AppSource::Choco => search_choco(query),
        AppSource::Winget => search_winget(query),
        AppSource::Scoop | AppSource::Exe => Ok(Vec::new()),
    }
}

/// `Ok(Some(hit))` means the package exists, `Ok(None)` means it does not.
pub fn verify(source: AppSource, id: &str) -> Result<Option<PackageHit>> {
    let id = id.trim();
    if id.is_empty() {
        return Ok(None);
    }
    match source {
        AppSource::Choco => verify_choco(id),
        AppSource::Winget => verify_winget(id),
        AppSource::Scoop | AppSource::Exe => Ok(None),
    }
}

fn search_choco(query: &str) -> Result<Vec<PackageHit>> {
    let body = fetch(&search_url(query, 30), 30)?;
    let hits = parse_choco_feed(&body);
    Ok(dedup_choco(hits))
}

fn verify_choco(id: &str) -> Result<Option<PackageHit>> {
    if let Some(hit) = find_choco_exact(id)? {
        return Ok(Some(hit));
    }
    let lower = id.to_ascii_lowercase();
    if lower != id {
        return find_choco_exact(&lower);
    }
    Ok(None)
}

fn find_choco_exact(id: &str) -> Result<Option<PackageHit>> {
    let url = format!(
        "{CHOCO_API}/FindPackagesById()?id='{}'",
        url_query_encode(id)
    );
    let body = fetch(&url, 20)?;
    Ok(parse_choco_feed(&body)
        .into_iter()
        .find(|hit| hit.id.eq_ignore_ascii_case(id))
        .map(choco_hit))
}

fn dedup_choco(hits: Vec<ChocoHit>) -> Vec<PackageHit> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for hit in hits {
        if !seen.insert(hit.id.to_ascii_lowercase()) {
            continue;
        }
        out.push(choco_hit(hit));
    }
    out
}

fn choco_hit(hit: ChocoHit) -> PackageHit {
    let name = if hit.title.trim().is_empty() {
        hit.id.clone()
    } else {
        hit.title
    };
    PackageHit {
        source: AppSource::Choco,
        name,
        id: hit.id,
        version: hit.version,
    }
}

fn search_winget(query: &str) -> Result<Vec<PackageHit>> {
    if !util::program_exists("winget") {
        bail!("winget is not installed on this PC");
    }
    let captured = util::run(
        "winget",
        &[
            "search",
            "--query",
            query,
            "--accept-source-agreements",
            "--disable-interactivity",
        ],
    )?;
    if captured.code != 0 {
        let detail = captured.stderr.trim();
        if detail.is_empty() {
            bail!("winget search returned code {}", captured.code);
        }
        bail!("winget search failed: {detail}");
    }
    let mut hits = parse_winget_search(&captured.stdout);
    hits.truncate(30);
    Ok(hits)
}

fn verify_winget(id: &str) -> Result<Option<PackageHit>> {
    if !util::program_exists("winget") {
        bail!("winget is not installed on this PC");
    }
    let captured = util::run(
        "winget",
        &[
            "show",
            "--id",
            id,
            "--exact",
            "--accept-source-agreements",
            "--disable-interactivity",
        ],
    )?;
    if captured.code != 0 {
        return Ok(None);
    }
    Ok(Some(parse_winget_show(&captured.stdout).unwrap_or_else(
        || PackageHit {
            source: AppSource::Winget,
            name: id.to_string(),
            id: id.to_string(),
            version: None,
        },
    )))
}

fn fetch(url: &str, timeout_secs: u64) -> Result<String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent("carryover")
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .context("http client")?;
    let response = client
        .get(url)
        .send()
        .with_context(|| format!("request {url}"))?;
    if !response.status().is_success() {
        bail!("server returned {}", response.status());
    }
    response.text().context("read response")
}

/// Parses the table printed by `winget search`.
pub fn parse_winget_search(output: &str) -> Vec<PackageHit> {
    let plain = strip_ansi(output);
    let lines: Vec<&str> = plain.lines().map(str::trim_end).collect();
    let mut hits = Vec::new();
    let mut seen = HashSet::new();
    let mut columns: Option<Vec<usize>> = None;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_table_separator(trimmed) {
            columns = index
                .checked_sub(1)
                .and_then(|header| header_columns(lines[header]));
            continue;
        }
        let Some(starts) = columns.as_ref() else {
            continue;
        };
        let Some(hit) = parse_winget_row(line, starts) else {
            continue;
        };
        if seen.insert(hit.id.to_ascii_lowercase()) {
            hits.push(hit);
        }
    }
    if hits.is_empty() {
        return parse_winget_search_by_gaps(&plain);
    }
    hits
}

fn is_table_separator(line: &str) -> bool {
    line.contains('-') && line.chars().all(|ch| ch == '-' || ch == ' ')
}

fn header_columns(header: &str) -> Option<Vec<usize>> {
    let split = Regex::new(r"[ \t]{2,}").ok()?;
    let header = header.trim_end();
    let mut starts = vec![0];
    starts.extend(split.find_iter(header).map(|separator| separator.end()));
    (starts.len() >= 2).then_some(starts)
}

fn parse_winget_row(line: &str, starts: &[usize]) -> Option<PackageHit> {
    let name = cell_at(line, starts, 0).trim();
    let id = cell_at(line, starts, 1).trim();
    if !looks_like_winget_id(id) {
        return None;
    }
    let version = cell_at(line, starts, 2).trim();
    Some(PackageHit {
        source: AppSource::Winget,
        name: if name.is_empty() {
            id.to_string()
        } else {
            name.to_string()
        },
        id: id.to_string(),
        version: looks_like_version(version).then(|| version.to_string()),
    })
}

fn cell_at<'a>(line: &'a str, starts: &[usize], index: usize) -> &'a str {
    let Some(&start) = starts.get(index) else {
        return "";
    };
    let end = starts.get(index + 1).copied().unwrap_or(usize::MAX);
    let start = char_byte(line, start);
    let end = char_byte(line, end);
    if start >= end {
        return "";
    }
    &line[start..end]
}

fn char_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

/// Fallback for output without a header separator.
fn parse_winget_search_by_gaps(output: &str) -> Vec<PackageHit> {
    let Ok(split) = Regex::new(r"[ \t]{2,}") else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    let mut seen = HashSet::new();
    for raw in output.lines() {
        let trimmed = raw.trim_end().trim_start();
        if trimmed.is_empty() || trimmed.contains("---") || trimmed.contains('█') {
            continue;
        }
        let parts: Vec<&str> = split
            .split(trimmed)
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() < 2 {
            continue;
        }
        let name = parts[0];
        let id = parts[1];
        if name.eq_ignore_ascii_case("name") || !looks_like_winget_id(id) {
            continue;
        }
        if !seen.insert(id.to_ascii_lowercase()) {
            continue;
        }
        let version = parts
            .get(2)
            .map(|value| value.trim())
            .filter(|value| looks_like_version(value))
            .map(str::to_string);
        hits.push(PackageHit {
            source: AppSource::Winget,
            name: name.to_string(),
            id: id.to_string(),
            version,
        });
    }
    hits
}

/// Reads the `Found <name> [<id>]` header of `winget show`.
pub fn parse_winget_show(output: &str) -> Option<PackageHit> {
    let plain = strip_ansi(output);
    let found = Regex::new(r"(?i)\bFound\s+(.+?)\s+\[([^\]]+)\]").ok()?;
    let mut name = None;
    let mut id = None;
    let mut version = None;
    for line in plain.lines() {
        let line = line.trim();
        if name.is_none() {
            if let Some(captures) = found.captures(line) {
                name = captures.get(1).map(|m| m.as_str().trim().to_string());
                id = captures.get(2).map(|m| m.as_str().trim().to_string());
            }
        }
        if version.is_none() {
            if let Some(rest) = line.strip_prefix("Version:") {
                version = Some(rest.trim().to_string()).filter(|value| !value.is_empty());
            }
        }
    }
    let id = id?;
    Some(PackageHit {
        source: AppSource::Winget,
        name: name
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| id.clone()),
        id,
        version,
    })
}

fn looks_like_winget_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty()
        && id.len() <= 200
        && (id.contains('.') || id.chars().next().is_some_and(|ch| ch.is_ascii_digit()))
        && id.chars().all(|ch| {
            ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '+' | '#' | '/' | '\\')
        })
}

fn looks_like_version(value: &str) -> bool {
    value.chars().next().is_some_and(|ch| ch.is_ascii_digit())
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.next() == Some('[') {
                for code in chars.by_ref() {
                    if code.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn winget_table(header: &[&str], rows: &[(&str, &str, &str)]) -> String {
        let mut out = format!(
            "{:<34} {:<25} {:<15} {:<13} {}\n",
            header[0], header[1], header[2], header[3], header[4]
        );
        out.push_str(&"-".repeat(97));
        out.push('\n');
        for (name, id, version) in rows {
            out.push_str(&format!(
                "{name:<34} {id:<25} {version:<15} {:<13} winget\n",
                ""
            ));
        }
        out
    }

    #[test]
    fn winget_search_table_is_parsed() {
        let output = winget_table(
            &["Name", "Id", "Version", "Match", "Source"],
            &[
                ("7-Zip 24.09 (x64)", "7zip.7zip", "24.09"),
                ("Mozilla Firefox (x64 en-US)", "Mozilla.Firefox", "131.0.2"),
            ],
        );
        let hits = parse_winget_search(&output);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, "7zip.7zip");
        assert_eq!(hits[0].name, "7-Zip 24.09 (x64)");
        assert_eq!(hits[0].version.as_deref(), Some("24.09"));
        assert_eq!(hits[1].id, "Mozilla.Firefox");
    }

    #[test]
    fn localized_winget_header_is_skipped() {
        let output = winget_table(
            &["Név", "Azonosító", "Verzió", "Egyezés", "Forrás"],
            &[("Notepad++ (x64)", "Notepad++.Notepad++", "8.6.9")],
        );
        let hits = parse_winget_search(&output);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "Notepad++.Notepad++");
    }

    #[test]
    fn long_winget_rows_keep_their_columns() {
        let output = winget_table(
            &["Name", "Id", "Version", "Match", "Source"],
            &[(
                "Advanced Archive Password Recovery",
                "Elcomsoft.ArchivePassword",
                "4.66.266.6965",
            )],
        );
        let hits = parse_winget_search(&output);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "Elcomsoft.ArchivePassword");
        assert_eq!(hits[0].version.as_deref(), Some("4.66.266.6965"));
    }

    #[test]
    fn winget_show_header_is_parsed() {
        let output = "Found 7-Zip [7zip.7zip]\nVersion: 24.09\nPublisher: Igor Pavlov\n";
        let hit = parse_winget_show(output).expect("hit");
        assert_eq!(hit.id, "7zip.7zip");
        assert_eq!(hit.name, "7-Zip");
        assert_eq!(hit.version.as_deref(), Some("24.09"));
    }

    #[test]
    fn search_noise_is_ignored() {
        let output = "  ██████████  1.2 MB / 5.0 MB\nNo package found matching input criteria.\n";
        assert!(parse_winget_search(output).is_empty());
    }
}
