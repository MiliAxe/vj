use crate::calendar;
use crate::config::Config;
use crate::crypto::{self, GpgAuth};
use crate::engine::{encode, import};
use crate::entry::{self, Entry, Meta};
use crate::overlay::{OverlayConfig, OverlayStyle};
use crate::profile;
use anyhow::{Context, Result};
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use chrono::{Datelike, Duration, Local, NaiveDate};
use qrcode::render::unicode;
use qrcode::QrCode;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use tower_http::cors::CorsLayer;

struct ServerState {
    config: Config,
    inbox_dir: PathBuf,
    api_token: Option<String>,
}

const HTML_PAGE: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>vj mobile inbox</title>
  <style>
    :root {
      --bg: #0f1117;
      --card: #161b22;
      --border: #30363d;
      --text: #e6edf3;
      --accent: #58a6ff;
      --accent-hover: #1f6feb;
      --success: #238636;
      --muted: #8b949e;
    }
    * { box-sizing: border-box; margin: 0; padding: 0; font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif; }
    body { background: var(--bg); color: var(--text); padding: 20px; display: flex; justify-content: center; min-height: 100vh; }
    .container { width: 100%; max-width: 500px; }
    header { text-align: center; margin-bottom: 24px; padding-top: 10px; }
    h1 { font-size: 1.8rem; font-weight: 700; color: var(--accent); margin-bottom: 6px; letter-spacing: -0.5px; }
    p.sub { color: var(--muted); font-size: 0.95rem; }
    .dropzone {
      background: var(--card);
      border: 2px dashed var(--border);
      border-radius: 12px;
      padding: 40px 20px;
      text-align: center;
      cursor: pointer;
      transition: all 0.2s ease;
      margin-bottom: 20px;
    }
    .dropzone.dragover { border-color: var(--accent); background: #1c2128; }
    .dropzone svg { width: 48px; height: 48px; fill: var(--accent); margin-bottom: 12px; }
    .btn {
      display: inline-block;
      background: var(--accent);
      color: #ffffff;
      font-weight: 600;
      padding: 12px 24px;
      border-radius: 8px;
      border: none;
      cursor: pointer;
      font-size: 1rem;
      transition: background 0.2s;
      width: 100%;
      margin-top: 8px;
    }
    .btn:hover { background: var(--accent-hover); }
    .btn-camera { background: #21262d; border: 1px solid var(--border); margin-top: 12px; }
    .btn-camera:hover { background: #30363d; }
    #file-input, #camera-input { display: none; }
    .progress-wrap { display: none; margin: 20px 0; background: var(--card); border: 1px solid var(--border); border-radius: 8px; padding: 16px; }
    .progress-bar-bg { background: #21262d; height: 10px; border-radius: 5px; overflow: hidden; margin-top: 8px; }
    .progress-bar { background: var(--accent); height: 100%; width: 0%; transition: width 0.1s linear; }
    .file-list { margin-top: 20px; list-style: none; }
    .file-item { background: var(--card); border: 1px solid var(--border); border-radius: 8px; padding: 12px 16px; margin-bottom: 8px; display: flex; justify-content: space-between; align-items: center; font-size: 0.9rem; }
    .file-item.done { border-color: var(--success); }
    .badge { padding: 4px 8px; border-radius: 4px; font-size: 0.75rem; font-weight: bold; background: #238636; color: white; }
  </style>
</head>
<body>
  <div class="container">
    <header>
      <h1>vj inbox</h1>
      <p class="sub">Upload video recordings directly to your PC</p>
    </header>

    <div class="dropzone" id="dropzone" onclick="document.getElementById('file-input').click()">
      <svg viewBox="0 0 24 24"><path d="M19.35 10.04C18.67 6.59 15.64 4 12 4 9.11 4 6.6 5.64 5.35 8.04 2.34 8.36 0 10.91 0 14c0 3.31 2.69 6 6 6h13c2.76 0 5-2.24 5-5 0-2.64-2.05-4.78-4.65-4.96zM14 13v4h-4v-4H7l5-5 5 5h-3z"/></svg>
      <p style="font-weight: 600; margin-bottom: 4px;">Tap to select or drop video files</p>
      <p style="color: var(--muted); font-size: 0.85rem;">Supports MP4, MOV, MKV, WebM, 3GP</p>
    </div>

    <input type="file" id="file-input" multiple accept="video/*" onchange="handleFiles(this.files)">
    <input type="file" id="camera-input" accept="video/*" capture="environment" onchange="handleFiles(this.files)">

    <button class="btn btn-camera" onclick="document.getElementById('camera-input').click()">📹 Record with Camera</button>

    <div class="progress-wrap" id="progress-wrap">
      <div style="display: flex; justify-content: space-between; font-size: 0.9rem;">
        <span id="progress-status">Uploading...</span>
        <span id="progress-percent">0%</span>
      </div>
      <div class="progress-bar-bg">
        <div class="progress-bar" id="progress-bar"></div>
      </div>
    </div>

    <ul class="file-list" id="file-list"></ul>
  </div>

  <script>
    const dropzone = document.getElementById('dropzone');
    ['dragenter', 'dragover'].forEach(e => dropzone.addEventListener(e, (evt) => { evt.preventDefault(); dropzone.classList.add('dragover'); }));
    ['dragleave', 'drop'].forEach(e => dropzone.addEventListener(e, (evt) => { evt.preventDefault(); dropzone.classList.remove('dragover'); }));
    dropzone.addEventListener('drop', (evt) => { handleFiles(evt.dataTransfer.files); });

    function handleFiles(files) {
      if (!files.length) return;
      const progressWrap = document.getElementById('progress-wrap');
      const progressBar = document.getElementById('progress-bar');
      const progressPercent = document.getElementById('progress-percent');
      const progressStatus = document.getElementById('progress-status');
      const fileList = document.getElementById('file-list');

      progressWrap.style.display = 'block';

      let uploaded = 0;
      const total = files.length;

      Array.from(files).forEach((file, index) => {
        const item = document.createElement('li');
        item.className = 'file-item';
        item.innerHTML = `<span>${file.name} (${(file.size / (1024*1024)).toFixed(1)} MB)</span><span class="badge" style="background: #58a6ff;">Uploading</span>`;
        fileList.prepend(item);

        const xhr = new XMLHttpRequest();
        xhr.open('POST', '/upload', true);

        xhr.upload.onprogress = (e) => {
          if (e.lengthComputable) {
            const pct = Math.round((e.loaded / e.total) * 100);
            progressBar.style.width = pct + '%';
            progressPercent.innerText = pct + '%';
            progressStatus.innerText = `Uploading: ${file.name}`;
          }
        };

        xhr.onload = () => {
          if (xhr.status === 200) {
            item.className = 'file-item done';
            item.querySelector('.badge').style.background = '#238636';
            item.querySelector('.badge').innerText = '✓ In Inbox';
            uploaded++;
            if (uploaded === total) {
              progressStatus.innerText = 'All uploads complete!';
              setTimeout(() => { progressWrap.style.display = 'none'; }, 2000);
            }
          } else {
            item.querySelector('.badge').style.background = '#da3633';
            item.querySelector('.badge').innerText = 'Failed';
          }
        };

        xhr.onerror = () => {
          item.querySelector('.badge').style.background = '#da3633';
          item.querySelector('.badge').innerText = 'Error';
        };

        const formData = new FormData();
        formData.append('files', file);
        xhr.send(formData);
      });
    }
  </script>
</body>
</html>"#;

async fn index_handler() -> Html<&'static str> {
    Html(HTML_PAGE)
}

async fn upload_handler(
    state: axum::extract::State<Arc<ServerState>>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, StatusCode> {
    while let Ok(Some(field)) = multipart.next_field().await {
        let filename = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("upload_{}.mp4", chrono::Utc::now().timestamp()));

        let clean_filename = std::path::Path::new(&filename)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or(filename);

        let out_path = state.inbox_dir.join(&clean_filename);

        if let Ok(data) = field.bytes().await {
            let size_mb = data.len() as f64 / (1024.0 * 1024.0);
            if fs::write(&out_path, &data).is_ok() {
                println!(
                    "  [✓ UPLOADED] {} ({:.1} MB) -> inbox/",
                    clean_filename, size_mb
                );
            }
        }
    }

    Ok((StatusCode::OK, "OK"))
}

#[derive(Debug, Deserialize, Default)]
struct ApiQuery {
    token: Option<String>,
    raw: Option<u8>,
    months: Option<u32>,
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    calendar: String,
    default_profile: String,
    auth_required: bool,
    auto_encrypt: bool,
}

#[derive(Debug, Serialize)]
struct ProfileDto {
    name: String,
    resolution: String,
    fps: u32,
    vcodec: String,
    vpreset: u32,
    vcrf: u32,
    acodec: String,
    achannels: u32,
    abitrate: String,
    est_10m: Option<String>,
    est_1h: Option<String>,
    builtin: bool,
}

#[derive(Debug, Serialize)]
struct EntryDto {
    id: String,
    title: String,
    timestamp: String,
    calendar: String,
    iso_date: Option<String>,
    profile: String,
    resolution: Option<String>,
    fps: Option<u32>,
    tags: Vec<String>,
    size_bytes: u64,
    is_encrypted: bool,
    is_encoding: bool,
    is_encoding_active: bool,
    has_thumb: bool,
    has_note: bool,
    note_preview: Option<String>,
    imported: bool,
}

#[derive(Debug, Serialize)]
struct EntryDetailDto {
    entry: EntryDto,
    note: String,
    locked: bool,
}

#[derive(Debug, Deserialize)]
struct NoteUpdateRequest {
    content: String,
}

#[derive(Debug, Deserialize)]
struct MetaUpdateRequest {
    title: Option<String>,
    tags: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
struct DailyCountDto {
    date: String,
    count: u32,
    size_bytes: u64,
}

#[derive(Debug, Serialize)]
struct ProfileStatDto {
    profile: String,
    count: u32,
    size_bytes: u64,
}

#[derive(Debug, Serialize)]
struct StatsDto {
    total_entries: usize,
    encrypted_entries: usize,
    total_bytes: u64,
    current_streak: u32,
    longest_streak: u32,
    daily: Vec<DailyCountDto>,
    by_profile: Vec<ProfileStatDto>,
    calendar: String,
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('/') && !id.contains('\\') && !id.contains("..")
}

fn check_auth(state: &ServerState, headers: &HeaderMap, query: Option<&ApiQuery>) -> bool {
    let Some(ref expected) = state.api_token else {
        return true;
    };
    if expected.is_empty() {
        return true;
    }
    if let Some(auth_val) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(tok) = auth_val.strip_prefix("Bearer ") {
            if tok.trim() == expected {
                return true;
            }
        }
    }
    if let Some(q) = query {
        if let Some(ref tok) = q.token {
            if tok == expected {
                return true;
            }
        }
    }
    false
}

fn auth_from_headers(config: &Config, headers: &HeaderMap) -> GpgAuth {
    let mut auth = GpgAuth::from_config(config);
    if let Some(pass) = headers
        .get("x-vj-passphrase")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
    {
        auth.passphrase = Some(pass);
        auth.key_file = None;
    }
    auth
}

fn entry_to_dto(e: &Entry, default_calendar: &str) -> EntryDto {
    let cal_str = e
        .meta
        .as_ref()
        .and_then(|m| m.calendar.clone())
        .unwrap_or_else(|| default_calendar.to_string());
    let iso_date = calendar::parse_entry_to_naive_date(&e.id, Some(cal_str.as_str()))
        .map(|d| d.format("%Y-%m-%d").to_string());
    let has_thumb = e.dir.join("thumb.jpg").exists() || e.dir.join("thumb.jpg.gpg").exists();
    let note_plain = e.dir.join("note.md");
    let note_gpg = e.dir.join("note.md.gpg");
    let has_note = note_plain.exists() || note_gpg.exists();
    let note_preview = if note_plain.exists() {
        fs::read_to_string(&note_plain).ok().map(|s| {
            let trimmed = s.trim();
            if trimmed.chars().count() > 140 {
                let prefix: String = trimmed.chars().take(140).collect();
                format!("{}…", prefix)
            } else {
                trimmed.to_string()
            }
        })
    } else {
        None
    };

    EntryDto {
        id: e.id.clone(),
        title: e.title(),
        timestamp: e
            .meta
            .as_ref()
            .map(|m| m.timestamp.clone())
            .unwrap_or_else(|| e.id.clone()),
        calendar: cal_str,
        iso_date,
        profile: e
            .meta
            .as_ref()
            .map(|m| m.profile.clone())
            .unwrap_or_else(|| "unknown".to_string()),
        resolution: e.meta.as_ref().and_then(|m| m.resolution.clone()),
        fps: e.meta.as_ref().and_then(|m| m.fps),
        tags: e.meta.as_ref().map(|m| m.tags.clone()).unwrap_or_default(),
        size_bytes: e.size_bytes,
        is_encrypted: e.is_encrypted,
        is_encoding: e.is_encoding,
        is_encoding_active: e.is_encoding_active,
        has_thumb,
        has_note,
        note_preview,
        imported: e.meta.as_ref().and_then(|m| m.imported).unwrap_or(false),
    }
}

async fn api_health_handler(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        calendar: state.config.date_calendar.clone(),
        default_profile: state.config.default_profile.clone(),
        auth_required: state
            .api_token
            .as_deref()
            .map(|s| !s.is_empty())
            .unwrap_or(false),
        auto_encrypt: state.config.auto_encrypt,
    })
}

async fn api_profiles_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
) -> Result<Json<Vec<ProfileDto>>, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let builtins = profile::get_builtin_profiles();
    let mut all: BTreeMap<String, ProfileDto> = BTreeMap::new();

    for (name, p) in &builtins {
        all.insert(
            name.clone(),
            ProfileDto {
                name: name.clone(),
                resolution: p.resolution.clone(),
                fps: p.fps,
                vcodec: p.vcodec.clone(),
                vpreset: p.vpreset,
                vcrf: p.vcrf,
                acodec: p.acodec.clone(),
                achannels: p.achannels,
                abitrate: p.abitrate.clone(),
                est_10m: p.est_10m.clone(),
                est_1h: p.est_1h.clone(),
                builtin: true,
            },
        );
    }
    for (name, p) in &state.config.profiles {
        all.insert(
            name.clone(),
            ProfileDto {
                name: name.clone(),
                resolution: p.resolution.clone(),
                fps: p.fps,
                vcodec: p.vcodec.clone(),
                vpreset: p.vpreset,
                vcrf: p.vcrf,
                acodec: p.acodec.clone(),
                achannels: p.achannels,
                abitrate: p.abitrate.clone(),
                est_10m: p.est_10m.clone(),
                est_1h: p.est_1h.clone(),
                builtin: false,
            },
        );
    }

    Ok(Json(all.into_values().collect()))
}

async fn api_entries_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
) -> Result<Json<Vec<EntryDto>>, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let entries = entry::load_entries(&state.config.entries_path(), &state.config.temp_path())
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let dtos: Vec<EntryDto> = entries
        .iter()
        .map(|e| entry_to_dto(e, &state.config.date_calendar))
        .collect();
    Ok(Json(dtos))
}

async fn api_entry_detail_handler(
    State(state): State<Arc<ServerState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
) -> Result<Json<EntryDetailDto>, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !is_safe_id(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let dir = state.config.entries_path().join(&id);
    let mut e = Entry::from_dir(&dir, &state.config.temp_path()).ok_or(StatusCode::NOT_FOUND)?;
    let auth = auth_from_headers(&state.config, &headers);
    let mut locked = e.is_encrypted;

    let meta_gpg = dir.join("meta.json.gpg");
    if e.meta.is_none() && meta_gpg.exists() && auth.has_auth() {
        if let Ok(json_str) = crypto::decrypt_to_string(&meta_gpg, &auth) {
            if let Ok(m) = serde_json::from_str::<Meta>(&json_str) {
                e.meta = Some(m);
                locked = false;
            }
        }
    } else if !e.is_encrypted {
        locked = false;
    }

    let note_plain = dir.join("note.md");
    let note_gpg = dir.join("note.md.gpg");
    let note = if note_plain.exists() {
        fs::read_to_string(&note_plain).unwrap_or_default()
    } else if note_gpg.exists() && auth.has_auth() {
        crypto::decrypt_to_string(&note_gpg, &auth).unwrap_or_default()
    } else {
        String::new()
    };

    Ok(Json(EntryDetailDto {
        entry: entry_to_dto(&e, &state.config.date_calendar),
        note,
        locked,
    }))
}

async fn api_entry_thumb_handler(
    State(state): State<Arc<ServerState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
) -> Result<Response, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !is_safe_id(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let dir = state.config.entries_path().join(&id);
    let thumb_plain = dir.join("thumb.jpg");
    let thumb_gpg = dir.join("thumb.jpg.gpg");

    let bytes = if thumb_plain.exists() {
        fs::read(&thumb_plain).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    } else if thumb_gpg.exists() {
        let auth = auth_from_headers(&state.config, &headers);
        if !auth.has_auth() {
            return Err(StatusCode::LOCKED);
        }
        let mut cmd = Command::new("gpg");
        cmd.arg("--batch");
        auth.apply_to_cmd(&mut cmd);
        cmd.arg("--decrypt").arg(&thumb_gpg).stderr(Stdio::null());
        let output = cmd
            .output()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if !output.status.success() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        output.stdout
    } else {
        return Err(StatusCode::NOT_FOUND);
    };

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .body(Body::from(bytes))
        .unwrap())
}

fn ensure_ios_mp4(id: &str, entry_dir: &Path, config: &Config) -> Result<PathBuf, StatusCode> {
    let cache_dir = config.temp_path().join("ios_cache");
    let _ = fs::create_dir_all(&cache_dir);
    let cached_mp4 = cache_dir.join(format!("{}.mp4", id));
    if cached_mp4.exists()
        && fs::metadata(&cached_mp4)
            .map(|m| m.len() > 0)
            .unwrap_or(false)
    {
        return Ok(cached_mp4);
    }

    let v_plain = entry_dir.join("video.mkv");
    if !v_plain.exists() {
        return Err(StatusCode::NOT_FOUND);
    }

    let partial_mp4 = cache_dir.join(format!("{}.part.mp4", id));

    let status = Command::new("ffmpeg")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-y")
        .arg("-i")
        .arg(&v_plain)
        .arg("-c:v")
        .arg("libx264")
        .arg("-preset")
        .arg("veryfast")
        .arg("-crf")
        .arg("26")
        .arg("-pix_fmt")
        .arg("yuv420p")
        .arg("-c:a")
        .arg("aac")
        .arg("-b:a")
        .arg("64k")
        .arg("-movflags")
        .arg("+faststart")
        .arg(&partial_mp4)
        .status()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    if !status.success() {
        let _ = fs::remove_file(&partial_mp4);
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }

    fs::rename(&partial_mp4, &cached_mp4).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(cached_mp4)
}

fn decrypt_to_temp_copy(enc: &Path, out: &Path, auth: &GpgAuth) -> Result<(), StatusCode> {
    let mut cmd = Command::new("gpg");
    cmd.arg("--batch").arg("--yes");
    auth.apply_to_cmd(&mut cmd);
    cmd.arg("--decrypt").arg(enc);

    let out_file = fs::File::create(out).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    cmd.stdout(Stdio::from(out_file)).stderr(Stdio::null());

    let status = cmd
        .status()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !status.success() {
        let _ = fs::remove_file(out);
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(())
}

fn serve_file_with_range(
    path: &Path,
    content_type: &str,
    headers: &HeaderMap,
) -> Result<Response, StatusCode> {
    let mut file = fs::File::open(path).map_err(|_| StatusCode::NOT_FOUND)?;
    let total_size = file
        .metadata()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .len();

    if let Some(range_header) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        if let Some(spec) = range_header.strip_prefix("bytes=") {
            let mut parts = spec.split('-');
            let start = parts
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let end = parts
                .next()
                .and_then(|s| {
                    if s.is_empty() {
                        None
                    } else {
                        s.parse::<u64>().ok()
                    }
                })
                .unwrap_or_else(|| total_size.saturating_sub(1))
                .min(total_size.saturating_sub(1));

            if start > end || start >= total_size {
                return Err(StatusCode::RANGE_NOT_SATISFIABLE);
            }

            let len = end - start + 1;
            file.seek(SeekFrom::Start(start))
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            let mut buf = vec![0u8; len as usize];
            file.read_exact(&mut buf)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

            return Ok(Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, content_type)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {}-{}/{}", start, end, total_size),
                )
                .header(header::CONTENT_LENGTH, len.to_string())
                .body(Body::from(buf))
                .unwrap());
        }
    }

    let data = fs::read(path).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, total_size.to_string())
        .body(Body::from(data))
        .unwrap())
}

async fn api_entry_video_handler(
    State(state): State<Arc<ServerState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
) -> Result<Response, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !is_safe_id(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let entry_dir = state.config.entries_path().join(&id);
    if !entry_dir.is_dir() {
        return Err(StatusCode::NOT_FOUND);
    }

    let v_plain = entry_dir.join("video.mkv");
    let v_gpg = entry_dir.join("video.mkv.gpg");
    let auth = auth_from_headers(&state.config, &headers);

    if query.raw == Some(1) {
        if v_plain.exists() {
            return serve_file_with_range(&v_plain, "video/x-matroska", &headers);
        } else if v_gpg.exists() {
            if !auth.has_auth() {
                return Err(StatusCode::LOCKED);
            }
            let tmp_dec = state.config.temp_path().join(format!("stream_{}.mkv", id));
            decrypt_to_temp_copy(&v_gpg, &tmp_dec, &auth)?;
            let resp = serve_file_with_range(&tmp_dec, "video/x-matroska", &headers);
            let _ = fs::remove_file(&tmp_dec);
            return resp;
        }
        return Err(StatusCode::NOT_FOUND);
    }

    let cache_dir = state.config.temp_path().join("ios_cache");
    let _ = fs::create_dir_all(&cache_dir);
    let cached_mp4 = cache_dir.join(format!("{}.mp4", id));
    if !cached_mp4.exists() {
        if v_plain.exists() {
            let _ = ensure_ios_mp4(&id, &entry_dir, &state.config)?;
        } else if v_gpg.exists() {
            if !auth.has_auth() {
                return Err(StatusCode::LOCKED);
            }
            let tmp_dec = cache_dir.join(format!("{}.dec.mkv", id));
            decrypt_to_temp_copy(&v_gpg, &tmp_dec, &auth)?;
            let partial_mp4 = cache_dir.join(format!("{}.part.mp4", id));
            let status = Command::new("ffmpeg")
                .arg("-hide_banner")
                .arg("-loglevel")
                .arg("error")
                .arg("-y")
                .arg("-i")
                .arg(&tmp_dec)
                .arg("-c:v")
                .arg("libx264")
                .arg("-preset")
                .arg("veryfast")
                .arg("-crf")
                .arg("26")
                .arg("-pix_fmt")
                .arg("yuv420p")
                .arg("-c:a")
                .arg("aac")
                .arg("-b:a")
                .arg("64k")
                .arg("-movflags")
                .arg("+faststart")
                .arg(&partial_mp4)
                .status()
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            let _ = fs::remove_file(&tmp_dec);
            if !status.success() {
                let _ = fs::remove_file(&partial_mp4);
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
            fs::rename(&partial_mp4, &cached_mp4).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        } else {
            return Err(StatusCode::NOT_FOUND);
        }
    }

    serve_file_with_range(&cached_mp4, "video/mp4", &headers)
}

async fn api_entry_note_put_handler(
    State(state): State<Arc<ServerState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
    Json(body): Json<NoteUpdateRequest>,
) -> Result<StatusCode, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !is_safe_id(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let dir = state.config.entries_path().join(&id);
    if !dir.is_dir() {
        return Err(StatusCode::NOT_FOUND);
    }

    let note_plain = dir.join("note.md");
    let note_gpg = dir.join("note.md.gpg");
    fs::write(&note_plain, &body.content).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    if note_gpg.exists() || dir.join("video.mkv.gpg").exists() {
        let auth = auth_from_headers(&state.config, &headers);
        if auth.has_auth() {
            crypto::encrypt_file(&note_plain, &auth)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        }
    }

    Ok(StatusCode::NO_CONTENT)
}

async fn api_entry_meta_patch_handler(
    State(state): State<Arc<ServerState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
    Json(body): Json<MetaUpdateRequest>,
) -> Result<Json<EntryDto>, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !is_safe_id(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let dir = state.config.entries_path().join(&id);
    let mut e = Entry::from_dir(&dir, &state.config.temp_path()).ok_or(StatusCode::NOT_FOUND)?;
    let meta_file = dir.join("meta.json");

    let mut meta = e.meta.clone().unwrap_or(Meta {
        timestamp: id.clone(),
        calendar: Some(state.config.date_calendar.clone()),
        title: format!("Entry {}", id),
        original_filename: None,
        imported: Some(false),
        profile: state.config.default_profile.clone(),
        resolution: None,
        fps: None,
        tags: Vec::new(),
        encrypted: e.is_encrypted,
    });

    if let Some(title) = body.title {
        meta.title = title;
    }
    if let Some(tags) = body.tags {
        meta.tags = tags;
    }

    let json =
        serde_json::to_string_pretty(&meta).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    fs::write(&meta_file, json).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    e.meta = Some(meta);

    Ok(Json(entry_to_dto(&e, &state.config.date_calendar)))
}

async fn api_entry_delete_handler(
    State(state): State<Arc<ServerState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
) -> Result<StatusCode, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !is_safe_id(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let dir = state.config.entries_path().join(&id);
    if !dir.is_dir() {
        return Err(StatusCode::NOT_FOUND);
    }

    fs::remove_dir_all(&dir).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let cached = state
        .config
        .temp_path()
        .join("ios_cache")
        .join(format!("{}.mp4", id));
    let _ = fs::remove_file(cached);
    Ok(StatusCode::NO_CONTENT)
}

async fn api_inbox_upload_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let mut uploaded: Vec<String> = Vec::new();
    let mut sidecar = serde_json::Map::new();

    while let Ok(Some(field)) = multipart.next_field().await {
        let field_name = field.name().unwrap_or("").to_string();
        if field_name == "file" || field_name == "files" {
            let filename = field
                .file_name()
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("ios_{}.mov", chrono::Utc::now().timestamp()));
            let clean_filename = Path::new(&filename)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or(filename);
            let out_path = state.inbox_dir.join(&clean_filename);

            if let Ok(data) = field.bytes().await {
                if fs::write(&out_path, &data).is_ok() {
                    println!(
                        "  [✓ iOS UPLOAD] {} ({:.1} MB) -> inbox/",
                        clean_filename,
                        data.len() as f64 / (1024.0 * 1024.0)
                    );
                    uploaded.push(clean_filename);
                }
            }
        } else if let Ok(text) = field.text().await {
            if !text.trim().is_empty() {
                sidecar.insert(field_name, serde_json::Value::String(text));
            }
        }
    }

    let requested_profile = sidecar
        .get("profile")
        .and_then(|v| v.as_str())
        .unwrap_or(&state.config.default_profile);
    let (resolved_name, profile_spec) =
        profile::resolve_profile(requested_profile, &state.config.profiles)
            .or_else(|_| {
                profile::resolve_profile(&state.config.default_profile, &state.config.profiles)
            })
            .or_else(|_| profile::resolve_profile("terry", &state.config.profiles))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let req_title = sidecar
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let req_tags: Vec<String> = sidecar
        .get("tags")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let req_note = sidecar
        .get("note")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty());

    let cal_sys = state.config.calendar_system();
    let overlay_style: OverlayStyle = state.config.overlay_style.parse().unwrap_or_default();
    let overlay_cfg = OverlayConfig {
        enabled: state.config.retro_overlay,
        style: overlay_style,
        font: state.config.overlay_font.clone(),
        font_size: state.config.overlay_font_size,
        show_title: state.config.overlay_show_title,
    };

    let mut imported_entries: Vec<serde_json::Value> = Vec::new();
    let _ = fs::create_dir_all(state.config.temp_path());

    for fname in &uploaded {
        let src_path = state.inbox_dir.join(fname);
        let base_ts = import::get_video_creation_timestamp(&src_path, cal_sys);
        let mut entry_id = base_ts.clone();
        let mut suffix = 1u32;
        while state.config.entries_path().join(&entry_id).exists() {
            entry_id = format!("{}_{}", base_ts, suffix);
            suffix += 1;
        }

        let entry_dir = state.config.entries_path().join(&entry_id);
        let temp_raw = state
            .config
            .temp_path()
            .join(format!("raw_{}.mkv", entry_id));
        if fs::create_dir_all(&entry_dir).is_err() {
            continue;
        }

        // Move uploaded clip to temp_raw (fallback to copy+remove across filesystems)
        if fs::rename(&src_path, &temp_raw).is_err() {
            if fs::copy(&src_path, &temp_raw).is_err() {
                continue;
            }
            let _ = fs::remove_file(&src_path);
        }

        let final_title = req_title
            .clone()
            .unwrap_or_else(|| format!("Entry {}", entry_id));

        if let Some(ref note_body) = req_note {
            let _ = fs::write(entry_dir.join("note.md"), note_body);
        }

        let meta = Meta {
            timestamp: entry_id.clone(),
            calendar: Some(cal_sys.to_string()),
            title: final_title.clone(),
            original_filename: Some(fname.clone()),
            imported: Some(true),
            profile: resolved_name.clone(),
            resolution: Some(profile_spec.resolution.clone()),
            fps: Some(profile_spec.fps),
            tags: req_tags.clone(),
            encrypted: state.config.auto_encrypt,
        };
        if let Ok(json) = serde_json::to_string_pretty(&meta) {
            let _ = fs::write(entry_dir.join("meta.json"), json);
        }

        match encode::spawn_detached_encoder(
            &temp_raw,
            &entry_dir,
            &resolved_name,
            state.config.auto_encrypt,
            state.config.denoise,
            &overlay_cfg,
        ) {
            Ok(pid) => {
                println!(
                    "  [⚙ AUTO-ENCODE] {} -> entries/{} [{}] (PID: {})",
                    fname, entry_id, resolved_name, pid
                );
                imported_entries.push(serde_json::json!({
                    "id": entry_id,
                    "title": final_title,
                    "profile": resolved_name,
                    "pid": pid
                }));
            }
            Err(e) => {
                println!("  [✗ AUTO-ENCODE FAILED] {}: {}", fname, e);
            }
        }
    }

    Ok(Json(serde_json::json!({
        "status": "ok",
        "files": uploaded,
        "imported": imported_entries
    })))
}

async fn api_stats_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<ApiQuery>,
) -> Result<Json<StatsDto>, StatusCode> {
    if !check_auth(&state, &headers, Some(&query)) {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let entries = entry::load_entries(&state.config.entries_path(), &state.config.temp_path())
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let months = query
        .months
        .unwrap_or(state.config.stats_months)
        .clamp(1, 24);
    let today = Local::now().date_naive();
    let start_date = today - Duration::days((months * 31) as i64);

    let mut total_bytes = 0u64;
    let mut encrypted_entries = 0usize;
    let mut dates_set: BTreeSet<NaiveDate> = BTreeSet::new();
    let mut daily_map: BTreeMap<NaiveDate, (u32, u64)> = BTreeMap::new();
    let mut profile_map: HashMap<String, (u32, u64)> = HashMap::new();

    for e in &entries {
        total_bytes += e.size_bytes;
        if e.is_encrypted {
            encrypted_entries += 1;
        }
        let prof = e
            .meta
            .as_ref()
            .map(|m| m.profile.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let p_entry = profile_map.entry(prof).or_insert((0, 0));
        p_entry.0 += 1;
        p_entry.1 += e.size_bytes;

        let cal_str = e
            .meta
            .as_ref()
            .and_then(|m| m.calendar.as_deref())
            .unwrap_or(&state.config.date_calendar);
        if let Some(d) = calendar::parse_entry_to_naive_date(&e.id, Some(cal_str)) {
            dates_set.insert(d);
            if d >= start_date && d <= today {
                let dm = daily_map.entry(d).or_insert((0, 0));
                dm.0 += 1;
                dm.1 += e.size_bytes;
            }
        }
    }

    let mut current_streak = 0u32;
    let mut cursor = today;
    if !dates_set.contains(&cursor) {
        cursor -= Duration::days(1);
    }
    while dates_set.contains(&cursor) {
        current_streak += 1;
        cursor -= Duration::days(1);
    }

    let mut longest_streak = 0u32;
    let mut run = 0u32;
    let mut prev: Option<NaiveDate> = None;
    for &d in &dates_set {
        if let Some(p) = prev {
            if d == p + Duration::days(1) {
                run += 1;
            } else {
                run = 1;
            }
        } else {
            run = 1;
        }
        if run > longest_streak {
            longest_streak = run;
        }
        prev = Some(d);
    }

    let daily: Vec<DailyCountDto> = daily_map
        .into_iter()
        .map(|(d, (count, size_bytes))| DailyCountDto {
            date: format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day()),
            count,
            size_bytes,
        })
        .collect();

    let mut by_profile: Vec<ProfileStatDto> = profile_map
        .into_iter()
        .map(|(profile, (count, size_bytes))| ProfileStatDto {
            profile,
            count,
            size_bytes,
        })
        .collect();
    by_profile.sort_by_key(|a| std::cmp::Reverse(a.count));

    Ok(Json(StatsDto {
        total_entries: entries.len(),
        encrypted_entries,
        total_bytes,
        current_streak,
        longest_streak,
        daily,
        by_profile,
        calendar: state.config.date_calendar.clone(),
    }))
}

pub async fn run_inbox_server(
    port_opt: Option<u16>,
    token_opt: Option<String>,
    config: &Config,
) -> Result<()> {
    config.ensure_directories()?;
    let port = port_opt.unwrap_or(config.inbox_port);
    let token_opt = token_opt.or_else(|| std::env::var("VJ_API_TOKEN").ok());
    let inbox_dir = config.inbox_path();

    let local_ip = local_ip_address::local_ip()
        .map(|ip| ip.to_string())
        .unwrap_or_else(|_| "127.0.0.1".to_string());

    let server_url = format!("http://{}:{}", local_ip, port);
    let qr_payload = match token_opt.as_deref().filter(|s| !s.is_empty()) {
        Some(tok) => format!("vj://pair?url={}&token={}", server_url, tok),
        None => server_url.clone(),
    };

    println!("========================================================");
    println!("  vj Companion API & Mobile Inbox Server");
    println!("========================================================");
    println!("  URL:       {}", server_url);
    println!("  Inbox:     {}", inbox_dir.display());
    println!(
        "  API Auth:  {}",
        if token_opt.as_deref().map(|s| !s.is_empty()).unwrap_or(false) {
            "Bearer token enabled"
        } else {
            "Open LAN (use --token to protect)"
        }
    );
    println!();
    println!("  Scan QR code with vj-ios app (or phone camera for web):");
    println!("--------------------------------------------------------");

    if let Ok(code) = QrCode::new(qr_payload.as_bytes()) {
        let image = code
            .render::<unicode::Dense1x2>()
            .dark_color(unicode::Dense1x2::Dark)
            .light_color(unicode::Dense1x2::Light)
            .build();
        println!("{}", image);
    }

    println!("--------------------------------------------------------");
    println!("Press Ctrl-C to stop the server.");
    println!();

    let state = Arc::new(ServerState {
        config: config.clone(),
        inbox_dir,
        api_token: token_opt,
    });

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/upload", post(upload_handler))
        .route("/api/health", get(api_health_handler))
        .route("/api/profiles", get(api_profiles_handler))
        .route("/api/entries", get(api_entries_handler))
        .route(
            "/api/entries/:id",
            get(api_entry_detail_handler).delete(api_entry_delete_handler),
        )
        .route("/api/entries/:id/thumb", get(api_entry_thumb_handler))
        .route("/api/entries/:id/video", get(api_entry_video_handler))
        .route("/api/entries/:id/note", put(api_entry_note_put_handler))
        .route(
            "/api/entries/:id/meta",
            axum::routing::patch(api_entry_meta_patch_handler),
        )
        .route("/api/inbox", post(api_inbox_upload_handler))
        .route("/api/stats", get(api_stats_handler))
        .layer(DefaultBodyLimit::max(5 * 1024 * 1024 * 1024)) // 5 GB limit
        .layer(CorsLayer::permissive())
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("Failed to bind server on 0.0.0.0:{}", port))?;

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("Server error occurred")?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    println!("\nStopping inbox server.");
}
