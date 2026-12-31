//! HTTP routes: the dashboard, login, recordings, live view and the JSON API.

use crate::alerts::Alerts;
use crate::auth::{Auth, COOKIE, Session, tokens_match};
use crate::camera::Camera;
use crate::config::Config;
use crate::health;
use crate::library::{self, DATE_FMT, parse_date};
use crate::motion::{self, MotionEvent};
use axum::body::Body;
use axum::extract::{ConnectInfo, MatchedPath, Path, Query, RawQuery, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Extension, Form, Json, Router};
use chrono::{Duration, Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;
use tower::ServiceExt;
use tower_http::services::ServeFile;

pub struct App {
    pub cfg: Arc<Config>,
    pub cameras: Vec<Arc<Camera>>,
    pub auth: Auth,
    pub alerts: Arc<Alerts>,
    pub finisher: Arc<crate::finisher::Finisher>,
    pub exporter: crate::export::Exporter,
    pub tv: crate::tv::Tv,
    pub started: std::time::Instant,
}

type Shared = Arc<App>;

pub fn router(app: Shared) -> Router {
    let protected = Router::new()
        .route("/", get(index))
        .route("/tv", get(tv_page))
        .route("/api/cameras/{id}/picture", get(tv_picture))
        .route("/api/session", get(session_info))
        .route("/api/cameras", get(list_cameras))
        .route("/api/cameras/{id}/start", post(start_camera))
        .route("/api/cameras/{id}/stop", post(stop_camera))
        .route("/api/cameras/{id}/audio", post(set_audio))
        .route("/api/cameras/{id}/zones", post(set_zones))
        .route("/api/cameras/{id}/dates", get(dates))
        .route("/api/cameras/{id}/recordings", get(recordings))
        .route(
            "/api/cameras/{id}/recordings/{file}",
            get(recording_file).delete(delete_recording),
        )
        .route("/api/cameras/{id}/events", get(events))
        .route(
            "/api/cameras/{id}/people/{date}/{file}",
            get(person_picture),
        )
        .route("/api/people", get(people))
        .route("/api/push", get(push_info))
        .route("/api/push/register", post(push_register))
        .route("/api/push/unregister", post(push_unregister))
        .route("/api/cameras/{id}/live/{file}", get(live_file))
        .route("/api/cameras/{id}/thumbs/{file}", get(thumbnail))
        .route("/api/cameras/{id}/verify", get(verify))
        .route("/api/cameras/{id}/export", post(export_clip))
        .route("/api/exports", get(list_exports))
        .route("/api/exports/{file}", get(export_file))
        .route("/api/health", get(health_details))
        .route("/api/alerts/test", post(test_alert))
        .route("/api/alerts/arm", post(arm))
        .route("/api/alerts/disarm", post(disarm))
        .route("/api/alerts/summary", post(set_summary_time))
        .route("/api/alerts/summary/send", post(send_summary))
        .route("/logout", post(logout))
        .route_layer(middleware::from_fn_with_state(app.clone(), require_login));

    Router::new()
        .merge(protected)
        .route("/login", get(login_page).post(login))
        .route("/api/login", post(api_login))
        .route("/health", get(health))
        .route("/static/{file}", get(static_file))
        .layer(middleware::from_fn(security_headers))
        .with_state(app)
}

// ===================== errors =====================

struct ApiError(StatusCode, &'static str);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

fn camera(app: &App, id: &str) -> Result<Arc<Camera>, ApiError> {
    app.cameras
        .iter()
        .find(|c| c.id() == id)
        .cloned()
        .ok_or(ApiError(StatusCode::NOT_FOUND, "unknown camera"))
}

// ===================== security =====================

#[derive(Clone)]
struct SessionToken(String);

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

/// A browser always sends Origin on a cross-site POST, so a mismatch with
/// Host means another site is trying to submit to us. Some browsers, on TVs
/// mostly, hide the origin of our own page ("null"); its address in Referer
/// then says the same, and another site can't make a browser put ours there.
fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let is_ours = |url: &str| {
        let rest = url.split_once("://").map(|(_, r)| r).unwrap_or("");
        let from = rest.split(['/', '?', '#']).next().unwrap_or("");
        !host.is_empty() && from.eq_ignore_ascii_case(host)
    };
    is_ours(origin)
        || headers
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(is_ours)
}

/// What a TV's sign-in may use: the TV page and what it shows, and signing
/// out. Anyone in the room can pick up the remote, so no recordings, no
/// settings, and nothing that changes anything.
const TV_MAY: [&str; 5] = [
    "/tv",
    "/api/cameras",
    "/api/cameras/{id}/picture",
    "/api/session",
    "/logout",
];

async fn require_login(State(app): State<Shared>, mut req: Request, next: Next) -> Response {
    let token = cookie_value(req.headers(), COOKIE);
    let Some((token, session)) = token.and_then(|t| app.auth.session(&t).map(|s| (t, s))) else {
        if req.uri().path().starts_with("/api/") {
            return ApiError(StatusCode::UNAUTHORIZED, "login required").into_response();
        }
        let to = if req.uri().path() == "/tv" {
            "/login?tv"
        } else {
            "/login"
        };
        return Redirect::to(to).into_response();
    };
    if session.view_only {
        let route = req.extensions().get::<MatchedPath>().map(|p| p.as_str());
        if route == Some("/") {
            return Redirect::to("/tv").into_response();
        }
        if !route.is_some_and(|r| TV_MAY.contains(&r)) {
            return ApiError(StatusCode::FORBIDDEN, "this sign-in can only watch").into_response();
        }
    }
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        let token_ok = req
            .headers()
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| tokens_match(t, &session.csrf));
        if !token_ok || !same_origin(req.headers()) {
            return ApiError(StatusCode::FORBIDDEN, "missing or wrong CSRF token").into_response();
        }
    }
    req.extensions_mut().insert(session);
    req.extensions_mut().insert(SessionToken(token));
    next.run(req).await
}

const CSP: &str = "default-src 'self'; script-src 'self' https://cdn.jsdelivr.net; style-src 'self'; \
img-src 'self' data:; media-src 'self' blob:; worker-src 'self' blob:; connect-src 'self'; \
frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

async fn security_headers(req: Request, next: Next) -> Response {
    let is_api = req.uri().path().starts_with("/api/");
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    let mut set = |name: &'static str, value: &'static str| {
        if !h.contains_key(name) {
            h.insert(name, HeaderValue::from_static(value));
        }
    };
    set("x-content-type-options", "nosniff");
    set("x-frame-options", "DENY");
    // Not "no-referrer": with that, browsers hide where our own sign-in form
    // was sent from, and it's refused.
    set("referrer-policy", "same-origin");
    set("content-security-policy", CSP);
    if is_api {
        set("cache-control", "no-store");
    }
    res
}

fn session_cookie(app: &App, token: &str, max_age_secs: u64) -> HeaderValue {
    let secure = if app.cfg.https || app.auth.secure_cookies() {
        "; Secure"
    } else {
        ""
    };
    HeaderValue::from_str(&format!(
        "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age_secs}{secure}"
    ))
    .expect("cookie is ASCII")
}

// ===================== pages and login =====================

const INDEX_HTML: &str = include_str!("../static/index.html");
const LOGIN_HTML: &str = include_str!("../static/login.html");
const APP_JS: &str = include_str!("../static/app.js");
const STYLE_CSS: &str = include_str!("../static/style.css");
const LOGIN_JS: &str = include_str!("../static/login.js");
const TV_HTML: &str = include_str!("../static/tv.html");
const TV_JS: &str = include_str!("../static/tv.js");
const TV_CSS: &str = include_str!("../static/tv.css");
const TV_LOGIN_HTML: &str = include_str!("../static/tv-login.html");

fn page(body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

async fn index() -> Response {
    page(INDEX_HTML)
}

/// `/login?tv` and `/login?tv&error` are the TV's own sign-in page.
fn for_tv(query: &RawQuery) -> bool {
    query
        .0
        .as_deref()
        .is_some_and(|q| q.split('&').any(|p| p == "tv"))
}

async fn login_page(query: RawQuery) -> Response {
    page(if for_tv(&query) {
        TV_LOGIN_HTML
    } else {
        LOGIN_HTML
    })
}

async fn tv_page() -> Response {
    page(TV_HTML)
}

/// The camera's next picture for the TV page. Waits for it, so a page that
/// asks again after each one keeps pace with the camera.
async fn tv_picture(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    camera(&app, &id)?;
    let jpeg = app.tv.next_picture(&id).await.ok_or(ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "no picture right now",
    ))?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], jpeg).into_response())
}

async fn static_file(Path(file): Path<String>) -> Response {
    let (ct, body) = match file.as_str() {
        "app.js" => ("text/javascript; charset=utf-8", APP_JS),
        "style.css" => ("text/css; charset=utf-8", STYLE_CSS),
        "login.js" => ("text/javascript; charset=utf-8", LOGIN_JS),
        "tv.js" => ("text/javascript; charset=utf-8", TV_JS),
        "tv.css" => ("text/css; charset=utf-8", TV_CSS),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    (
        [
            (header::CONTENT_TYPE, ct),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

#[derive(Deserialize)]
struct LoginForm {
    username: String,
    password: String,
}

/// Checks a username and password, with the same lockout for the web page
/// and the phone app. Err(true) means this address is locked out.
async fn check_login(app: &Shared, ip: std::net::IpAddr, user: &str, pw: &str) -> Result<(), bool> {
    if !app.auth.begin_login(ip) {
        return Err(true);
    }
    let ok = if user.len() > 128 || pw.len() > 1024 {
        false
    } else {
        let _slot = app.auth.verify_slots.acquire().await;
        let app2 = app.clone();
        let (user, pw) = (user.to_string(), pw.to_string());
        tokio::task::spawn_blocking(move || app2.auth.verify(&user, &pw))
            .await
            .unwrap_or(false)
    };
    if !ok {
        tracing::warn!("login: failed attempt from {ip}");
        let locked = app.auth.login_failed(ip);
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        return Err(locked);
    }
    app.auth.login_succeeded(ip);
    tracing::info!("login: {user} signed in from {ip}");
    Ok(())
}

async fn login(
    State(app): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    query: RawQuery,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    let tv = for_tv(&query);
    let again = |why: &str| {
        let tv = if tv { "tv&" } else { "" };
        Redirect::to(&format!("/login?{tv}{why}")).into_response()
    };
    if !same_origin(&headers) {
        tracing::warn!(
            "login: refused a form from {} that came from {:?}, not from our own page",
            addr.ip(),
            headers.get(header::ORIGIN)
        );
        return again("elsewhere");
    }
    if let Err(locked) = check_login(&app, addr.ip(), &form.username, &form.password).await {
        return again(if locked { "locked" } else { "error" });
    }
    let (token, _) = app.auth.create_session(tv);
    let cookie = session_cookie(&app, &token, app.auth.session_max_age(tv).as_secs());
    let mut res = Redirect::to(if tv { "/tv" } else { "/" }).into_response();
    res.headers_mut().insert(header::SET_COOKIE, cookie);
    res
}

/// JSON login for the phone app: sets the same session cookie and returns
/// the CSRF token to send with every change.
async fn api_login(
    State(app): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(form): Json<LoginForm>,
) -> Response {
    if !same_origin(&headers) {
        return ApiError(StatusCode::FORBIDDEN, "wrong origin").into_response();
    }
    if let Err(locked) = check_login(&app, addr.ip(), &form.username, &form.password).await {
        return if locked {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "too many failed logins, try again later",
            )
        } else {
            ApiError(StatusCode::UNAUTHORIZED, "wrong username or password")
        }
        .into_response();
    }
    let (token, session) = app.auth.create_session(false);
    let cookie = session_cookie(&app, &token, app.auth.session_max_age(false).as_secs());
    let mut res =
        Json(json!({ "username": session.username, "csrfToken": session.csrf })).into_response();
    res.headers_mut().insert(header::SET_COOKIE, cookie);
    res
}

async fn logout(State(app): State<Shared>, Extension(token): Extension<SessionToken>) -> Response {
    app.auth.end_session(&token.0);
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut()
        .insert(header::SET_COOKIE, session_cookie(&app, "", 0));
    res
}

async fn session_info(Extension(s): Extension<Session>) -> Json<serde_json::Value> {
    Json(json!({ "username": s.username, "csrfToken": s.csrf }))
}

// ===================== health =====================

async fn system_health(app: &Shared) -> health::SystemHealth {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        health::system_health(
            &app.cfg,
            &app.cameras,
            &app.alerts,
            app.finisher.backup_status(),
            app.started,
        )
    })
    .await
    .expect("health check")
}

/// Short, public health check for uptime monitors: 200 when everything is
/// fine, 503 when a camera or the drive needs attention.
async fn health(State(app): State<Shared>) -> Response {
    let h = system_health(&app).await;
    let cameras: serde_json::Map<String, serde_json::Value> = h
        .cameras
        .iter()
        .map(|c| (c.id.clone(), json!(c.status)))
        .collect();
    let code = if h.ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let body = json!({
        "ok": h.ok,
        "diskFreePercent": h.storage.free_percent,
        "storageReady": h.storage.ready,
        "cameras": cameras,
    });
    (code, Json(body)).into_response()
}

/// Full health details for the dashboard (login required).
async fn health_details(State(app): State<Shared>) -> Json<health::SystemHealth> {
    Json(system_health(&app).await)
}

#[derive(Deserialize)]
struct TestAlertQuery {
    camera: Option<String>,
}

async fn test_alert(
    State(app): State<Shared>,
    Query(q): Query<TestAlertQuery>,
) -> Result<Json<serde_json::Value>, Response> {
    let cam = match q.camera.as_deref().filter(|c| !c.is_empty()) {
        Some(id) => Some(camera(&app, id).map_err(IntoResponse::into_response)?),
        None => None,
    };
    match app.alerts.test(cam.as_deref()).await {
        Ok(msg) => Ok(Json(json!({ "ok": true, "message": msg }))),
        Err((code, e)) => Err((
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY),
            Json(json!({ "ok": false, "error": e })),
        )
            .into_response()),
    }
}

async fn set_armed(app: &App, armed: bool) -> Json<serde_json::Value> {
    let warning = app.alerts.set_armed(armed).err();
    Json(json!({ "armed": app.alerts.armed(), "warning": warning }))
}

#[derive(Deserialize)]
struct SummaryBody {
    /// "07:00", or "" to turn it off.
    time: String,
}

/// Sets when the morning summary goes out, or turns it off.
async fn set_summary_time(
    State(app): State<Shared>,
    Json(body): Json<SummaryBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let warning = app
        .alerts
        .summary
        .set_time(&body.time)
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "the time should look like 07:00"))?;
    Ok(Json(
        json!({ "time": app.alerts.summary.time(), "warning": warning }),
    ))
}

/// Sends the summary of the last 24 hours now, and returns its text.
async fn send_summary(State(app): State<Shared>) -> Result<Json<serde_json::Value>, ApiError> {
    if !app.alerts.summary.may_send_now() {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "one summary every 30 seconds",
        ));
    }
    let (title, body) = crate::summary::build(
        app.cfg.clone(),
        app.cameras.clone(),
        app.finisher.backup_status(),
    )
    .await;
    let sent = app.cfg.alerts.enabled && !app.alerts.services().is_empty();
    if sent {
        app.alerts
            .send(crate::summary::alert(title.clone(), body.clone()));
    }
    Ok(Json(json!({ "title": title, "body": body, "sent": sent })))
}

async fn arm(State(app): State<Shared>) -> Json<serde_json::Value> {
    set_armed(&app, true).await
}

async fn disarm(State(app): State<Shared>) -> Json<serde_json::Value> {
    set_armed(&app, false).await
}

// ===================== cameras =====================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CameraInfo {
    id: String,
    name: String,
    status: crate::camera::Status,
    enabled: bool,
    live: bool,
    motion_enabled: bool,
    last_motion: Option<NaiveDateTime>,
    schedule: Option<String>,
    audio: bool,
    /// Watch zones for person detection (empty: the whole picture).
    zones: Vec<crate::zones::Zone>,
}

fn camera_info(app: &App, c: &Camera) -> CameraInfo {
    CameraInfo {
        id: c.id().to_string(),
        name: c.cfg.display_name().to_string(),
        status: c.status(),
        enabled: c.is_wanted(),
        live: c.live_ready(),
        motion_enabled: app.cfg.motion_on(&c.cfg),
        last_motion: c.last_motion(),
        schedule: c.cfg.record_hours.clone(),
        audio: c.audio(),
        zones: c.zones(),
    }
}

#[derive(Deserialize)]
struct AudioBody {
    on: bool,
}

/// Turns a camera's sound recording on or off. Takes effect at once (the
/// recording restarts) and is remembered across restarts.
async fn set_audio(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(body): Json<AudioBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let c = camera(&app, &id)?;
    c.set_audio(body.on);
    let warning = crate::camera::save_audio(&app.cfg, &id, body.on)
        .err()
        .map(|e| {
            tracing::warn!("[{id}] couldn't save the sound setting: {e}");
            format!(
                "couldn't save the setting in {}, so it lasts until the app restarts",
                app.cfg.state_dir().display()
            )
        });
    Ok(Json(json!({ "audio": c.audio(), "warning": warning })))
}

#[derive(Deserialize)]
struct ZonesBody {
    zones: Vec<crate::zones::Zone>,
}

/// Sets where on a camera's picture a person counts. Takes effect at the
/// next person check and is remembered across restarts.
async fn set_zones(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(body): Json<ZonesBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let c = camera(&app, &id)?;
    crate::zones::check(&body.zones).map_err(|_| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "zones must lie inside the picture, at most 8 per camera",
        )
    })?;
    c.set_zones(body.zones.clone());
    tracing::info!("[{id}] watch zones: {}", body.zones.len());
    let warning = crate::camera::save_zones(&app.cfg, &id, &body.zones)
        .err()
        .map(|e| {
            tracing::warn!("[{id}] couldn't save the watch zones: {e}");
            format!(
                "couldn't save the zones in {}, so they last until the app restarts",
                app.cfg.state_dir().display()
            )
        });
    Ok(Json(json!({ "zones": c.zones(), "warning": warning })))
}

async fn list_cameras(State(app): State<Shared>) -> Json<Vec<CameraInfo>> {
    Json(app.cameras.iter().map(|c| camera_info(&app, c)).collect())
}

async fn start_camera(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<CameraInfo>, ApiError> {
    let c = camera(&app, &id)?;
    tracing::info!("[{id}] start requested");
    c.start();
    Ok(Json(camera_info(&app, &c)))
}

async fn stop_camera(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<CameraInfo>, ApiError> {
    let c = camera(&app, &id)?;
    tracing::info!("[{id}] stop requested");
    c.stop();
    Ok(Json(camera_info(&app, &c)))
}

// ===================== recordings and events =====================

#[derive(Deserialize)]
struct DateQuery {
    date: String,
}

async fn dates(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<Vec<String>>, ApiError> {
    let c = camera(&app, &id)?;
    let root = app.cfg.recordings_dir.clone();
    let list = tokio::task::spawn_blocking(move || library::list_dates(&root, c.id()))
        .await
        .unwrap_or_default();
    Ok(Json(
        list.iter()
            .map(|d| d.format(DATE_FMT).to_string())
            .collect(),
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EventInfo {
    #[serde(flatten)]
    event: MotionEvent,
    ongoing: bool,
}

fn events_for(app: &App, c: &Camera, date: chrono::NaiveDate) -> Vec<EventInfo> {
    let mut list: Vec<EventInfo> = motion::read_events(&app.cfg.recordings_dir, c.id(), date)
        .into_iter()
        .map(|event| EventInfo {
            event,
            ongoing: false,
        })
        .collect();
    if let Some(ev) = c.ongoing_event().filter(|e| e.start.date() == date) {
        list.push(EventInfo {
            event: ev,
            ongoing: true,
        });
    }
    list
}

async fn events(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<DateQuery>,
) -> Result<Json<Vec<EventInfo>>, ApiError> {
    let c = camera(&app, &id)?;
    let date =
        parse_date(&q.date).ok_or(ApiError(StatusCode::BAD_REQUEST, "date must be YYYY-MM-DD"))?;
    let app2 = app.clone();
    let list = tokio::task::spawn_blocking(move || events_for(&app2, &c, date))
        .await
        .unwrap_or_default();
    Ok(Json(list))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SegmentInfo {
    file: String,
    start: NaiveDateTime,
    end: NaiveDateTime,
    size_bytes: u64,
    motion: bool,
    thumbnail: bool,
    /// "done", "waiting", "failed", or null when it isn't being backed up.
    backup: Option<crate::finisher::BackupState>,
    /// A person was seen during this clip.
    person: bool,
}

async fn recordings(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<DateQuery>,
) -> Result<Json<Vec<SegmentInfo>>, ApiError> {
    let c = camera(&app, &id)?;
    let date =
        parse_date(&q.date).ok_or(ApiError(StatusCode::BAD_REQUEST, "date must be YYYY-MM-DD"))?;
    let app2 = app.clone();
    let list = tokio::task::spawn_blocking(move || {
        let segs = library::list_segments(&app2.cfg.recordings_dir, c.id(), date);
        let evs = events_for(&app2, &c, date);
        let seg_len = Duration::seconds(app2.cfg.recording.segment_seconds as i64);
        let now = Local::now().naive_local();
        let mut done_by_folder = std::collections::HashMap::new();
        // A clip can start late the day before, so look a day either side.
        let seen: Vec<NaiveDateTime> = [date.pred_opt(), Some(date), date.succ_opt()]
            .into_iter()
            .flatten()
            .flat_map(|d| crate::sightings::read(&app2.cfg.recordings_dir, c.id(), d))
            .map(|s| s.at)
            .collect();
        let mut out = Vec::with_capacity(segs.len());
        for (i, s) in segs.iter().enumerate() {
            let mut end = s.start + seg_len;
            if let Some(next) = segs.get(i + 1) {
                end = end.min(next.start);
            }
            end = end.min(now.max(s.start));
            let motion = evs
                .iter()
                .any(|e| e.event.start < end && e.event.end >= s.start);
            let path = library::find_segment(&app2.cfg.recordings_dir, c.id(), &s.file);
            let thumbnail = path
                .as_ref()
                .map(|p| crate::finisher::thumb_path(p))
                .and_then(|t| std::fs::metadata(t).ok())
                .is_some_and(|m| m.len() > 0);
            let backup = path.as_ref().and_then(|p| {
                let folder = p.parent()?.to_path_buf();
                let done = done_by_folder
                    .entry(folder.clone())
                    .or_insert_with(|| crate::finisher::backed_up_in(&folder));
                app2.finisher.backup_state(p, done)
            });
            let person = seen.iter().any(|t| *t >= s.start && *t < end);
            out.push(SegmentInfo {
                person,
                thumbnail,
                backup,
                file: s.file.clone(),
                start: s.start,
                end,
                size_bytes: s.size_bytes,
                motion,
            });
        }
        out
    })
    .await
    .unwrap_or_default();
    Ok(Json(list))
}

#[derive(Deserialize)]
struct DownloadQuery {
    download: Option<String>,
}

async fn serve_file(
    path: std::path::PathBuf,
    req: Request,
    content_type: &'static str,
) -> Response {
    match ServeFile::new(path).oneshot(req).await {
        Ok(res) => {
            let mut res = res.map(Body::new);
            res.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            res
        }
        Err(never) => match never {},
    }
}

async fn recording_file(
    State(app): State<Shared>,
    Path((id, file)): Path<(String, String)>,
    Query(q): Query<DownloadQuery>,
    req: Request,
) -> Result<Response, ApiError> {
    let c = camera(&app, &id)?;
    let root = app.cfg.recordings_dir.clone();
    let f = file.clone();
    let path = tokio::task::spawn_blocking(move || library::find_segment(&root, c.id(), &f))
        .await
        .ok()
        .flatten()
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such recording"))?;
    let mut res = serve_file(path, req, "video/mp4").await;
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if q.download.is_some() {
        // `id` and `file` were validated above, so they're safe in a header.
        let v = format!("attachment; filename=\"{id}_{file}\"");
        if let Ok(v) = HeaderValue::from_str(&v) {
            res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
        }
    }
    Ok(res)
}

/// Deletes one finished clip. The clip still being written is refused.
async fn delete_recording(
    State(app): State<Shared>,
    Path((id, file)): Path<(String, String)>,
    Extension(session): Extension<Session>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let c = camera(&app, &id)?;
    let root = app.cfg.recordings_dir.clone();
    let f = file.clone();
    let by = session.username.clone();
    let result = tokio::task::spawn_blocking(move || {
        let path = library::find_segment(&root, c.id(), &f)
            .ok_or(ApiError(StatusCode::NOT_FOUND, "no such recording"))?;
        let written_lately = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|age| age < std::time::Duration::from_secs(60));
        if written_lately {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "this clip is still being recorded; try again once it has finished",
            ));
        }
        crate::finisher::delete_clip(&path, &by).map_err(|e| {
            tracing::warn!("couldn't delete {}: {e}", path.display());
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "couldn't delete the clip",
            )
        })
    })
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "couldn't delete the clip",
        )
    })?;
    result?;
    tracing::info!("[{id}] {} deleted {file}", session.username);
    Ok(Json(json!({ "deleted": file })))
}

async fn live_file(
    State(app): State<Shared>,
    Path((id, file)): Path<(String, String)>,
    req: Request,
) -> Result<Response, ApiError> {
    let c = camera(&app, &id)?;
    if !app.cfg.live.enabled || !library::is_live_file(&file) {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such file"));
    }
    let path = app.cfg.live.dir.join(c.id()).join(&file);
    if !path.is_file() {
        return Err(ApiError(StatusCode::NOT_FOUND, "live view isn't running"));
    }
    let ct = if file.ends_with(".m3u8") {
        "application/vnd.apple.mpegurl"
    } else {
        "video/mp2t"
    };
    let mut res = serve_file(path, req, ct).await;
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

// ===================== people and app alerts =====================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PersonInfo {
    camera: String,
    camera_name: String,
    date: String,
    #[serde(flatten)]
    sighting: crate::sightings::Sighting,
}

/// Everyone seen on a day, all cameras, newest first.
async fn people(
    State(app): State<Shared>,
    Query(q): Query<DateQuery>,
) -> Result<Json<Vec<PersonInfo>>, ApiError> {
    let date =
        parse_date(&q.date).ok_or(ApiError(StatusCode::BAD_REQUEST, "date must be YYYY-MM-DD"))?;
    let app2 = app.clone();
    let list = tokio::task::spawn_blocking(move || {
        let mut out: Vec<PersonInfo> = app2
            .cameras
            .iter()
            .flat_map(|c| {
                crate::sightings::read(&app2.cfg.recordings_dir, c.id(), date)
                    .into_iter()
                    .map(|s| PersonInfo {
                        camera: c.id().to_string(),
                        camera_name: c.cfg.display_name().to_string(),
                        date: date.format(DATE_FMT).to_string(),
                        sighting: s,
                    })
            })
            .collect();
        out.sort_by_key(|p| std::cmp::Reverse(p.sighting.at));
        out
    })
    .await
    .unwrap_or_default();
    Ok(Json(list))
}

async fn person_picture(
    State(app): State<Shared>,
    Path((id, date, file)): Path<(String, String, String)>,
    req: Request,
) -> Result<Response, ApiError> {
    let c = camera(&app, &id)?;
    let date = parse_date(&date).ok_or(ApiError(StatusCode::NOT_FOUND, "no such picture"))?;
    let root = app.cfg.recordings_dir.clone();
    let path = tokio::task::spawn_blocking(move || {
        crate::sightings::picture_path(&root, c.id(), date, &file)
    })
    .await
    .ok()
    .flatten()
    .ok_or(ApiError(StatusCode::NOT_FOUND, "no such picture"))?;
    let mut res = serve_file(path, req, "image/jpeg").await;
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(res)
}

async fn push_info(State(app): State<Shared>) -> Json<serde_json::Value> {
    Json(json!({
        "appAlerts": app.alerts.app_alerts(),
        "alertsOn": app.cfg.alerts.enabled,
        "personDetection": app.alerts.detecting(),
        "phones": app.alerts.phones.count(),
    }))
}

#[derive(Deserialize)]
struct PushBody {
    token: String,
}

async fn push_register(
    State(app): State<Shared>,
    Extension(session): Extension<Session>,
    Json(b): Json<PushBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !crate::fcm::valid_token(&b.token) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "that isn't a phone token",
        ));
    }
    app.alerts
        .phones
        .add(&b.token, &session.username)
        .map_err(|e| {
            tracing::warn!("couldn't save a phone for app alerts: {e}");
            ApiError(StatusCode::INTERNAL_SERVER_ERROR, "couldn't save the phone")
        })?;
    tracing::info!("{} turned on app alerts on a phone", session.username);
    Ok(Json(
        json!({ "ok": true, "appAlerts": app.alerts.app_alerts() }),
    ))
}

async fn push_unregister(
    State(app): State<Shared>,
    Json(b): Json<PushBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let removed = app.alerts.phones.remove(&b.token).unwrap_or(false);
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

// ===================== thumbnails, verify and export =====================

async fn thumbnail(
    State(app): State<Shared>,
    Path((id, file)): Path<(String, String)>,
    req: Request,
) -> Result<Response, ApiError> {
    let c = camera(&app, &id)?;
    let root = app.cfg.recordings_dir.clone();
    let path = tokio::task::spawn_blocking(move || {
        library::find_segment(&root, c.id(), &file)
            .map(|p| crate::finisher::thumb_path(&p))
            .filter(|t| std::fs::metadata(t).is_ok_and(|m| m.len() > 0))
    })
    .await
    .ok()
    .flatten()
    .ok_or(ApiError(StatusCode::NOT_FOUND, "no thumbnail yet"))?;
    let mut res = serve_file(path, req, "image/jpeg").await;
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(res)
}

/// Re-hashes a day's clips and checks them against the hash chain.
async fn verify(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<DateQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let c = camera(&app, &id)?;
    let date =
        parse_date(&q.date).ok_or(ApiError(StatusCode::BAD_REQUEST, "date must be YYYY-MM-DD"))?;
    let root = app.cfg.recordings_dir.clone();
    let folders = tokio::task::spawn_blocking(move || {
        // A day's clips can sit in the folder before it (just after midnight).
        [date - Duration::days(1), date]
            .iter()
            .filter(|d| library::date_dir(&root, c.id(), **d).is_dir())
            .map(|d| crate::finisher::verify_folder(&root, c.id(), *d))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    use crate::finisher::ClipState;
    let count = |st: ClipState| {
        folders
            .iter()
            .flat_map(|f| &f.clips)
            .filter(|c| c.state == st)
            .count()
    };
    let ok = folders.iter().all(|f| f.chain_intact)
        && count(ClipState::Changed) == 0
        && count(ClipState::Missing) == 0;
    Ok(Json(json!({
        "ok": ok,
        "matching": count(ClipState::Ok),
        "changed": count(ClipState::Changed),
        "missing": count(ClipState::Missing),
        "notHashed": count(ClipState::NotHashed),
        "deleted": count(ClipState::Deleted),
        "folders": folders,
    })))
}

#[derive(Deserialize)]
struct ExportRequest {
    from: NaiveDateTime,
    to: NaiveDateTime,
}

async fn export_clip(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(req): Json<ExportRequest>,
) -> Response {
    let c = match camera(&app, &id) {
        Ok(c) => c,
        Err(e) => return e.into_response(),
    };
    match app.exporter.export(&app.cfg, &c, req.from, req.to).await {
        Ok(info) => Json(info).into_response(),
        Err((code, msg)) => (
            StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(json!({ "error": msg })),
        )
            .into_response(),
    }
}

async fn list_exports(State(app): State<Shared>) -> Json<Vec<serde_json::Value>> {
    let cfg = app.cfg.clone();
    Json(
        tokio::task::spawn_blocking(move || crate::export::list(&cfg))
            .await
            .unwrap_or_default(),
    )
}

async fn export_file(
    State(app): State<Shared>,
    Path(file): Path<String>,
    req: Request,
) -> Result<Response, ApiError> {
    if !crate::export::valid_name(&file) {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such export"));
    }
    let path = crate::export::dir(&app.cfg).join(&file);
    if !path.is_file() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such export"));
    }
    let ct = if file.ends_with(".txt") {
        "text/plain; charset=utf-8"
    } else {
        "video/mp4"
    };
    let mut res = serve_file(path, req, ct).await;
    // The name was checked above, so it's safe in a header.
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{file}\"")) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_check() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("192.168.31.10:8080"));
        assert!(same_origin(&h));
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://192.168.31.10:8080"),
        );
        assert!(same_origin(&h));
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!same_origin(&h));
        // A TV that hides where the form came from, but still says which page.
        h.insert(header::ORIGIN, HeaderValue::from_static("null"));
        assert!(!same_origin(&h));
        let referer = |v| HeaderValue::from_static(v);
        h.insert(
            header::REFERER,
            referer("https://192.168.31.10:8080/login?tv"),
        );
        assert!(same_origin(&h));
        h.insert(
            header::REFERER,
            referer("https://evil.example/192.168.31.10:8080"),
        );
        assert!(!same_origin(&h));
    }

    #[test]
    fn tv_sign_in_page() {
        let q = |s: &str| for_tv(&RawQuery(Some(s.into())));
        assert!(q("tv") && q("tv&error"));
        assert!(!q("error") && !q("tvs") && !for_tv(&RawQuery(None)));
    }

    #[test]
    fn reads_cookie() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("a=1; lsc_session=abc; b=2"),
        );
        assert_eq!(cookie_value(&h, "lsc_session").as_deref(), Some("abc"));
        assert_eq!(cookie_value(&h, "missing"), None);
    }
}
