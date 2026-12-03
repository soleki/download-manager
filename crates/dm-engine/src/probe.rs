use reqwest::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG,
    LAST_MODIFIED, RANGE,
};
use reqwest::{Client, Response, StatusCode};
use url::Url;

use crate::error::{Error, Result};
use crate::util;

/// What a server told us about a resource after a cheap `Range: bytes=0-0`
/// probe.
#[derive(Debug, Clone)]
pub struct RemoteInfo {
    /// Final URL after redirects — the URL segment requests should use.
    pub url: Url,
    /// Total size in bytes, when the server reports it.
    pub total: Option<u64>,
    /// Whether the server honoured a byte-range request.
    pub ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
    pub filename: Option<String>,
}

pub async fn probe(client: &Client, raw_url: &str) -> Result<RemoteInfo> {
    let url = Url::parse(raw_url)?;
    let resp = client.get(url).header(RANGE, "bytes=0-0").send().await?;

    let status = resp.status();
    let final_url = resp.url().clone();
    let etag = header_str(&resp, ETAG);
    let last_modified = header_str(&resp, LAST_MODIFIED);
    let content_type = header_str(&resp, CONTENT_TYPE);
    let filename = filename_from_headers(&resp);
    let accept_ranges = resp
        .headers()
        .get(ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("bytes"))
        .unwrap_or(false);

    // An empty resource reports 416 for `bytes=0-0`.
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        drop(resp);
        return Ok(RemoteInfo {
            url: final_url,
            total: Some(0),
            ranges: true,
            etag,
            last_modified,
            content_type,
            filename,
        });
    }

    if !status.is_success() {
        return Err(Error::HttpStatus(status.as_u16()));
    }

    let (total, ranges) = if status == StatusCode::PARTIAL_CONTENT {
        let total = header_str(&resp, CONTENT_RANGE).and_then(|v| total_from_content_range(&v));
        (total, total.is_some())
    } else {
        let total = header_str(&resp, CONTENT_LENGTH).and_then(|v| v.trim().parse().ok());
        (total, false)
    };
    drop(resp);

    Ok(RemoteInfo {
        url: final_url,
        total,
        ranges: ranges
            || (accept_ranges && total.is_some() && status != StatusCode::PARTIAL_CONTENT),
        etag,
        last_modified,
        content_type,
        filename,
    })
}

fn header_str(resp: &Response, name: reqwest::header::HeaderName) -> Option<String> {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}

fn total_from_content_range(value: &str) -> Option<u64> {
    let (_, total) = value.rsplit_once('/')?;
    let total = total.trim();
    if total == "*" {
        None
    } else {
        total.parse().ok()
    }
}

fn filename_from_headers(resp: &Response) -> Option<String> {
    let value = resp.headers().get(CONTENT_DISPOSITION)?.to_str().ok()?;
    parse_content_disposition(value).map(|name| util::sanitize_filename(&name))
}

fn parse_content_disposition(value: &str) -> Option<String> {
    // RFC 5987 extended parameter takes priority: filename*=UTF-8''name
    if let Some(idx) = value.find("filename*=") {
        let rest = &value[idx + "filename*=".len()..];
        let rest = rest
            .split(';')
            .next()
            .unwrap_or(rest)
            .trim()
            .trim_matches('"');
        let encoded = rest.split_once('\'').map(|(_, tail)| tail).unwrap_or(rest);
        let encoded = encoded
            .split_once('\'')
            .map(|(_, value)| value)
            .unwrap_or(encoded);
        let decoded = percent_encoding::percent_decode_str(encoded)
            .decode_utf8_lossy()
            .to_string();
        if !decoded.trim().is_empty() {
            return Some(decoded);
        }
    }

    if let Some(idx) = value.find("filename=") {
        let rest = &value[idx + "filename=".len()..];
        let rest = rest
            .split(';')
            .next()
            .unwrap_or(rest)
            .trim()
            .trim_matches('"');
        if !rest.is_empty() {
            return Some(rest.to_string());
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_range_total() {
        assert_eq!(total_from_content_range("bytes 0-0/12345"), Some(12345));
        assert_eq!(total_from_content_range("bytes 0-0/*"), None);
    }

    #[test]
    fn parses_plain_filename() {
        assert_eq!(
            parse_content_disposition("attachment; filename=\"report.pdf\""),
            Some("report.pdf".to_string())
        );
    }

    #[test]
    fn parses_extended_filename() {
        assert_eq!(
            parse_content_disposition("attachment; filename*=UTF-8''na%C3%AFve%20file.txt"),
            Some("naïve file.txt".to_string())
        );
    }

    #[test]
    fn parses_language_tagged_extended_filename() {
        assert_eq!(
            parse_content_disposition("attachment; filename*=UTF-8'en'%E2%82%AC%20rates.pdf"),
            Some("€ rates.pdf".to_string())
        );
    }

    #[test]
    fn prefers_extended_filename_over_plain() {
        assert_eq!(
            parse_content_disposition(
                "attachment; filename=\"fallback.bin\"; filename*=UTF-8''real%20name.zip"
            ),
            Some("real name.zip".to_string())
        );
    }
}
