use pulldown_cmark::{html as cmark_html, Options, Parser};
use rbook::epub::rewrite::{EpubRewriteOptions, PathRewrite};
use rbook::epub::Epub;
use regex::Regex;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Manager, State};

#[derive(Serialize, Clone)]
struct Resource {
    href: String,
    mime: String,
    bytes: Vec<u8>,
}

#[derive(Serialize)]
struct PageData {
    html: String,
    resources: Vec<Resource>,
}

#[derive(Serialize)]
struct EpubInfo {
    total: usize,
    chapters: Vec<String>,
}

#[derive(Serialize)]
struct LinkTarget {
    index: usize,
    anchor: Option<String>,
}

struct Chapter {
    title: String,
    href: String,
}

struct LoadedEpub {
    epub: Epub,
    chapters: Vec<Chapter>,
}

struct EpubState {
    books: Mutex<HashMap<String, LoadedEpub>>,
}

struct InitialFiles {
    files: Mutex<Vec<String>>,
}

fn initial_files_from_args() -> Vec<String> {
    std::env::args_os()
        .skip(1)
        .filter_map(|arg| {
            let path = PathBuf::from(arg);
            if !path.is_file() {
                return None;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())?;
            if matches!(ext.as_str(), "pdf" | "epub" | "md" | "markdown") {
                Some(path.to_string_lossy().into_owned())
            } else {
                None
            }
        })
        .collect()
}

fn mime_from_path(path: &str) -> String {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "css" => "text/css",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => "application/octet-stream",
    }
    .to_string()
}

fn refs_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:^|\s)src\s*=\s*["']([^"']+)["']|url\(\s*["']?([^"')]+)["']?\s*\)|@import\s+["']([^"']+)["']"#,
        )
        .unwrap()
    })
}

fn extract_refs(text: &str) -> Vec<String> {
    refs_re()
        .captures_iter(text)
        .filter_map(|c| {
            c.get(1)
                .or_else(|| c.get(2))
                .or_else(|| c.get(3))
                .map(|m| m.as_str().to_string())
        })
        .collect()
}

fn skippable(href: &str) -> bool {
    href.is_empty()
        || href.starts_with('#')
        || href.starts_with("http://")
        || href.starts_with("https://")
        || href.starts_with("data:")
        || href.starts_with("mailto:")
        || href.starts_with("file:")
        || href.starts_with("tauri:")
        || href.starts_with("blob:")
        || href.starts_with("//")
        || href.ends_with(".xhtml")
        || href.ends_with(".html")
}

fn normalize_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

fn resolve_href(base: &str, rel: &str) -> String {
    let rel = rel
        .split(|c| c == '?' || c == '#')
        .next()
        .unwrap_or(rel)
        .trim();
    if rel.is_empty() || rel.starts_with('/') {
        normalize_path(rel)
    } else {
        let dir = base.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        normalize_path(&format!("{dir}/{rel}"))
    }
}

// 对比用：固定字符数分页函数暂时停用（下面调用处已注释）。
// 恢复时取消 `open_epub` / `get_epub_page` 里的分页注释，并把 `LoadedEpub`
// 改为 `{ epub, pages: Vec<String> }`。
#[allow(dead_code)]
fn split_html(html: &str, target: usize) -> Vec<String> {
    const CUTS: [&str; 9] = [
        "</p>", "</div>", "</li>", "</h1>", "</h2>", "</h3>", "</h4>", "</h5>", "</h6>",
    ];
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut search = 0usize;
    while search < html.len() {
        let mut best: Option<(usize, usize)> = None;
        for tag in CUTS {
            if let Some(offset) = html[search..].find(tag) {
                let pos = search + offset;
                if best.map_or(true, |(p, _)| pos < p) {
                    best = Some((pos, tag.len()));
                }
            }
        }
        match best {
            Some((pos, len)) => {
                let end = pos + len;
                if end - start >= target {
                    chunks.push(html[start..end].to_string());
                    start = end;
                }
                search = end;
            }
            None => break,
        }
    }
    if start < html.len() {
        chunks.push(html[start..].to_string());
    }
    if chunks.is_empty() {
        chunks.push(html.to_string());
    }
    chunks
}

fn toc_labels(epub: &Epub) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(root) = epub.toc().contents() {
        for entry in root.flatten() {
            let Some(raw) = entry.href_raw() else {
                continue;
            };
            let raw = raw.to_string();
            let path = raw
                .split(|c| c == '#' || c == '?')
                .next()
                .unwrap_or("");
            let file = path.rsplit('/').next().unwrap_or(path);
            if !file.is_empty() {
                map.entry(file.to_string())
                    .or_insert_with(|| entry.label().to_string());
            }
        }
    }
    map
}

fn collect_epub_resources(epub: &Epub, html: &str) -> Result<Vec<Resource>, String> {
    let mut queue: Vec<String> = extract_refs(html)
        .into_iter()
        .map(|r| resolve_href("/", &r))
        .filter(|r| !skippable(r))
        .collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    while let Some(href) = queue.pop() {
        if !seen.insert(href.clone()) {
            continue;
        }
        let Some(entry) = epub.manifest().by_href(&href) else {
            continue;
        };
        let mime = entry.media_type().to_string();
        let bytes = entry.read_bytes().map_err(|e| e.to_string())?;

        if mime.contains("css") {
            let css = String::from_utf8_lossy(&bytes);
            for r in extract_refs(&css) {
                let resolved = resolve_href(&href, &r);
                if !skippable(&resolved) {
                    queue.push(resolved);
                }
            }
        }
        out.push(Resource { href, mime, bytes });
    }

    Ok(out)
}

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

#[tauri::command]
fn allow_asset(app: AppHandle, path: String) -> Result<(), String> {
    app.asset_protocol_scope()
        .allow_file(&path)
        .map_err(|e| e.to_string())
}

fn protect_display_math(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_math = false;
    let mut fence: Option<&str> = None;

    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if let Some(marker) = fence {
            out.push_str(line);
            if trimmed.starts_with(marker) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(if trimmed.starts_with("```") { "```" } else { "~~~" });
            out.push_str(line);
            continue;
        }

        if in_math {
            let content = line.trim_end_matches(|c| c == '\r' || c == '\n');
            let t = content.trim();
            if !t.is_empty()
                && (t.chars().all(|c| c == '=') || t.chars().all(|c| c == '-'))
            {
                out.push('{');
                out.push_str(t);
                out.push_str("}\n");
            } else {
                out.push_str(line);
            }
            if line.contains("$$") {
                in_math = false;
            }
        } else {
            out.push_str(line);
            if line.matches("$$").count() % 2 == 1 {
                in_math = true;
            }
        }
    }

    out
}

#[tauri::command]
fn open_markdown(path: String) -> Result<PageData, String> {
    let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let text = protect_display_math(&text);
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_MATH);
    let parser = Parser::new_ext(&text, options);
    let mut html = String::new();
    cmark_html::push_html(&mut html, parser);

    let base = Path::new(&path).parent().unwrap_or_else(|| Path::new(""));
    let mut resources = Vec::new();
    let mut seen = HashSet::new();
    for href in extract_refs(&html) {
        if skippable(&href) {
            continue;
        }
        let rel = href
            .split(|c| c == '?' || c == '#')
            .next()
            .unwrap_or(&href);
        let full: PathBuf = base.join(rel);
        let key = full.to_string_lossy().to_string();
        if !seen.insert(key.clone()) {
            continue;
        }
        let Ok(bytes) = fs::read(&full) else {
            continue;
        };
        resources.push(Resource {
            href,
            mime: mime_from_path(&key),
            bytes,
        });
    }

    Ok(PageData { html, resources })
}

#[tauri::command]
fn open_epub(id: String, path: String, state: State<'_, EpubState>) -> Result<EpubInfo, String> {
    let epub = Epub::open(path.as_str()).map_err(|e| e.to_string())?;
    let labels = toc_labels(&epub);
    let mut chapters = Vec::new();

    for (i, spine) in epub.spine().iter().enumerate() {
        let Some(entry) = spine.manifest_entry() else {
            continue;
        };
        let href = entry.href().to_string();
        let file = href.rsplit('/').next().unwrap_or(&href);
        let file = file.split(|c| c == '#' || c == '?').next().unwrap_or(file);
        let title = labels
            .get(file)
            .cloned()
            .unwrap_or_else(|| format!("第 {} 章", i + 1));
        chapters.push(Chapter { title, href });
    }

    let total = chapters.len();
    let titles: Vec<String> = chapters.iter().map(|c| c.title.clone()).collect();
    state
        .books
        .lock()
        .map_err(|e| e.to_string())?
        .insert(id, LoadedEpub { epub, chapters });
    Ok(EpubInfo {
        total,
        chapters: titles,
    })
}

#[tauri::command]
fn close_epub(id: String, state: State<'_, EpubState>) -> Result<(), String> {
    state.books.lock().map_err(|e| e.to_string())?.remove(&id);
    Ok(())
}

#[tauri::command]
fn get_epub_page(
    id: String,
    index: usize,
    state: State<'_, EpubState>,
) -> Result<PageData, String> {
    let guard = state.books.lock().map_err(|e| e.to_string())?;
    let loaded = guard.get(&id).ok_or_else(|| "EPUB not opened".to_string())?;
    let chapter = loaded
        .chapters
        .get(index)
        .ok_or_else(|| "Page index out of range".to_string())?;

    let rewrite = EpubRewriteOptions::default().rewrite_paths(PathRewrite::root_relative());
    let entry = loaded
        .epub
        .manifest()
        .by_href(&chapter.href)
        .ok_or_else(|| "Chapter not found".to_string())?;
    let html = entry
        .read_str_with(&rewrite)
        .map_err(|e| e.to_string())?;

    // 对比用：固定字符数分页暂时关闭；恢复时把这里的整章 html 换成
    // 预切分好的 pages[index]（分页逻辑移回 open_epub）。
    let resources = collect_epub_resources(&loaded.epub, &html)?;
    Ok(PageData { html, resources })
}

#[tauri::command]
fn resolve_epub_link(
    id: String,
    href: String,
    from: usize,
    state: State<'_, EpubState>,
) -> Result<Option<LinkTarget>, String> {
    let guard = state.books.lock().map_err(|e| e.to_string())?;
    let loaded = guard.get(&id).ok_or_else(|| "EPUB not opened".to_string())?;

    let mut parts = href.splitn(2, '#');
    let path = parts.next().unwrap_or("");
    let anchor = parts
        .next()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    if path.is_empty() {
        return Ok(loaded
            .chapters
            .get(from)
            .map(|_| LinkTarget { index: from, anchor }));
    }

    let base = loaded
        .chapters
        .get(from)
        .map(|c| c.href.as_str())
        .unwrap_or("/");
    let target = resolve_href(base, path);
    Ok(loaded
        .chapters
        .iter()
        .position(|c| c.href == target)
        .map(|index| LinkTarget { index, anchor }))
}

#[tauri::command]
fn take_initial_files(state: State<'_, InitialFiles>) -> Result<Vec<String>, String> {
    let mut files = state.files.lock().map_err(|e| e.to_string())?;
    Ok(std::mem::take(&mut *files))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(EpubState {
            books: Mutex::new(HashMap::new()),
        })
        .manage(InitialFiles {
            files: Mutex::new(initial_files_from_args()),
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            greet,
            allow_asset,
            open_markdown,
            open_epub,
            close_epub,
            get_epub_page,
            resolve_epub_link,
            take_initial_files
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
