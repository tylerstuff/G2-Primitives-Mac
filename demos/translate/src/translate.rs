//! Continuous audio over a single translation socket, with no voice playback.
//! Only the output transcript reaches the Mac preview or G2.
use super::{App, captions::Captions, language::Language};
use axum::extract::ws::{Message as Browser, WebSocket};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    net::TcpStream,
    sync::watch,
    time::{Instant, MissedTickBehavior, interval, sleep_until, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Error as WsError, Message as Up, client::IntoClientRequest},
};
const ENDPOINT: &str = "wss://api.openai.com/v1/realtime/translations?model=gpt-realtime-translate";
const LIMIT: Duration = Duration::from_secs(600);
const IDLE: Duration = Duration::from_secs(6);
const DRAIN: Duration = Duration::from_secs(12);
const CHUNK: usize = 1920; // 40 ms mono PCM16 at 24 kHz.
type Remote = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Outcome<T> = Result<T, &'static str>;
const DISCONNECTED: &str = "The translation connection closed. Start again to reconnect.";
const LOCAL: &str = "The browser disconnected.";

pub async fn run(mut browser: WebSocket, app: App) {
    // A stray WebSocket handshake never starts a paid session.
    let Some(Ok(Browser::Text(open))) = timeout(Duration::from_secs(6), browser.recv())
        .await
        .ok()
        .flatten()
    else {
        return;
    };
    if open != "start" {
        return;
    }
    let (screens, finished) = app.display.writer();
    let result = stream(&mut browser, &app, &screens).await;
    drop(screens);
    let _ = timeout(Duration::from_secs(3), finished).await;
    match result {
        Err(LOCAL) => (),
        Err(message) => {
            let _ = tell(&mut browser, json!({"type":"error","message":message})).await;
        }
        Ok(()) => {
            let _ = tell(&mut browser, json!({"type":"done"})).await;
        }
    }
    let _ = browser.send(Browser::Close(None)).await;
}

fn rejected(status: u16) -> &'static str {
    match status {
        401 => "OpenAI rejected the local API key.",
        403 | 404 => "This project cannot use gpt-realtime-translate.",
        429 => "OpenAI’s rate or usage limit was reached.",
        _ => "Could not open the translation session. Check your connection.",
    }
}
fn upstream_error(value: &Value) -> &'static str {
    match value["error"]["code"].as_str().unwrap_or("") {
        "insufficient_quota" | "rate_limit_exceeded" => rejected(429),
        "invalid_api_key" => rejected(401),
        "model_not_found" | "permission_denied" => rejected(403),
        _ => "OpenAI could not process this translation session.",
    }
}
fn settings(target: Language) -> Value {
    json!({"type":"session.update","session":{"audio":{"output":{"language":target.code()}}}})
}
async fn connect(key: &str, target: Language) -> Outcome<Remote> {
    let mut req = ENDPOINT.into_client_request().map_err(|_| DISCONNECTED)?;
    let mut auth =
        tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| rejected(401))?;
    auth.set_sensitive(true);
    req.headers_mut().insert("authorization", auth);
    let (mut remote, _) = connect_async(req).await.map_err(|e| match e {
        WsError::Http(r) => rejected(r.status().as_u16()),
        _ => rejected(0),
    })?;
    let mut created = false;
    loop {
        let Some(Ok(event)) = remote.next().await else {
            return Err(DISCONNECTED);
        };
        if matches!(event, Up::Close(_)) {
            return Err(DISCONNECTED);
        }
        let Up::Text(t) = event else {
            continue;
        };
        let v: Value = serde_json::from_str(&t).map_err(|_| DISCONNECTED)?;
        match v["type"].as_str() {
            Some("session.created") if !created => {
                created = true;
                write(&mut remote, settings(target)).await?;
            }
            Some("session.updated") if created => {
                if v.pointer("/session/audio/output/language")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s != target.code())
                {
                    return Err("This subtitle language was unavailable.");
                }
                return Ok(remote);
            }
            Some("error") => return Err(upstream_error(&v)),
            _ => {}
        }
    }
}
async fn tell(browser: &mut WebSocket, data: Value) -> Outcome<()> {
    timeout(
        Duration::from_secs(2),
        browser.send(Browser::Text(data.to_string().into())),
    )
    .await
    .map_err(|_| LOCAL)?
    .map_err(|_| LOCAL)
}
async fn write(remote: &mut Remote, data: Value) -> Outcome<()> {
    timeout(
        Duration::from_secs(3),
        remote.send(Up::Text(data.to_string().into())),
    )
    .await
    .map_err(|_| DISCONNECTED)?
    .map_err(|_| DISCONNECTED)
}
async fn paint(
    browser: &mut WebSocket,
    screens: &watch::Sender<(Language, String)>,
    language: Language,
    pending: &mut Option<String>,
) -> Outcome<()> {
    if let Some(text) = pending.take() {
        screens.send_replace((language, text.clone()));
        tell(browser, json!({"type":"caption","text":text})).await?;
    }
    Ok(())
}

async fn stream(
    browser: &mut WebSocket,
    app: &App,
    screens: &watch::Sender<(Language, String)>,
) -> Outcome<()> {
    let mut choice = app.display.subscribe();
    let mut language = *choice.borrow_and_update();
    let mut switching: Option<Language> = None;
    let mut remote = tokio::select! {
        _=browser.recv()=>return Ok(()),
        result=timeout(Duration::from_secs(12),connect(&app.key,language))=>result.map_err(|_|"OpenAI took too long to connect.")??,
    };
    tell(
        browser,
        json!({"type":"ready","seconds":LIMIT.as_secs(),"target":language.code()}),
    )
    .await?;
    let mut caps = Captions::default();
    let mut pending = None;
    let mut next_frame = interval(Duration::from_millis(90));
    next_frame.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let start = Instant::now();
    let mut last = start;
    let mut chunks = 0u64;
    let mut end = start + LIMIT;
    let mut closing = false;
    loop {
        let deadline = if closing { end } else { end.min(last + IDLE) };
        let stop = tokio::select! {
            changed=choice.changed(),if !closing && switching.is_none()=>{
                changed.map_err(|_|LOCAL)?;
                let next=*choice.borrow_and_update();
                if next!=language {
                    pending=None;
                    switching=Some(next);
                    write(&mut remote,settings(next)).await?;
                }
                false
            },
            event=browser.recv()=>match event{
                Some(Ok(Browser::Binary(buf))) if !closing=>{
                    if buf.len()!=CHUNK {return Err("Unexpected microphone format.");}
                    chunks+=1;
                    if chunks>15_000 || chunks*40>start.elapsed().as_millis() as u64+2400 {return Err("Audio arrived too quickly. Please start again.");}
                    last=Instant::now();
                    write(&mut remote,json!({"type":"session.input_audio_buffer.append","audio":STANDARD.encode(buf)})).await?;
                    false
                },
                Some(Ok(Browser::Text(t))) if t=="stop" && !closing=>true,
                Some(Ok(Browser::Close(_)))|Some(Err(_))|None=>return Err(LOCAL),
                _=>false
            },
            event=remote.next()=>{
                match event{
                    Some(Ok(Up::Text(t)))=>{
                        let ev:Value=serde_json::from_str(&t).map_err(|_|DISCONNECTED)?;
                        match ev["type"].as_str(){
                            Some("session.updated")=>{
                                if let Some(next)=switching.take(){
                                    if ev.pointer("/session/audio/output/language").and_then(Value::as_str).is_some_and(|s|s!=next.code()) {
                                        return Err("Change the subtitle language and start again.");
                                    }
                                    language=next;
                                    caps=Captions::default();
                                    pending=None;
                                    tell(browser,json!({"type":"language","target":language.code()})).await?;
                                }
                            }
                            Some("session.output_transcript.delta") if switching.is_none()=>{
                                if let Some(delta)=ev["delta"].as_str()
                                  && let Some(view)=caps.push(delta){pending=Some(view);}
                            }
                            Some("session.closed")=>{
                                paint(browser,screens,language,&mut pending).await?;
                                return Ok(());
                            }
                            Some("error")=>return Err(upstream_error(&ev)),
                            // No source transcript, response.create, tools or translated playback.
                            _=>{}
                        }
                    },
                    Some(Ok(Up::Close(_)))|Some(Err(_))|None=>{
                        paint(browser,screens,language,&mut pending).await?;
                        return Err(DISCONNECTED);
                    }
                    _=>{}
                }
                false
            },
            _=next_frame.tick()=>{paint(browser,screens,language,&mut pending).await?;false},
            _=sleep_until(deadline)=>{
                if closing {return Err("Final captions timed out.");}
                if deadline<end {return Err("The microphone stream stopped. Please start again.");}
                true
            }
        };
        if stop && !closing {
            closing = true;
            end = Instant::now() + DRAIN;
            tell(browser, json!({"type":"finishing"})).await?;
            write(&mut remote, json!({"type":"session.close"})).await?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn errors_expose_no_external_text() {
        let msg = upstream_error(&json!({"error":{"code":"other","message":"sensitive"}}));
        assert!(!msg.contains("sensitive"));
    }
}
