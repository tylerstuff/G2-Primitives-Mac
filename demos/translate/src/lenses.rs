use crate::{
    captions,
    language::{Action, Language, Picker},
};
use g2::{
    Body, Page,
    local::{Client, Control, Link, Update},
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(Clone)]
pub struct Display {
    client: Client,
    pages: Arc<Mutex<Pages>>,
    target: watch::Sender<Language>,
}

#[derive(Default)]
struct Pages {
    before: Option<Page>,
    last: Option<Page>,
    caption: Option<Page>,
    picker: Picker,
    paused: bool,
    error: bool,
}

impl Pages {
    fn owns(&self, active: &Page) -> bool {
        self.last.as_ref() == Some(active)
    }
    fn adopt(&mut self, active: &Page) {
        // A restart can find a caption from the previous demo. Match the
        // reserved ID, geometry, style, layer count and capture exactly.
        if self.last.is_none()
            && let Some(l) = active.layer(801)
            && let Body::Text { text } = &l.body
            && *active == captions::page(text)
        {
            self.before = Some(Page::new());
            self.last = Some(active.clone());
            self.caption = Some(active.clone());
        }
    }
    fn relinquish(&mut self) {
        self.last = None;
        self.before = None;
        self.caption = None;
        self.picker.cancel();
        self.paused = true;
    }
    fn page_for(&mut self, action: Action) -> Option<Page> {
        match action {
            Action::Draw => self.picker.highlighted.map(|l| captions::page(l.choices())),
            Action::Select(lang) => {
                let p = captions::page(lang.label());
                self.caption = Some(p.clone());
                Some(p)
            }
            Action::Dismiss => self.caption.clone().or_else(|| self.before.clone()),
            Action::Nothing => None,
        }
    }
}

impl Display {
    pub fn new(port: u16) -> Self {
        let (target, _) = watch::channel(Language::English);
        Self {
            client: Client::new(port),
            pages: Default::default(),
            target,
        }
    }
    pub fn subscribe(&self) -> watch::Receiver<Language> {
        self.target.subscribe()
    }
    pub fn language(&self) -> Language {
        *self.target.borrow()
    }
    pub fn listen(&self) {
        let me = self.clone();
        thread::spawn(move || {
            loop {
                let Ok(initial) = me.client.state() else {
                    thread::sleep(Duration::from_secs(1));
                    continue;
                };
                let mut cursor = initial.revision;
                me.pages.lock().unwrap().adopt(&initial.page);
                while let Ok(batch) = me.client.events_after(cursor) {
                    cursor = batch.revision;
                    if batch.missed {
                        me.control(|picker| picker.cancel());
                        break;
                    }
                    for event in batch.events {
                        if let Update::Input { kind, .. } = event.update
                            && matches!(
                                kind,
                                Control::Tap
                                    | Control::DoubleTap
                                    | Control::SwipeUp
                                    | Control::SwipeDown
                            )
                        {
                            me.control(|picker| picker.input(kind, Instant::now()));
                        }
                    }
                    me.control(|picker| picker.tick(Instant::now()));
                }
                thread::sleep(Duration::from_millis(200));
            }
        });
    }
    pub async fn status(&self) -> Value {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let state = me.client.state().ok();
            let m = me.pages.lock().unwrap();
            let owns = state.as_ref().is_some_and(|s| m.owns(&s.page));
            let link = match &state {
                None => "missing",
                Some(_) if m.paused => "paused",
                Some(s) if m.error || s.mirror_error.is_some() => "error",
                Some(s) => match s.mirror {
                    Link::Live => "live",
                    Link::Connecting => "connecting",
                    Link::Stopping => "stopping",
                    Link::Off => "preview",
                },
            };
            json!({
                "link":link,
                "restore":owns && m.before.is_some(),
                "ack":owns && state.is_some_and(|s|s.last_write.is_some()),
                "target":m.picker.target.code(),
                "highlight":m.picker.highlighted.map(Language::code),
            })
        })
        .await
        .unwrap_or(json!({"link":"missing","target":self.language().code()}))
    }
    pub async fn connect(&self) -> bool {
        let client = self.client;
        tokio::task::spawn_blocking(move || {
            let Ok(current) = client.state() else {
                return false;
            };
            match current.mirror {
                Link::Live | Link::Connecting => true,
                Link::Off => client
                    .send(g2::local::Action::Mirror { enabled: true })
                    .is_ok(),
                Link::Stopping => false,
            }
        })
        .await
        .unwrap_or(false)
    }
    pub async fn restore(&self) -> bool {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut m = me.pages.lock().unwrap();
            let Some(before) = m.before.clone() else {
                return false;
            };
            let Ok(state) = me.client.state() else {
                return false;
            };
            if !m.owns(&state.page) || me.client.show(before).is_err() {
                return false;
            }
            m.relinquish();
            m.paused = false;
            m.error = false;
            true
        })
        .await
        .unwrap_or(false)
    }
    pub async fn select(&self, lang: Language) {
        let me = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            me.control(|picker| picker.choose(lang));
        })
        .await;
    }
    fn control(&self, apply: impl FnOnce(&mut Picker) -> Action) {
        let mut m = self.pages.lock().unwrap();
        let action = apply(&mut m.picker);
        if action == Action::Nothing {
            return;
        }
        if let Action::Select(lang) = action {
            self.target.send_replace(lang);
        }
        let Ok(s) = self.client.state() else {
            m.picker.cancel();
            return;
        };
        if !m.owns(&s.page) {
            if !s.page.layers.is_empty() || m.last.is_some() {
                if m.last.is_some() {
                    m.relinquish();
                } else {
                    m.picker.cancel();
                }
                return;
            }
            m.paused = false;
            m.before = Some(s.page);
        }
        if let Some(next) = m.page_for(action) {
            self.show(&mut m, next);
        }
    }
    fn show(&self, m: &mut Pages, page: Page) {
        if m.last.as_ref() == Some(&page) {
            return;
        }
        match self.client.show(page.clone()) {
            Ok(_) => {
                m.last = Some(page);
                m.error = false;
            }
            Err(_) => m.error = true,
        }
    }
    fn render(&self, language: Language, text: &str, new_session: bool) {
        let mut m = self.pages.lock().unwrap();
        if m.picker.target != language {
            return;
        }
        if new_session {
            m.paused = false;
            m.error = false;
        }
        if m.paused {
            return;
        }
        let Ok(state) = self.client.state() else {
            m.error = true;
            return;
        };
        if !m.owns(&state.page) {
            // Hand control back when the workbench replaces the page.
            if m.last.is_some() && !new_session {
                m.relinquish();
                return;
            }
            m.before = Some(state.page);
        }
        let page = captions::page(text);
        m.caption = Some(page.clone());
        if m.picker.highlighted.is_none() {
            self.show(&mut m, page);
        }
    }
    /// Coalesce queued frames during a slow Bluetooth write.
    pub fn writer(
        &self,
    ) -> (
        watch::Sender<(Language, String)>,
        tokio::task::JoinHandle<()>,
    ) {
        let (tx, mut rx) = watch::channel((self.language(), String::new()));
        let me = self.clone();
        let task = tokio::spawn(async move {
            let mut first = true;
            while rx.changed().await.is_ok() {
                let (target, next) = rx.borrow_and_update().clone();
                let d = me.clone();
                if tokio::task::spawn_blocking(move || d.render(target, &next, first))
                    .await
                    .is_err()
                {
                    break;
                }
                first = false;
            }
        });
        (tx, task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restore_most_recent_caption_after_menu() {
        let mut m = Pages {
            caption: Some(captions::page("First")),
            ..Default::default()
        };
        let action = m.picker.input(Control::DoubleTap, Instant::now());
        let menu = m.page_for(action).unwrap();
        m.caption = Some(captions::page("Latest"));
        let dismiss = m.picker.cancel();
        assert_eq!(m.page_for(dismiss), Some(captions::page("Latest")));
        assert_eq!(
            menu.changed_text(&captions::page("First")).unwrap().len(),
            1
        );
        m.adopt(&captions::page("Live"));
        assert!(m.owns(&captions::page("Live")));
        m.relinquish();
        assert!(m.paused && m.last.is_none() && m.before.is_none());
    }
}
