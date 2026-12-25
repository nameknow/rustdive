use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use reqwest::header::{ACCEPT, ACCEPT_ENCODING, ACCEPT_LANGUAGE};
use reqwest::redirect::Policy;
use reqwest::{Client, Url};

use crate::skills::percent_encode_query;

pub const WEB_TIMEOUT: Duration = Duration::from_secs(8);
pub const MAX_SEARCH_RESULTS: usize = 6;
pub const MAX_SEARCH_OUTPUT_CHARS: usize = 1200;
pub const MAX_FETCH_OUTPUT_CHARS: usize = 3200;
const MAX_DOWNLOAD_BYTES: usize = 512 * 1024;
const MAX_REDIRECTS: usize = 5;
const DUCKDUCKGO_HTML_BASE: &str = "https://html.duckduckgo.com/html/?q=";
pub const MOBILE_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    if ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
    {
        return false;
    }
    // 0.0.0.0/8 ("this network")
    if o[0] == 0 {
        return false;
    }
    // 100.64.0.0/10 (Carrier-Grade NAT / shared address space)
    if o[0] == 100 && (64..=127).contains(&o[1]) {
        return false;
    }
    // 240.0.0.0/4 (reserved for future use)
    if o[0] >= 240 {
        return false;
    }
    true
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_ipv4(v4);
    }
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    let seg0 = ip.segments()[0];
    // Unique-local (fc00::/7)
    if (seg0 & 0xfe00) == 0xfc00 {
        return false;
    }
    // Link-local unicast (fe80::/10)
    if (seg0 & 0xffc0) == 0xfe80 {
        return false;
    }
    true
}

pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => is_public_ipv6(v6),
    }
}

pub fn validate_public_url(url_str: &str) -> Result<Url, String> {
    let trimmed = url_str.trim();
    if trimmed.is_empty() {
        return Err("URL boş olamaz.".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("Geçersiz URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Yalnızca http:// ve https:// URL'leri desteklenir.".to_string());
    }
    let Some(host_raw) = parsed.host_str() else {
        return Err("URL içinde sunucu adı (host) eksik.".to_string());
    };
    let host_unbracketed = host_raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host_raw);
    if let Ok(ip) = host_unbracketed.parse::<IpAddr>() {
        if !is_public_ip(ip) {
            return Err(format!("Özel/yerel IP adreslerine erişim reddedildi: {ip}"));
        }
    } else {
        let low = host_raw.trim_end_matches('.').to_ascii_lowercase();
        if low.is_empty()
            || low == "localhost"
            || low.ends_with(".localhost")
            || low.ends_with(".local")
            || low.ends_with(".internal")
            || low.ends_with(".lan")
            || low.ends_with(".home.arpa")
        {
            return Err(format!("Yerel/özel alan adına erişim reddedildi: {host_raw}"));
        }
    }
    Ok(parsed)
}

async fn validate_public_url_dns(url: &Url) -> Result<(), String> {
    if let Some(host_raw) = url.host_str() {
        let host_unbracketed = host_raw
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host_raw);
        if host_unbracketed.parse::<IpAddr>().is_ok() {
            return Ok(());
        }
        let port = url.port_or_known_default().unwrap_or(80);
        let addrs = tokio::net::lookup_host((host_raw, port))
            .await
            .map_err(|e| format!("Alan adı çözümlenemedi ({host_raw}): {e}"))?;
        let mut saw_any = false;
        for addr in addrs {
            saw_any = true;
            if !is_public_ip(addr.ip()) {
                return Err(format!(
                    "Özel/yerel IP adresine çözümlenen alan adı reddedildi: {host_raw} ({})",
                    addr.ip()
                ));
            }
        }
        if !saw_any {
            return Err(format!("Alan adı için IP bulunamadı: {host_raw}"));
        }
    }
    Ok(())
}

fn build_web_client(enforce_public_redirects: bool) -> Result<Client, String> {
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("Çok fazla yönlendirme (maksimum 5).");
        }
        if enforce_public_redirects && validate_public_url(attempt.url().as_str()).is_err() {
            return attempt.error("Yönlendirme hedefi yerel/özel adrese işaret ettiği için engellendi.");
        }
        attempt.follow()
    });
    Client::builder()
        .timeout(WEB_TIMEOUT)
        .user_agent(MOBILE_USER_AGENT)
        .redirect(policy)
        .build()
        .map_err(|e| format!("HTTP istemcisi oluşturulamadı: {e}"))
}

async fn fetch_body_limited(url: Url, enforce_public_redirects: bool) -> Result<(String, String), String> {
    let client = build_web_client(enforce_public_redirects)?;
    let mut resp = client
        .get(url)
        .header(ACCEPT_ENCODING, "identity")
        .header(ACCEPT, "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.8")
        .header(ACCEPT_LANGUAGE, "tr-TR,tr;q=0.9,en-US;q=0.8,en;q=0.7")
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "İstek zaman aşımına uğradı (8 sn).".to_string()
            } else {
                format!("Ağ hatası: {e}")
            }
        })?;

    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP hatası: {}", status.as_u16()));
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    for blocked in [
        "image/",
        "video/",
        "audio/",
        "application/pdf",
        "application/octet-stream",
        "application/zip",
    ] {
        if content_type.contains(blocked) {
            return Err(format!("İkili (binary) içerik okunamıyor: {content_type}"));
        }
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Yanıt gövdesi okunamadı: {e}"))?
    {
        let remaining = MAX_DOWNLOAD_BYTES.saturating_sub(bytes.len());
        if remaining == 0 {
            break;
        }
        if chunk.len() > remaining {
            bytes.extend_from_slice(&chunk[..remaining]);
            break;
        }
        bytes.extend_from_slice(&chunk);
    }

    let body = String::from_utf8_lossy(&bytes).into_owned();
    Ok((content_type, body))
}

fn truncate_with_suffix(input: &str, max_chars: usize, suffix: &str) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let suffix_len = suffix.chars().count();
    let keep = max_chars.saturating_sub(suffix_len);
    let head: String = input.chars().take(keep).collect();
    format!("{}{suffix}", head.trim_end())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let h1 = (bytes[i + 1] as char).to_digit(16);
                let h2 = (bytes[i + 2] as char).to_digit(16);
                if let (Some(a), Some(b)) = (h1, h2) {
                    out.push(((a << 4) | b) as u8);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        if semi > 12 {
            out.push('&');
            rest = after;
            continue;
        }
        let ent = &after[..semi];
        let decoded = match ent {
            "amp" => Some("&".to_string()),
            "lt" => Some("<".to_string()),
            "gt" => Some(">".to_string()),
            "quot" => Some("\"".to_string()),
            "apos" | "#39" | "#x27" => Some("'".to_string()),
            "nbsp" => Some(" ".to_string()),
            "ndash" => Some("–".to_string()),
            "mdash" => Some("—".to_string()),
            "hellip" => Some("…".to_string()),
            s if s.starts_with("#x") || s.starts_with("#X") => {
                u32::from_str_radix(&s[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string())
            }
            s if s.starts_with('#') => s[1..]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string()),
            _ => None,
        };
        if let Some(ch) = decoded {
            out.push_str(&ch);
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn is_tag_name_boundary(b: Option<u8>) -> bool {
    match b {
        None => true,
        Some(c) => c.is_ascii_whitespace() || c == b'>' || c == b'/',
    }
}

fn find_tag_open(lower: &str, tag: &str, from: usize) -> Option<usize> {
    let needle = format!("<{tag}");
    let bytes = lower.as_bytes();
    let mut pos = from;
    while let Some(rel) = lower[pos..].find(&needle) {
        let abs = pos + rel;
        let next = bytes.get(abs + needle.len()).copied();
        if is_tag_name_boundary(next) {
            return Some(abs);
        }
        pos = abs + needle.len();
    }
    None
}

fn find_tag_close(lower: &str, tag: &str, from: usize) -> Option<usize> {
    let needle = format!("</{tag}");
    let bytes = lower.as_bytes();
    let mut pos = from;
    while let Some(rel) = lower[pos..].find(&needle) {
        let abs = pos + rel;
        let next = bytes.get(abs + needle.len()).copied();
        if is_tag_name_boundary(next) {
            if let Some(gt) = lower[abs..].find('>') {
                return Some(abs + gt + 1);
            }
            return Some(lower.len());
        }
        pos = abs + needle.len();
    }
    None
}

fn strip_html_comments(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn strip_block_tag(html: &str, tag: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut pos = 0;
    while let Some(start) = find_tag_open(&lower, tag, pos) {
        out.push_str(&html[pos..start]);
        let tag_end = match lower[start..].find('>') {
            Some(rel) => start + rel + 1,
            None => return out,
        };
        if let Some(close_end) = find_tag_close(&lower, tag, tag_end) {
            pos = close_end;
        } else {
            return out;
        }
    }
    out.push_str(&html[pos..]);
    out
}

fn strip_tags_inline(fragment: &str) -> String {
    let mut out = String::with_capacity(fragment.len());
    let mut in_tag = false;
    for ch in fragment.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = decode_html_entities(&out);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_attr_value(tag_str: &str, attr_name: &str) -> Option<String> {
    let lower = tag_str.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(attr_name) {
        let abs = pos + rel;
        let prev_ok = abs == 0
            || lower.as_bytes()[abs - 1].is_ascii_whitespace()
            || lower.as_bytes()[abs - 1] == b'<';
        let after_name = &tag_str[abs + attr_name.len()..];
        let trimmed = after_name.trim_start();
        if prev_ok && trimmed.starts_with('=') {
            let val_part = trimmed[1..].trim_start();
            if let Some(quote) = val_part.chars().next().filter(|c| *c == '"' || *c == '\'') {
                let inner = &val_part[1..];
                if let Some(end) = inner.find(quote) {
                    return Some(decode_html_entities(&inner[..end]));
                }
            } else {
                let end = val_part
                    .find(|c: char| c.is_ascii_whitespace() || c == '>')
                    .unwrap_or(val_part.len());
                return Some(decode_html_entities(&val_part[..end]));
            }
        }
        pos = abs + attr_name.len();
    }
    None
}

fn unwrap_ddg_url(raw_href: &str) -> Option<String> {
    let mut href = raw_href.trim().to_string();
    if href.is_empty() {
        return None;
    }
    if href.starts_with("//") {
        href = format!("https:{href}");
    }
    if href.contains("duckduckgo.com/y.js") || href.contains("ad_domain=") {
        return None;
    }
    if href.contains("duckduckgo.com/l/") {
        if let Some(idx) = href.find("uddg=") {
            let rest = &href[idx + 5..];
            let encoded = rest.split('&').next().unwrap_or(rest);
            let decoded = percent_decode(encoded);
            if decoded.starts_with("http://") || decoded.starts_with("https://") {
                return Some(decoded);
            }
        }
        return None;
    }
    if href.starts_with("http://") || href.starts_with("https://") {
        Some(href)
    } else {
        None
    }
}

fn find_next_class_element(html: &str, lower: &str, class_token: &str, from: usize) -> Option<(usize, usize, String, String)> {
    let mut pos = from;
    while let Some(rel) = lower[pos..].find(class_token) {
        let hit = pos + rel;
        let open = lower[..hit].rfind('<')?;
        if lower[open..].starts_with("</") {
            pos = hit + class_token.len();
            continue;
        }
        let open_end_rel = lower[open..].find('>')?;
        let open_end = open + open_end_rel + 1;
        let open_tag = &html[open..open_end];
        let class_val = extract_attr_value(open_tag, "class").unwrap_or_default();
        let has_exact_class = class_val
            .split_whitespace()
            .any(|c| c.eq_ignore_ascii_case(class_token));
        if !has_exact_class {
            pos = hit + class_token.len();
            continue;
        }
        let tag_name: String = open_tag[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if tag_name.is_empty() {
            pos = open_end;
            continue;
        }
        let close_end = find_tag_close(lower, &tag_name, open_end).unwrap_or(html.len());
        let close_start = lower[open_end..close_end]
            .rfind("</")
            .map(|r| open_end + r)
            .unwrap_or(close_end);
        let inner = html[open_end..close_start].to_string();
        let tag_owned = open_tag.to_string();
        return Some((open, close_end, tag_owned, inner));
    }
    None
}

pub fn parse_duckduckgo_html(html: &str, max_results: usize) -> Vec<SearchResult> {
    let cleaned = strip_html_comments(html);
    let lower = cleaned.to_ascii_lowercase();

    let link_class = if lower.contains("result__a") {
        "result__a"
    } else {
        "result-link"
    };
    let snippet_class = if lower.contains("result__snippet") {
        "result__snippet"
    } else {
        "result-snippet"
    };

    let mut link_hits = Vec::new();
    let mut cursor = 0;
    while let Some((start, end, open_tag, inner)) =
        find_next_class_element(&cleaned, &lower, link_class, cursor)
    {
        link_hits.push((start, end, open_tag, inner));
        cursor = end.max(start + 1);
    }

    let mut results = Vec::new();
    for (idx, (_, link_end, open_tag, inner_title)) in link_hits.iter().enumerate() {
        if results.len() >= max_results {
            break;
        }
        let raw_href = extract_attr_value(open_tag, "href").unwrap_or_default();
        let Some(url) = unwrap_ddg_url(&raw_href) else {
            continue;
        };
        let title = strip_tags_inline(inner_title);
        if title.is_empty() {
            continue;
        }
        let next_link_start = link_hits
            .get(idx + 1)
            .map(|(s, _, _, _)| *s)
            .unwrap_or(cleaned.len());
        let snippet = find_next_class_element(&cleaned, &lower, snippet_class, *link_end)
            .filter(|(s, _, _, _)| *s < next_link_start)
            .map(|(_, _, _, sn_inner)| strip_tags_inline(&sn_inner))
            .unwrap_or_default();

        results.push(SearchResult {
            title,
            url,
            snippet,
        });
    }
    results
}

fn format_search_results(results: &[SearchResult]) -> String {
    if results.is_empty() {
        return "Arama sonucu bulunamadı.".to_string();
    }
    let mut lines = Vec::new();
    for (idx, r) in results.iter().enumerate() {
        let mut entry = format!("{}. {}\n   {}", idx + 1, r.title, r.url);
        if !r.snippet.is_empty() {
            let short_snippet = truncate_with_suffix(&r.snippet, 160, "…");
            entry.push_str(&format!("\n   {short_snippet}"));
        }
        lines.push(entry);
    }
    truncate_with_suffix(&lines.join("\n"), MAX_SEARCH_OUTPUT_CHARS, "\n…")
}

pub fn extract_readable_html(html: &str, max_chars: usize) -> String {
    let no_comments = strip_html_comments(html);
    let title = {
        let lower = no_comments.to_ascii_lowercase();
        find_tag_open(&lower, "title", 0).and_then(|start| {
            let tag_end = lower[start..].find('>')? + start + 1;
            let close_end = find_tag_close(&lower, "title", tag_end)?;
            let close_start = lower[tag_end..close_end].rfind("</")? + tag_end;
            let t = strip_tags_inline(&no_comments[tag_end..close_start]);
            if t.is_empty() { None } else { Some(t) }
        })
    };

    let mut clean = no_comments;
    for tag in ["script", "style", "svg", "nav", "noscript", "template"] {
        clean = strip_block_tag(&clean, tag);
    }

    let mut text = String::with_capacity(clean.len() / 2);
    if let Some(t) = title {
        text.push_str("Başlık: ");
        text.push_str(&t);
        text.push('\n');
    }

    let bytes = clean.as_bytes();
    let mut i = 0;
    while i < clean.len() {
        if bytes[i] == b'<' {
            let Some(gt_rel) = clean[i..].find('>') else {
                break;
            };
            let tag_raw = &clean[i + 1..i + gt_rel];
            let trimmed = tag_raw.trim();
            let is_closing = trimmed.starts_with('/');
            let name_src = if is_closing { &trimmed[1..] } else { trimmed };
            let tag_name: String = name_src
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();

            match (is_closing, tag_name.as_str()) {
                (false, "h1") => text.push_str("\n# "),
                (false, "h2" | "h3" | "h4" | "h5" | "h6") => text.push_str("\n## "),
                (false, "li") => text.push_str("\n- "),
                (false, "br") => text.push('\n'),
                (
                    true,
                    "p" | "div" | "li" | "tr" | "section" | "article" | "blockquote" | "h1"
                    | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "footer" | "pre",
                ) => text.push('\n'),
                (false, "td" | "th") => text.push(' '),
                _ => {}
            }
            i += gt_rel + 1;
        } else {
            let next_lt = clean[i..].find('<').map(|r| i + r).unwrap_or(clean.len());
            text.push_str(&clean[i..next_lt]);
            i = next_lt;
        }
    }

    let decoded = decode_html_entities(&text);
    let mut lines = Vec::new();
    for line in decoded.lines() {
        let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() && collapsed != "-" && collapsed != "#" && collapsed != "##" {
            lines.push(collapsed);
        }
    }
    let joined = lines.join("\n");
    truncate_with_suffix(&joined, max_chars, "\n... (içerik kısaltıldı)")
}

async fn web_search_with_base(
    query: &str,
    base_url: &str,
    enforce_public: bool,
) -> Result<String, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err("Arama sorgusu boş olamaz.".to_string());
    }
    let full_url = format!("{base_url}{}", percent_encode_query(trimmed));
    let parsed = if enforce_public {
        let u = validate_public_url(&full_url)?;
        validate_public_url_dns(&u).await?;
        u
    } else {
        Url::parse(&full_url).map_err(|e| format!("Geçersiz URL: {e}"))?
    };

    let (_, body) = fetch_body_limited(parsed, enforce_public).await?;
    let results = parse_duckduckgo_html(&body, MAX_SEARCH_RESULTS);
    Ok(format_search_results(&results))
}

pub async fn web_search(query: &str) -> Result<String, String> {
    web_search_with_base(query, DUCKDUCKGO_HTML_BASE, true).await
}

async fn web_fetch_internal(url: &str, enforce_public: bool) -> Result<String, String> {
    let parsed = if enforce_public {
        let u = validate_public_url(url)?;
        validate_public_url_dns(&u).await?;
        u
    } else {
        Url::parse(url.trim()).map_err(|e| format!("Geçersiz URL: {e}"))?
    };

    let (content_type, body) = fetch_body_limited(parsed, enforce_public).await?;
    if content_type.contains("text/plain") || content_type.contains("application/json") {
        let normalized = body
            .lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        return Ok(truncate_with_suffix(
            &normalized,
            MAX_FETCH_OUTPUT_CHARS,
            "\n... (içerik kısaltıldı)",
        ));
    }
    Ok(extract_readable_html(&body, MAX_FETCH_OUTPUT_CHARS))
}

pub async fn web_fetch(url: &str) -> Result<String, String> {
    web_fetch_internal(url, true).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn validates_public_urls_and_rejects_local_private_addresses() {
        assert!(validate_public_url("https://example.com/haberler").is_ok());
        assert!(validate_public_url("http://93.184.216.34/page").is_ok());

        for bad in [
            "",
            "file:///etc/passwd",
            "ftp://example.com/a",
            "http://localhost:8080/admin",
            "http://sub.localhost/test",
            "http://router.local/",
            "http://api.internal/v1",
            "http://nas.lan/",
            "http://box.home.arpa/",
            "http://127.0.0.1/",
            "http://10.0.0.1/",
            "http://172.16.5.10/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:192.168.0.5]/",
        ] {
            assert!(
                validate_public_url(bad).is_err(),
                "expected URL to be rejected: {bad}"
            );
        }
    }

    #[test]
    fn parses_duckduckgo_html_unwraps_uddg_and_skips_ads() {
        let html = r#"
        <html><body>
          <div class="result">
            <a class="result__a" href="https://duckduckgo.com/y.js?ad_domain=ads.example">Reklam</a>
            <a class="result__snippet">Bu reklam atlanmalı.</a>
          </div>
          <div class="result">
            <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Frust-lang.org%2Ftr&amp;rut=abc">Rust &amp; Programlama</a>
            <a class="result__snippet">Hızlı, güvenli sistem dili &quot;Rust&quot; — İstanbul &amp; dünya.</a>
          </div>
          <div class="result">
            <a class="result__a" href="https://example.org/haber">İkinci Sonuç</a>
            <div class="result__snippet">Kısa özet metni burada.</div>
          </div>
        </body></html>"#;

        let results = parse_duckduckgo_html(html, MAX_SEARCH_RESULTS);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "Rust & Programlama");
        assert_eq!(results[0].url, "https://rust-lang.org/tr");
        assert!(results[0].snippet.contains("\"Rust\""));
        assert!(results[0].snippet.contains("İstanbul"));
        assert_eq!(results[1].title, "İkinci Sonuç");
        assert_eq!(results[1].url, "https://example.org/haber");
        assert_eq!(results[1].snippet, "Kısa özet metni burada.");

        let formatted = format_search_results(&results);
        assert!(formatted.contains("1. Rust & Programlama"));
        assert!(formatted.contains("https://rust-lang.org/tr"));
        assert!(!formatted.contains("Reklam"));
        assert!(formatted.chars().count() <= MAX_SEARCH_OUTPUT_CHARS);
    }

    #[test]
    fn extracts_readable_html_stripping_script_style_svg_nav() {
        let html = r#"
        <html>
          <head>
            <title>En İyi Yazılar</title>
            <style>.hidden { display: none; }</style>
            <script>console.log("secret js");</script>
          </head>
          <body>
            <!-- yorum satırı -->
            <nav><a href="/">Menü Öğesi</a><a href="/hakkimizda">Hakkımızda</a></nav>
            <navigation><h1>Özel Bölüm</h1></navigation>
            <svg><path d="M0 0 L10 10" />SVG_NOISE</svg>
            <main>
              <p>Türkiye&apos;de geliştiriciler için özet bilgi.</p>
              <ul>
                <li>Birinci madde</li>
                <li>İkinci madde</li>
              </ul>
            </main>
          </body>
        </html>"#;

        let extracted = extract_readable_html(html, MAX_FETCH_OUTPUT_CHARS);
        assert!(extracted.contains("Başlık: En İyi Yazılar"), "got: {extracted}");
        assert!(extracted.contains("# Özel Bölüm"), "got: {extracted}");
        assert!(extracted.contains("Türkiye'de geliştiriciler"), "got: {extracted}");
        assert!(extracted.contains("- Birinci madde"), "got: {extracted}");
        assert!(!extracted.contains("secret js"));
        assert!(!extracted.contains("display: none"));
        assert!(!extracted.contains("Menü Öğesi"));
        assert!(!extracted.contains("SVG_NOISE"));
        assert!(!extracted.contains("yorum satırı"));
    }

    #[tokio::test]
    async fn mock_http_search_and_fetch_round_trip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for i in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let req_low = req.to_ascii_lowercase();
                assert!(req_low.contains("user-agent: mozilla/5.0 (linux; android 14"));
                assert!(req_low.contains("accept-encoding: identity"));

                let body = if i == 0 {
                    assert!(req.contains("GET /html/?q=rust%20android"));
                    r#"<div class="result"><a class="result__a" href="https://example.com/r">Rust Android</a><a class="result__snippet">Harika rehber.</a></div>"#
                } else {
                    assert!(req.contains("GET /page"));
                    r#"<html><head><title>Test Sayfa</title></head><body><script>bad()</script><h1>Merhaba</h1><p>İçerik burada.</p></body></html>"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let search_out = web_search_with_base(
            "rust android",
            &format!("http://{addr}/html/?q="),
            false,
        )
        .await
        .unwrap();
        assert!(search_out.contains("Rust Android"));
        assert!(search_out.contains("https://example.com/r"));

        let fetch_out = web_fetch_internal(&format!("http://{addr}/page"), false)
            .await
            .unwrap();
        assert!(fetch_out.contains("Başlık: Test Sayfa"));
        assert!(fetch_out.contains("# Merhaba"));
        assert!(fetch_out.contains("İçerik burada."));
        assert!(!fetch_out.contains("bad()"));

        server.await.unwrap();
    }
}
