mod captions;
mod language;
mod lenses;
use language::Language;
mod translate;

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State, WebSocketUpgrade},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use lenses::Display;
use serde_json::{Value, json};
use std::{env, path::Path, sync::Arc};
use tokio::sync::Semaphore;

const TO_ENGLISH: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ko.wav"));
const TO_KOREAN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/en.wav"));
fn sample(target: Language) -> &'static [u8] {
    match target {
        Language::English => TO_ENGLISH,
        Language::Korean => TO_KOREAN,
    }
}
#[derive(Clone)]
struct App {
    key: Arc<str>,
    display: Display,
    lock: Arc<Semaphore>,
    host: Arc<str>,
}
fn key() -> Result<Arc<str>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for file in [root.join(".env.local"), root.join("../../.env.local")] {
        if let Ok(vars) = dotenvy::from_path_iter(file) {
            for (key, value) in vars.flatten() {
                if key == "OPENAI_API_KEY" && !value.trim().is_empty() {
                    return Ok(Arc::from(value.trim()));
                }
            }
        }
    }
    env::var("OPENAI_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| Arc::from(s.trim()))
        .context("Set OPENAI_API_KEY locally before starting translation.")
}
fn allowed(headers: &HeaderMap, host: &str, require_origin: bool) -> bool {
    let get = |h| headers.get(h).and_then(|v| v.to_str().ok());
    get(header::HOST) == Some(host)
        && match get(header::ORIGIN) {
            Some(origin) => origin == format!("http://{host}"),
            None => !require_origin && !headers.contains_key(header::ORIGIN),
        }
}
async fn protect(State(app): State<App>, request: Request<Body>, next: Next) -> Response {
    let sensitive = matches!(
        request.uri().path(),
        "/live" | "/restore" | "/language" | "/connect"
    );
    if !allowed(request.headers(), &app.host, sensitive) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        "permissions-policy",
        HeaderValue::from_static("microphone=(self),camera=(),geolocation=()"),
    );
    h.insert("content-security-policy",HeaderValue::from_str(&format!("default-src 'self'; connect-src 'self' ws://{}; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'",app.host)).unwrap());
    response
}

async fn status(State(app): State<App>) -> Json<Value> {
    let mut s = app.display.status().await;
    s["busy"] = json!(app.lock.available_permits() == 0);
    s["sample"] = json!(!sample(app.display.language()).is_empty());
    Json(s)
}
async fn language(State(app): State<App>, body: String) -> StatusCode {
    let Some(target) = Language::from_code(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    app.display.select(target).await;
    StatusCode::NO_CONTENT
}
async fn restore(State(app): State<App>) -> StatusCode {
    let Ok(_guard) = app.lock.try_acquire() else {
        return StatusCode::CONFLICT;
    };
    if app.display.restore().await {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::CONFLICT
    }
}
async fn live(ws: WebSocketUpgrade, State(app): State<App>) -> Response {
    let Ok(guard) = app.lock.clone().try_acquire_owned() else {
        return StatusCode::CONFLICT.into_response();
    };
    ws.max_message_size(4096)
        .max_frame_size(4096)
        .on_upgrade(move |client| async move {
            let _permit = guard;
            translate::run(client, app).await;
        })
}
fn asset(mime: &'static str, text: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, mime)], text)
}
#[tokio::main]
async fn main() -> Result<()> {
    let port: u16 = env::var("TRANSLATE_PORT")
        .unwrap_or_else(|_| "7823".into())
        .parse()?;
    let workbench = env::var("G2_PORT")
        .unwrap_or_else(|_| "7820".into())
        .parse()?;
    let host = format!("127.0.0.1:{port}");
    let state = App {
        key: key()?,
        display: Display::new(workbench),
        lock: Arc::new(Semaphore::new(1)),
        host: Arc::from(host.as_str()),
    };
    state.display.listen();
    let app = Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/style.css",
            get(|| async { asset("text/css", include_str!("../web/style.css")) }),
        )
        .route(
            "/translate.js",
            get(|| async { asset("text/javascript", include_str!("../web/translate.js")) }),
        )
        .route(
            "/pcm.js",
            get(|| async { asset("text/javascript", include_str!("../web/pcm.js")) }),
        )
        .route(
            "/sample.wav",
            get(|State(app): State<App>| async move {
                (
                    [(header::CONTENT_TYPE, "audio/wav")],
                    sample(app.display.language()),
                )
            }),
        )
        .route("/language", post(language))
        .route(
            "/connect",
            post(|State(app): State<App>| async move {
                if app.display.connect().await {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::CONFLICT
                }
            }),
        )
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .route("/status", get(status))
        .route("/restore", post(restore))
        .route("/live", get(live))
        .layer(middleware::from_fn_with_state(state.clone(), protect))
        .with_state(state);
    let socket = tokio::net::TcpListener::bind(&host).await?;
    eprintln!(
        "Live translation at http://{host}/  •  workbench port {workbench}  •  microphone off"
    );
    axum::serve(socket, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_origin_required_to_start_or_restore() {
        let mut h = HeaderMap::new();
        let host = "127.0.0.1:7823";
        h.insert(header::HOST, host.parse().unwrap());
        assert!(allowed(&h, host, false));
        assert!(!allowed(&h, host, true));
        h.insert(header::ORIGIN, "http://127.0.0.1:7820".parse().unwrap());
        assert!(!allowed(&h, host, true));
        h.insert(header::ORIGIN, "http://127.0.0.1:7823".parse().unwrap());
        assert!(allowed(&h, host, true));
        h.insert(header::HOST, "somewhere.invalid".parse().unwrap());
        assert!(!allowed(&h, host, true));
    }
}
