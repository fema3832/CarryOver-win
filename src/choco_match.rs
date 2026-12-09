use anyhow::{Context, Result};
use roxmltree::Document;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChocoHit {
    pub id: String,
    pub title: String,
    pub version: Option<String>,
}

pub fn normalize(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

pub fn candidate_ids(name: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let push = |ids: &mut Vec<String>, value: &str| {
        let trimmed = value.trim_matches('-');
        if trimmed.len() >= 2 && !ids.iter().any(|existing| existing == trimmed) {
            ids.push(trimmed.to_string());
        }
    };

    let lower = name.to_ascii_lowercase();
    let stripped = strip_noise(&lower);
    push(&mut ids, &collapsed(&stripped));
    push(&mut ids, &hyphenated(&stripped));

    if let Some(first) = stripped.split_whitespace().next() {
        push(&mut ids, &collapsed(first));
    }
    ids
}

fn strip_noise(name: &str) -> String {
    let mut text = name.to_string();
    for noise in [
        "(64-bit)", "(32-bit)", "64-bit", "32-bit", "(x64)", "x64", "client", "desktop",
    ] {
        text = text.replace(noise, " ");
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collapsed(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect()
}

fn hyphenated(text: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

pub fn accept_search(name: &str, hits: &[ChocoHit]) -> Option<String> {
    let wanted = normalize(name);
    let candidates = candidate_ids(name);
    if let Some(hit) = hits
        .iter()
        .find(|hit| candidates.iter().any(|id| id == &hit.id))
    {
        return Some(hit.id.clone());
    }
    let exact: Vec<&ChocoHit> = hits
        .iter()
        .filter(|hit| normalize(&hit.title) == wanted || normalize(&hit.id) == wanted)
        .collect();
    if exact.len() == 1 {
        return Some(exact[0].id.clone());
    }
    None
}

pub fn parse_choco_feed(xml: &str) -> Vec<ChocoHit> {
    let Ok(doc) = Document::parse(xml) else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "entry")
    {
        let entry_title = child_text(node, "title");
        let Some(properties) = node
            .children()
            .find(|child| child.is_element() && child.tag_name().name() == "properties")
        else {
            continue;
        };
        let id = child_text(properties, "Id")
            .or_else(|| {
                node.children()
                    .find(|child| child.is_element() && child.tag_name().name() == "id")
                    .and_then(|child| child.text())
                    .and_then(id_from_entry_url)
            })
            .or(entry_title);
        let Some(id) = id else {
            continue;
        };
        hits.push(ChocoHit {
            title: child_text(properties, "Title").unwrap_or_else(|| id.clone()),
            version: child_text(properties, "Version"),
            id,
        });
    }
    hits
}

fn child_text(node: roxmltree::Node, name: &str) -> Option<String> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == name)
        .and_then(|child| child.text())
        .map(str::to_string)
}

fn id_from_entry_url(href: &str) -> Option<String> {
    let rest = href.split("(Id='").nth(1)?;
    let end = rest.find('\'')?;
    Some(rest[..end].to_string())
}

/// The OData `Search()` endpoint rejects requests that miss any of these arguments.
pub fn search_url(query: &str, top: usize) -> String {
    format!(
        "https://community.chocolatey.org/api/v2/Search()?$filter=IsLatestVersion&searchTerm='{}'&targetFramework=''&includePrerelease=false&$skip=0&$top={top}",
        url_query_encode(query)
    )
}

pub fn lookup_choco(name: &str) -> Result<Option<String>> {
    for id in candidate_ids(name) {
        if package_exists(&id)? {
            return Ok(Some(id));
        }
    }
    let url = search_url(name, 8);
    let client = reqwest::blocking::Client::builder()
        .user_agent("carryover")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .context("http client")?;
    let response = client
        .get(&url)
        .send()
        .with_context(|| format!("search {name}"))?;
    if !response.status().is_success() {
        return Ok(None);
    }
    let body = response.text().context("read search body")?;
    Ok(accept_search(name, &parse_choco_feed(&body)))
}

fn package_exists(id: &str) -> Result<bool> {
    let url = format!("https://community.chocolatey.org/api/v2/package/{id}");
    let client = reqwest::blocking::Client::builder()
        .user_agent("carryover")
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .context("http client")?;
    let response = client.get(&url).send();
    match response {
        Ok(response) => Ok(response.status().is_success()),
        Err(_) => Ok(false),
    }
}

pub fn url_query_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(byte as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filezilla_client_candidates_include_filezilla() {
        let ids = candidate_ids("FileZilla Client 3.66");
        assert!(ids.iter().any(|id| id == "filezilla"));
    }

    #[test]
    fn ambiguous_search_is_rejected() {
        let hits = vec![
            ChocoHit {
                id: "alpha".into(),
                title: "Something".into(),
                version: None,
            },
            ChocoHit {
                id: "beta".into(),
                title: "Something Else".into(),
                version: None,
            },
        ];
        assert_eq!(accept_search("Totally Different", &hits), None);
    }

    #[test]
    fn exact_title_match_is_accepted() {
        let hits = vec![ChocoHit {
            id: "filezilla".into(),
            title: "FileZilla".into(),
            version: None,
        }];
        assert_eq!(
            accept_search("FileZilla", &hits).as_deref(),
            Some("filezilla")
        );
    }

    #[test]
    fn feed_parser_reads_package_id() {
        let xml = r#"<?xml version="1.0"?>
        <feed xmlns:d="http://schemas.microsoft.com/ado/2007/08/dataservices" xmlns:m="http://schemas.microsoft.com/ado/2007/08/dataservices/metadata">
          <entry>
            <title>FileZilla</title>
            <m:properties>
              <d:Id>filezilla</d:Id>
              <d:Title>FileZilla</d:Title>
            </m:properties>
          </entry>
        </feed>"#;
        let hits = parse_choco_feed(xml);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "filezilla");
    }

    #[test]
    fn feed_parser_reads_id_from_entry_url_when_properties_has_none() {
        let xml = r#"<?xml version="1.0"?>
        <feed xmlns:d="http://schemas.microsoft.com/ado/2007/08/dataservices" xmlns:m="http://schemas.microsoft.com/ado/2007/08/dataservices/metadata">
          <entry>
            <id>https://community.chocolatey.org/api/v2/Packages(Id='7zip',Version='26.6.0')</id>
            <title type="text">7zip</title>
            <m:properties>
              <d:Version>26.6.0</d:Version>
              <d:Title>7-Zip</d:Title>
            </m:properties>
          </entry>
        </feed>"#;
        let hits = parse_choco_feed(xml);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "7zip");
        assert_eq!(hits[0].version.as_deref(), Some("26.6.0"));
    }
}
