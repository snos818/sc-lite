use std::collections::HashMap;
use std::io::Read;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Response, Server, StatusCode};

const BIND: &str = "127.0.0.1:8080";
const SC_WEB: &str = "https://soundcloud.com";
const SC_API: &str = "https://api-v2.soundcloud.com";

#[derive(Clone)]
struct ClientIdCache {
    id: String,
    fetched_at: Instant,
}

static CLIENT_ID: OnceLock<Mutex<Option<ClientIdCache>>> = OnceLock::new();

fn cid_store() -> &'static Mutex<Option<ClientIdCache>> {
    CLIENT_ID.get_or_init(|| Mutex::new(None))
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => {
                out.push('%');
                out.push_str(&format!("{:02X}", b));
            }
        }
    }
    out
}

fn http_get(url: &str) -> Result<String, String> {
    let out = Command::new("curl")
        .args([
            "-sS",
            "-L",
            "--max-time", "15",
            "-A", "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0",
            "-H", "Accept: text/html,application/json,*/*",
            url,
        ])
        .output()
        .map_err(|e| format!("curl failed to start: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("curl error: {}", err.trim()));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("utf8 error: {e}"))
}

fn http_get_json(url: &str) -> Result<serde_json::Value, String> {
    let body = http_get(url)?;
    serde_json::from_str(&body).map_err(|e| {
        format!("json parse failed: {e}; body: {}", &body.chars().take(200).collect::<String>())
    })
}

fn extract_client_id() -> Result<String, String> {
    let home = http_get(SC_WEB)?;
    let mut scripts: Vec<String> = Vec::new();
    let mut rest = home.as_str();
    while let Some(pos) = rest.find("<script") {
        rest = &rest[pos..];
        if let Some(src_pos) = rest.find("src=\"") {
            let after = &rest[src_pos + 5..];
            if let Some(end) = after.find('"') {
                let src = &after[..end];
                if src.contains("sndcdn.com/assets/") && src.ends_with(".js") {
                    scripts.push(src.to_string());
                }
                rest = &after[end..];
            } else {
                break;
            }
        } else if let Some(end) = rest.find('>') {
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    for src in scripts.iter().rev() {
        if let Ok(js) = http_get(src) {
            if let Some(id) = find_client_id_in(&js) {
                return Ok(id);
            }
        }
    }
    if let Some(id) = find_client_id_in(&home) {
        return Ok(id);
    }
    Err("could not extract SoundCloud client_id".to_string())
}

fn find_client_id_in(s: &str) -> Option<String> {
    for needle in ["client_id\":\"", "client_id:\""] {
        let mut from = 0;
        while let Some(pos) = s[from..].find(needle) {
            let start = from + pos + needle.len();
            let tail = &s[start..];
            let id: String = tail.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
            if id.len() >= 20 {
                return Some(id);
            }
            from = start;
        }
    }
    let needle = "client_id=";
    let mut from = 0;
    while let Some(pos) = s[from..].find(needle) {
        let start = from + pos + needle.len();
        let tail = &s[start..];
        let id: String = tail.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
        if id.len() >= 20 {
            return Some(id);
        }
        from = start;
    }
    None
}

fn get_client_id(force: bool) -> Result<String, String> {
    {
        let guard = cid_store().lock().map_err(|_| "lock poisoned")?;
        if !force {
            if let Some(c) = guard.as_ref() {
                if c.fetched_at.elapsed() < Duration::from_secs(30 * 60) {
                    return Ok(c.id.clone());
                }
            }
        }
    }
    let id = extract_client_id()?;
    let mut guard = cid_store().lock().map_err(|_| "lock poisoned")?;
    *guard = Some(ClientIdCache { id: id.clone(), fetched_at: Instant::now() });
    Ok(id)
}

fn pick_artwork(t: &serde_json::Value) -> String {
    let a = t.get("artwork_url").and_then(|v| v.as_str()).unwrap_or("");
    if !a.is_empty() {
        return a.replace("-large.", "-t300x300.");
    }
    t.get("user")
        .and_then(|u| u.get("avatar_url"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .replace("-large.", "-t300x300.")
}

fn pick_transcoding(t: &serde_json::Value) -> String {
    let trans = t.get("media").and_then(|m| m.get("transcodings")).and_then(|v| v.as_array());
    let Some(list) = trans else { return String::new(); };
    let mut hls = String::new();
    for item in list {
        let protocol = item.get("format").and_then(|f| f.get("protocol")).and_then(|v| v.as_str()).unwrap_or("");
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
        if url.is_empty() { continue; }
        if protocol == "progressive" {
            return url.to_string();
        }
        if protocol == "hls" && hls.is_empty() {
            hls = url.to_string();
        }
    }
    hls
}

fn normalize_track(t: &serde_json::Value) -> Option<serde_json::Value> {
    let id = t.get("id").and_then(|v| v.as_u64())?;
    let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("Untitled");
    let artist = t.get("user").and_then(|u| u.get("username")).and_then(|v| v.as_str()).unwrap_or("Unknown");
    let artwork = pick_artwork(t);
    let duration_ms = t.get("duration").and_then(|v| v.as_u64()).unwrap_or(0);
    let permalink_url = t.get("permalink_url").and_then(|v| v.as_str()).unwrap_or("");
    let stream_transcoding = pick_transcoding(t);
    Some(serde_json::json!({
        "id": id,
        "title": title,
        "artist": artist,
        "artwork": artwork,
        "duration_ms": duration_ms,
        "permalink_url": permalink_url,
        "stream_transcoding": stream_transcoding
    }))
}

fn normalize_tracks_from_collection(v: &serde_json::Value) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    let arr = if let Some(a) = v.get("collection").and_then(|c| c.as_array()) {
        a.clone()
    } else if let Some(a) = v.as_array() {
        a.clone()
    } else {
        return out;
    };
    for item in &arr {
        let track = item.get("track").unwrap_or(item);
        if let Some(t) = normalize_track(track) {
            if !t.get("stream_transcoding").and_then(|x| x.as_str()).unwrap_or("").is_empty() {
                out.push(t);
            }
        }
    }
    out
}

fn with_fresh_client_id<F>(mut f: F) -> Result<serde_json::Value, String>
where
    F: FnMut(&str) -> Result<serde_json::Value, String>,
{
    let cid = get_client_id(false)?;
    match f(&cid) {
        Ok(v) => Ok(v),
        Err(e) => {
            if e.contains("401") || e.contains("403") {
                let cid2 = get_client_id(true)?;
                f(&cid2)
            } else {
                Err(e)
            }
        }
    }
}

fn api_search(q: &str, limit: usize) -> Result<serde_json::Value, String> {
    let v = with_fresh_client_id(|cid| {
        let url = format!(
            "{}/search/tracks?q={}&client_id={}&limit={}&offset=0&linked_partitioning=1",
            SC_API, url_encode(q), url_encode(cid), limit
        );
        http_get_json(&url)
    })?;
    let tracks = normalize_tracks_from_collection(&v);
    Ok(serde_json::json!({ "tracks": tracks }))
}

fn api_charts() -> Result<serde_json::Value, String> {
    let v = with_fresh_client_id(|cid| {
        let url = format!(
            "{}/charts?kind=top&genre=soundcloud%3Agenres%3Aall-music&client_id={}&limit=20&offset=0&linked_partitioning=1",
            SC_API, url_encode(cid)
        );
        http_get_json(&url)
    })?;
    let tracks = normalize_tracks_from_collection(&v);
    Ok(serde_json::json!({ "tracks": tracks }))
}

fn api_resolve(input_url: &str) -> Result<serde_json::Value, String> {
    let v = with_fresh_client_id(|cid| {
        let url = format!("{}/resolve?url={}&client_id={}", SC_API, url_encode(input_url), url_encode(cid));
        http_get_json(&url)
    })?;
    let kind = v.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    match kind {
        "track" => {
            let tracks = normalize_track(&v).into_iter().collect::<Vec<_>>();
            Ok(serde_json::json!({ "kind": "track", "tracks": tracks }))
        }
        "playlist" => {
            let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("Playlist");
            let tracks = normalize_tracks_from_collection(&serde_json::json!({
                "collection": v.get("tracks").and_then(|t| t.as_array()).cloned().unwrap_or_default()
            }));
            Ok(serde_json::json!({ "kind": "playlist", "title": title, "tracks": tracks }))
        }
        "user" => {
            let user_id = v.get("id").and_then(|x| x.as_u64()).ok_or("user id missing")?;
            let tv = with_fresh_client_id(|cid| {
                let turl = format!("{}/users/{}/tracks?client_id={}&limit=30&linked_partitioning=1", SC_API, user_id, url_encode(cid));
                http_get_json(&turl)
            })?;
            let tracks = normalize_tracks_from_collection(&tv);
            let name = v.get("username").and_then(|x| x.as_str()).unwrap_or("User");
            Ok(serde_json::json!({ "kind": "user", "title": name, "tracks": tracks }))
        }
        _ => {
            if v.get("tracks").is_some() {
                let tracks = normalize_tracks_from_collection(&serde_json::json!({
                    "collection": v.get("tracks").and_then(|t| t.as_array()).cloned().unwrap_or_default()
                }));
                return Ok(serde_json::json!({ "kind": kind, "tracks": tracks }));
            }
            Err(format!("unsupported SoundCloud URL type: {}", if kind.is_empty() { "unknown" } else { kind }))
        }
    }
}

fn api_stream(transcoding_url: &str) -> Result<serde_json::Value, String> {
    if transcoding_url.is_empty() {
        return Err("missing transcoding url".to_string());
    }
    if !transcoding_url.starts_with("https://api-v2.soundcloud.com/") && !transcoding_url.starts_with("https://api.soundcloud.com/") {
        return Err("invalid transcoding url".to_string());
    }
    let v = with_fresh_client_id(|cid| {
        let sep = if transcoding_url.contains('?') { "&" } else { "?" };
        let url = format!("{}{}client_id={}", transcoding_url, sep, url_encode(cid));
        http_get_json(&url)
    })?;
    let stream_url = v.get("url").and_then(|x| x.as_str()).ok_or("no stream url in response")?;
    Ok(serde_json::json!({ "url": stream_url }))
}

fn parse_query(url: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let q = url.splitn(2, '?').nth(1).unwrap_or("");
    for pair in q.split('&') {
        if pair.is_empty() { continue; }
        let mut it = pair.splitn(2, '=');
        let k = it.next().unwrap_or("");
        let v = it.next().unwrap_or("");
        map.insert(url_decode(k), url_decode(v));
    }
    map
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => { out.push(b' '); i += 1; }
            b => { out.push(b); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn json_response(status: u16, body: serde_json::Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let data = serde_json::to_vec(&body).unwrap_or_else(|_| b"{\"error\":\"serialization failed\"}".to_vec());
    let mut resp = Response::from_data(data).with_status_code(StatusCode(status));
    if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], &b"application/json; charset=utf-8"[..]) {
        resp = resp.with_header(h);
    }
    if let Ok(h) = Header::from_bytes(&b"Access-Control-Allow-Origin"[..], &b"*"[..]) {
        resp = resp.with_header(h);
    }
    resp
}

fn html_response(html: &'static str) -> Response<std::io::Cursor<Vec<u8>>> {
    let mut resp = Response::from_data(html.as_bytes().to_vec()).with_status_code(StatusCode(200));
    if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..]) {
        resp = resp.with_header(h);
    }
    resp
}

fn not_found() -> Response<std::io::Cursor<Vec<u8>>> {
    json_response(404, serde_json::json!({"error":"not found"}))
}

fn handle_api(path: &str, full_url: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let params = parse_query(full_url);
    let result = match path {
        "/api/search" => {
            let q = params.get("q").cloned().unwrap_or_default();
            if q.trim().is_empty() {
                Err("missing q parameter".to_string())
            } else {
                let limit = params.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(20).min(50);
                api_search(&q, limit)
            }
        }
        "/api/resolve" => {
            let url = params.get("url").cloned().unwrap_or_default();
            if url.trim().is_empty() { Err("missing url parameter".to_string()) } else { api_resolve(&url) }
        }
        "/api/stream" => {
            let url = params.get("url").cloned().unwrap_or_default();
            api_stream(&url)
        }
        "/api/charts" => api_charts(),
        "/api/health" => Ok(serde_json::json!({"ok": true})),
        _ => Err("__not_found__".to_string()),
    };
    match result {
        Ok(v) => json_response(200, v),
        Err(e) if e == "__not_found__" => not_found(),
        Err(e) => json_response(500, serde_json::json!({"error": e})),
    }
}

const INDEX_HTML: &str = include_str!("../static/index.html");

fn main() {
    let bind = std::env::var("SC_LITE_BIND").unwrap_or_else(|_| BIND.to_string());
    let server = Server::http(&bind).unwrap_or_else(|e| {
        eprintln!("Failed to bind {}: {}", bind, e);
        std::process::exit(1);
    });
    println!("sc-lite running on http://{}", bind);
    println!("Open it in your browser. Press Ctrl+C to stop.");
    for request in server.incoming_requests() {
        let url = request.url().to_string();
        let path = url.split('?').next().unwrap_or("/").to_string();
        let method = request.method().clone();
        let response = match (&method, path.as_str()) {
            (&Method::Get, "/") | (&Method::Get, "/index.html") => html_response(INDEX_HTML),
            (&Method::Get, p) if p.starts_with("/api/") => handle_api(p, &url),
            _ => not_found(),
        };
        if let Err(e) = request.respond(response) {
            eprintln!("response error: {}", e);
        }
    }
}
