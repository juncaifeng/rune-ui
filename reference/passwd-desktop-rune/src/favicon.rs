//! 站点 favicon：拉取、缓存、解码为 RGBA（Rune 的 `Pixels`）。
//!
//! 设计约束：
//! - 只认站点自己的图标（HTML `<link rel="icon">` → 根目录 `/favicon.ico`），不经过第三方图标服务，
//!   避免把用户访问的站点泄露给外部服务。
//! - 拉取失败、格式不支持（SVG/AVIF 等）时一律返回 `None`，UI 回落到首字母占位。
//! - 原始字节缓存在 vault 同目录的 `favicons/<host>.bin`，离线也能复用。

use std::path::{Path, PathBuf};
use std::time::Duration;

/// 从 URL 提取缓存键（host，去掉端口与用户信息）。
pub fn host_key(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split(['/', '#', '?']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = host.split(':').next()?.trim().to_ascii_lowercase();
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    // 只允许作为文件名的安全字符。
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return None;
    }
    Some(host)
}

/// 缓存目录：vault.db 同级的 `favicons/`。
pub fn dir(vault_path: &Path) -> PathBuf {
    vault_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("favicons")
}

pub fn cached(dir: &Path, key: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(dir.join(format!("{key}.bin"))).ok()?;
    if bytes.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

pub fn store(dir: &Path, key: &str, bytes: &[u8]) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(format!("{key}.bin")), bytes);
}

/// 把图标字节解码成 `(width, height, RGBA8)`。支持 PNG 与 ICO（含内嵌 PNG / 32/24 位 BMP）。
pub fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return rune::image::png_rgba_bytes(bytes);
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return decode_ico(bytes);
    }
    None
}

/// 拉取 favicon：先解析首页的 icon 链接，再试根目录 favicon.ico。
pub fn fetch(key: &str) -> Option<Vec<u8>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(6))
        .connect_timeout(Duration::from_secs(4))
        .user_agent("Mozilla/5.0 (compatible; PasswdDesktop/0.1)")
        .build()
        .ok()?;
    const LIMIT: u64 = 512 * 1024;

    let base = format!("https://{key}");
    let mut candidates = Vec::new();
    if let Ok(resp) = client.get(&base).send() {
        let ok = resp.status().is_success();
        let small = resp.content_length().map_or(true, |n| n <= LIMIT);
        if ok && small {
            if let Ok(html) = resp.text() {
                candidates.extend(icon_links(&html, &base));
            }
        }
    }
    candidates.push(format!("{base}/favicon.ico"));

    for href in candidates {
        let Ok(resp) = client.get(&href).send() else { continue };
        if !resp.status().is_success() {
            continue;
        }
        if resp.content_length().map_or(false, |n| n > LIMIT) {
            continue;
        }
        let Ok(bytes) = resp.bytes() else { continue };
        if bytes.len() > LIMIT as usize {
            continue;
        }
        let bytes = bytes.to_vec();
        if decode(&bytes).is_some() {
            return Some(bytes);
        }
    }
    None
}

/// 从首页 HTML 里挑 `<link rel="...icon...">` 的 href，按出现顺序返回绝对 URL。
fn icon_links(html: &str, base: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    for chunk in lower.split("<link").skip(1) {
        let Some(tag) = chunk.split('>').next() else { continue };
        if !tag.contains("icon") {
            continue;
        }
        let Some(href) = attr(tag, "href") else { continue };
        let href = href.trim();
        if href.is_empty() || href.starts_with("data:") {
            continue;
        }
        let abs = if href.starts_with("http://") || href.starts_with("https://") {
            href.to_string()
        } else if let Some(rest) = href.strip_prefix("//") {
            format!("https://{rest}")
        } else if href.starts_with('/') {
            format!("{base}{href}")
        } else {
            format!("{base}/{href}")
        };
        out.push(abs);
    }
    // 大尺寸优先：常见命名里 32/64/128/180/192/512 的图标更清晰。
    out.sort_by_key(|u| {
        let digits: String = u.chars().filter(|c| c.is_ascii_digit()).collect();
        std::cmp::Reverse(digits.parse::<u32>().unwrap_or(0))
    });
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let pat = format!("{name}=");
    let start = tag.find(&pat)? + pat.len();
    let rest = &tag[start..];
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let end = rest[1..].find(quote)? + 1;
        Some(rest[1..end].to_string())
    } else {
        Some(rest.split_whitespace().next()?.to_string())
    }
}

fn decode_ico(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let mut best: Option<(u32, u32, &[u8])> = None;
    for i in 0..count {
        let off = 6 + i * 16;
        if bytes.len() < off + 16 {
            break;
        }
        let w = if bytes[off] == 0 {
            256
        } else {
            bytes[off] as u32
        };
        let h = if bytes[off + 1] == 0 {
            256
        } else {
            bytes[off + 1] as u32
        };
        let size =
            u32::from_le_bytes([bytes[off + 8], bytes[off + 9], bytes[off + 10], bytes[off + 11]])
                as usize;
        let data_off =
            u32::from_le_bytes([bytes[off + 12], bytes[off + 13], bytes[off + 14], bytes[off + 15]])
                as usize;
        if size == 0 || data_off.saturating_add(size) > bytes.len() {
            continue;
        }
        if best.map_or(true, |(bw, bh, _)| w * h > bw * bh) {
            best = Some((w, h, &bytes[data_off..data_off + size]));
        }
    }
    let (w, h, data) = best?;
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return rune::image::png_rgba_bytes(data);
    }
    decode_ico_bmp(data, w, h)
}

/// ICO 里的 BMP 条目：BITMAPINFOHEADER + 自底向上的 BGR(A) 行。
fn decode_ico_bmp(data: &[u8], w: u32, h: u32) -> Option<(u32, u32, Vec<u8>)> {
    if data.len() < 40 || w == 0 || h == 0 || w > 1024 || h > 1024 {
        return None;
    }
    let header = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
    let bpp = u16::from_le_bytes([data[14], data[15]]) as usize;
    if header < 40 || data.len() < header || (bpp != 32 && bpp != 24) {
        return None;
    }
    let stride = ((w as usize * bpp + 31) / 32) * 4;
    if data.len() < header + stride * h as usize {
        return None;
    }
    let mut rgba = vec![0u8; (w as usize * h as usize) * 4];
    let mut any_alpha = false;
    for y in 0..h as usize {
        let src = header + (h as usize - 1 - y) * stride;
        for x in 0..w as usize {
            let i = src + x * (bpp / 8);
            let (b, g, r) = (data[i], data[i + 1], data[i + 2]);
            let a = if bpp == 32 { data[i + 3] } else { 255 };
            any_alpha |= a != 0;
            let o = (y * w as usize + x) * 4;
            rgba[o] = r;
            rgba[o + 1] = g;
            rgba[o + 2] = b;
            rgba[o + 3] = a;
        }
    }
    // 有些 ICO 的 alpha 全为 0，此时视为不透明。
    if bpp == 32 && !any_alpha {
        for px in rgba.chunks_mut(4) {
            px[3] = 255;
        }
    }
    Some((w, h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_key_normalizes() {
        assert_eq!(host_key("https://GitHub.com/a/b?c=1").as_deref(), Some("github.com"));
        assert_eq!(host_key("https://user:pw@example.com:8443/x").as_deref(), Some("example.com"));
        assert_eq!(host_key("not a url"), None);
        assert_eq!(host_key("https://localhost/"), None);
    }

    #[test]
    fn icon_links_resolves_and_prefers_big() {
        let html = r#"<html><head>
            <link rel="icon" href="/small-16.png">
            <link rel="apple-touch-icon" sizes="180x180" href="touch-180.png">
            <link rel="shortcut icon" href="//cdn.example.com/favicon-32.png">
        </head></html>"#;
        let links = icon_links(html, "https://example.com");
        assert!(links.contains(&"https://example.com/small-16.png".to_string()));
        assert!(links.contains(&"https://example.com/touch-180.png".to_string()));
        assert!(links.contains(&"https://cdn.example.com/favicon-32.png".to_string()));
        assert_eq!(links.first().map(String::as_str), Some("https://example.com/touch-180.png"));
    }

    #[test]
    fn decodes_png_and_rejects_garbage() {
        // 仓库里的 32x32 测试图标（CI 也用它种缓存）。
        let png = include_bytes!("../assets/favicon-demo.png");
        let (w, h, px) = decode(png).expect("png");
        assert_eq!((w, h), (32, 32));
        assert_eq!(px.len(), 32 * 32 * 4);
        assert!(decode(b"not an image").is_none());
    }
}
