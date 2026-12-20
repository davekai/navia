//! a web page's own icon, read from the `<link rel="icon">` and `apple-touch-icon` tags in its head, or its `og:image`.

use reqwest::Url;

/// pixels assumed for an icon that doesn't give its size.
const TOUCH_ICON_PX: u32 = 180;
const PLAIN_ICON_PX: u32 = 32;
/// icons smaller than this rank after the page's `og:image`.
const GOOD_ICON_PX: u32 = 128;

/// the page's icons, largest first, with its `og:image` before any small one, then the usual places on its host. svg is
/// left out, since it can't be decoded.
pub fn icon_candidates(html: &str, page: &Url) -> Vec<Url> {
    let mut found: Vec<(u32, Url)> = Vec::new();
    for tag in head_tags(html, "link") {
        let attr = |name: &str| attribute(tag, name);
        let Some(rel) = attr("rel").map(|r| r.to_ascii_lowercase()) else { continue };
        let words: Vec<&str> = rel.split_whitespace().collect();
        let touch = words.iter().any(|w| w.starts_with("apple-touch-icon"));
        if !touch && !words.contains(&"icon") {
            continue;
        }
        let Some(href) = attr("href").map(|h| decode_entities(&h)) else { continue };
        let Ok(url) = page.join(href.trim()) else { continue };
        let svg = attr("type").is_some_and(|t| t.contains("svg")) || url.path().to_ascii_lowercase().ends_with(".svg");
        if svg || !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let px = attr("sizes").and_then(|s| largest_size(&s)).unwrap_or(if touch { TOUCH_ICON_PX } else { PLAIN_ICON_PX });
        found.push((px, url));
    }
    if let Some(url) = og_image(html, page) {
        found.push((GOOD_ICON_PX, url));
    }
    // stable, so the og:image stays after the icons as large as it ranks.
    found.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out: Vec<Url> = Vec::new();
    for url in found.into_iter().map(|(_, u)| u).chain(["/apple-touch-icon.png", "/favicon.ico"].iter().filter_map(|p| page.join(p).ok())) {
        if !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

/// the page's `og:image`, when it's a picture this can decode.
fn og_image(html: &str, page: &Url) -> Option<Url> {
    let tag = head_tags(html, "meta").find(|tag| attribute(tag, "property").or_else(|| attribute(tag, "name")).is_some_and(|p| p.eq_ignore_ascii_case("og:image")))?;
    let url = page.join(decode_entities(&attribute(tag, "content")?).trim()).ok()?;
    (matches!(url.scheme(), "http" | "https") && !url.path().to_ascii_lowercase().ends_with(".svg")).then_some(url)
}

/// every `<name …>` tag before the body, as its inside text.
fn head_tags<'a>(html: &'a str, name: &'static str) -> impl Iterator<Item = &'a str> {
    let head = html.find("<body").or_else(|| html.find("<BODY")).map_or(html, |end| &html[..end]);
    head.match_indices('<').filter_map(move |(at, _)| {
        let rest = &head[at + 1..];
        let found = rest.get(..name.len())?;
        if !found.eq_ignore_ascii_case(name) || !rest[name.len()..].starts_with(|c: char| c.is_whitespace()) {
            return None;
        }
        Some(&rest[name.len()..rest.find('>')?])
    })
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let at = from + found;
        from = at + name.len();
        let before = lower[..at].chars().next_back();
        if before.is_some_and(|c| !c.is_whitespace()) {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(value) = rest.strip_prefix('=') else { continue };
        let value = value.trim_start();
        return Some(match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split(q).next().unwrap_or("").to_string(),
            _ => value.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_string(),
        });
    }
    None
}

fn largest_size(sizes: &str) -> Option<u32> {
    sizes.split_whitespace().filter_map(|s| s.to_ascii_lowercase().split_once('x').and_then(|(w, _)| w.parse().ok())).max()
}

fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&").replace("&#38;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_come_largest_first_then_the_usual_places() {
        let page = Url::parse("https://radio.example/live/").unwrap();
        let html = r#"<html><head>
            <link rel="icon" type="image/png" sizes="32x32" href="/i32.png">
            <link rel="mask-icon" href="/mask.svg">
            <LINK REL="apple-touch-icon" HREF="touch.png">
            <link href='https://cdn.example/i192.png?a=1&amp;b=2' sizes="192x192 96x96" rel="shortcut icon"/>
            <link rel="icon" href="/logo.svg">
            <link rel="stylesheet" href="/s.css">
            </head><body><link rel="icon" sizes="512x512" href="/late.png"></body></html>"#;
        let urls: Vec<String> = icon_candidates(html, &page).iter().map(Url::to_string).collect();
        assert_eq!(urls, [
            "https://cdn.example/i192.png?a=1&b=2",
            "https://radio.example/live/touch.png",
            "https://radio.example/i32.png",
            "https://radio.example/apple-touch-icon.png",
            "https://radio.example/favicon.ico",
        ]);
    }

    #[test]
    fn the_og_image_comes_before_small_icons_only() {
        let page = Url::parse("https://radio.example/").unwrap();
        let html = r#"<head>
            <meta property="og:image" content="https://radio.example/logo.png" />
            <link rel="icon" href="/favicon-96.png" sizes="96x96">
            <link rel="icon" href="/icon-192.png" sizes="192x192">
            </head>"#;
        let urls: Vec<String> = icon_candidates(html, &page).iter().map(Url::to_string).collect();
        assert_eq!(urls, [
            "https://radio.example/icon-192.png",
            "https://radio.example/logo.png",
            "https://radio.example/favicon-96.png",
            "https://radio.example/apple-touch-icon.png",
            "https://radio.example/favicon.ico",
        ]);
    }

    #[test]
    fn a_page_without_icon_tags_falls_back_to_its_host() {
        let page = Url::parse("http://radio.example/a/b").unwrap();
        let urls: Vec<String> = icon_candidates("<html></html>", &page).iter().map(Url::to_string).collect();
        assert_eq!(urls, ["http://radio.example/apple-touch-icon.png", "http://radio.example/favicon.ico"]);
    }
}
