//! Isolated ephemeral browser window driver for plugin credential flows.
//!
//! Each flow window uses a `cred-flow-*` label that matches no capability file (no Tauri IPC
//! permissions, no plugin bridge) and runs in incognito mode (fresh ephemeral WebKitWebContext,
//! zero shared cookies or storage across windows or runs).
use super::*;
use odx_core::{
    BrowserCapture, BrowserFlowDriver, BrowserProfile, BrowserStepOutcome, BrowserStepRequest,
    browser_capture_url_allowed, capture_from_cookies, capture_from_fragment, capture_from_query,
    error::OdxError, extract_expires_in_from_url, url_matches_pattern,
};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicU64;
use tokio::sync::oneshot;

static NEXT_WINDOW: AtomicU64 = AtomicU64::new(1);

struct BrowserFlowState {
    captured: Option<BrowserStepOutcome>,
    cookie_pending: bool,
    finish_matched: bool,
    last_base_url: Option<String>,
    done: Option<oneshot::Sender<odx_core::error::Result<BrowserStepOutcome>>>,
}

impl BrowserFlowState {
    fn maybe_complete(&mut self, has_finish_url: bool) {
        if (!has_finish_url || self.finish_matched)
            && self.captured.is_some()
            && let Some(tx) = self.done.take()
            && let Some(outcome) = self.captured.take()
        {
            let _ = tx.send(Ok(outcome));
        }
    }
}

fn base_url_without_fragment(url: &tauri::Url) -> String {
    let mut copy = url.clone();
    copy.set_fragment(None);
    copy.into()
}

fn close_cred_window(app: &AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        #[cfg(target_os = "linux")]
        terminate_web_process(&window);
        let _ = window.destroy();
    }
}

/// Guard preventing two concurrent sign-in flows for the same environment (or during an active batch).
pub struct ActiveFlowGuard {
    desktop: Arc<Desktop>,
    env_id: String,
}

impl ActiveFlowGuard {
    pub fn acquire(desktop: Arc<Desktop>, env_id: &str) -> Result<Self, OdxError> {
        if desktop.batch_sign_in.lock().unwrap().is_some() {
            return Err(OdxError::validation(
                "app.batch_sign_in_in_progress",
                "a batch sign-in is already in progress",
            ));
        }
        let mut active = desktop.credential_flows.lock().unwrap();
        if !active.insert(env_id.to_owned()) {
            return Err(OdxError::validation(
                "app.credential_flow_in_progress",
                "a sign-in flow is already open for this environment",
            ));
        }
        Ok(Self {
            desktop: desktop.clone(),
            env_id: env_id.to_owned(),
        })
    }
}

impl Drop for ActiveFlowGuard {
    fn drop(&mut self) {
        self.desktop
            .credential_flows
            .lock()
            .unwrap()
            .remove(&self.env_id);
    }
}

/// Guard ensuring only one batch sign-in runs at a time and exposing its cancellation handle.
pub struct BatchSignInGuard {
    desktop: Arc<Desktop>,
}

impl BatchSignInGuard {
    pub fn acquire(
        desktop: Arc<Desktop>,
    ) -> Result<(Self, tokio::sync::watch::Receiver<bool>), OdxError> {
        if !desktop.credential_flows.lock().unwrap().is_empty() {
            return Err(OdxError::validation(
                "app.credential_flow_in_progress",
                "a sign-in flow is already open",
            ));
        }
        let mut slot = desktop.batch_sign_in.lock().unwrap();
        if slot.is_some() {
            return Err(OdxError::validation(
                "app.batch_sign_in_in_progress",
                "a batch sign-in is already in progress",
            ));
        }
        let (tx, rx) = tokio::sync::watch::channel(false);
        *slot = Some(tx);
        Ok((
            Self {
                desktop: desktop.clone(),
            },
            rx,
        ))
    }
}

impl Drop for BatchSignInGuard {
    fn drop(&mut self) {
        *self.desktop.batch_sign_in.lock().unwrap() = None;
    }
}

pub fn cancel_batch_sign_in(desktop: &Desktop) -> bool {
    if let Some(tx) = desktop.batch_sign_in.lock().unwrap().as_ref() {
        let _ = tx.send(true);
        true
    } else {
        false
    }
}

pub struct TauriBrowserDriver {
    app: AppHandle,
}

impl TauriBrowserDriver {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl BrowserFlowDriver for TauriBrowserDriver {
    fn run_browser_step(
        &self,
        request: BrowserStepRequest,
    ) -> Pin<Box<dyn Future<Output = odx_core::error::Result<BrowserStepOutcome>> + Send + '_>>
    {
        Box::pin(async move {
            let start_url: tauri::Url = request
                .url
                .as_str()
                .parse()
                .map_err(|_| OdxError::Invalid("invalid browser step URL".into()))?;
            let env_origin_url: tauri::Url = {
                let parsed: tauri::Url = request
                    .env_url
                    .parse()
                    .map_err(|_| OdxError::Invalid("invalid environment URL".into()))?;
                let mut origin = parsed;
                origin.set_path("/");
                origin.set_query(None);
                origin.set_fragment(None);
                origin
            };

            let label = format!("cred-flow-{}", NEXT_WINDOW.fetch_add(1, Ordering::Relaxed));
            let (tx, rx) = oneshot::channel();
            let state = Arc::new(Mutex::new(BrowserFlowState {
                captured: None,
                cookie_pending: false,
                finish_matched: false,
                last_base_url: None,
                done: Some(tx),
            }));

            let has_finish_url = request.finish_url.is_some();
            let match_url_nav = request.match_url.clone();
            let finish_url_nav = request.finish_url.clone();
            let capture_nav = request.capture.clone();
            let expires_nav = request.expires_in_param.clone();
            let env_url_nav = request.env_url.clone();
            let hosts_nav = request.allowed_hosts.clone();
            let cancel_nav = request.cancel_navigation;
            let state_nav = state.clone();

            let match_url_load = request.match_url.clone();
            let finish_url_load = request.finish_url.clone();
            let capture_load = request.capture.clone();
            let expires_load = request.expires_in_param.clone();
            let env_url_load = request.env_url.clone();
            let hosts_load = request.allowed_hosts.clone();
            let state_load = state.clone();

            let mut builder = tauri::WebviewWindowBuilder::new(
                &self.app,
                &label,
                tauri::WebviewUrl::External(start_url),
            )
            .title(&request.title)
            .inner_size(900.0, 700.0)
            .min_inner_size(480.0, 420.0)
            .center()
            .visible(true)
            .focused(true);

            builder = match (request.browser_profile, request.profile_dir) {
                (BrowserProfile::Persistent, Some(dir)) => {
                    std::fs::create_dir_all(&dir).map_err(|_| {
                        OdxError::validation(
                            "system.credential_browser_unavailable",
                            "could not create persistent sign-in profile directory",
                        )
                    })?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ =
                            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
                    }
                    builder.incognito(false).data_directory(dir)
                }
                _ => builder.incognito(true),
            };

            let window = builder
                .on_navigation(move |url| {
                    // Only allow http(s) navigations inside the isolated login window.
                    if !matches!(url.scheme(), "https" | "http") {
                        return false;
                    }
                    let base = base_url_without_fragment(url);
                    let mut guard = state_nav.lock().unwrap();
                    let same_doc_hash = guard.last_base_url.as_deref() == Some(base.as_str())
                        && url.fragment().is_some();
                    guard.last_base_url = Some(base);

                    let allowed = browser_capture_url_allowed(url, &env_url_nav, &hosts_nav);
                    if guard.captured.is_none()
                        && allowed
                        && url_matches_pattern(url.as_str(), &match_url_nav)
                    {
                        match &capture_nav {
                            BrowserCapture::Query { name } => {
                                if let Ok(value) = capture_from_query(url, name) {
                                    let expires_in = expires_nav
                                        .as_deref()
                                        .and_then(|p| extract_expires_in_from_url(url, p));
                                    guard.captured = Some(BrowserStepOutcome { value, expires_in });
                                    if cancel_nav && !has_finish_url {
                                        guard.maybe_complete(false);
                                        return false;
                                    }
                                }
                            }
                            BrowserCapture::Fragment { name } => {
                                if let Ok(value) = capture_from_fragment(url, name.as_deref()) {
                                    let expires_in = expires_nav
                                        .as_deref()
                                        .and_then(|p| extract_expires_in_from_url(url, p));
                                    guard.captured = Some(BrowserStepOutcome { value, expires_in });
                                    if (cancel_nav || same_doc_hash) && !has_finish_url {
                                        guard.maybe_complete(false);
                                        return !cancel_nav;
                                    }
                                }
                            }
                            BrowserCapture::Cookie { .. } => {
                                guard.cookie_pending = true;
                            }
                        }
                    }
                    if guard.captured.is_some()
                        && finish_url_nav
                            .as_deref()
                            .is_some_and(|p| url_matches_pattern(url.as_str(), p))
                    {
                        guard.finish_matched = true;
                        if same_doc_hash {
                            guard.maybe_complete(has_finish_url);
                        }
                    }
                    true
                })
                .on_page_load(move |win, payload| {
                    if !matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                        return;
                    }
                    let url = payload.url();
                    let mut guard = state_load.lock().unwrap();
                    if finish_url_load
                        .as_deref()
                        .is_some_and(|p| url_matches_pattern(url.as_str(), p))
                    {
                        guard.finish_matched = true;
                    }
                    let allowed = browser_capture_url_allowed(url, &env_url_load, &hosts_load);
                    if guard.captured.is_none()
                        && allowed
                        && url_matches_pattern(url.as_str(), &match_url_load)
                    {
                        match &capture_load {
                            BrowserCapture::Query { name } => {
                                if let Ok(value) = capture_from_query(url, name) {
                                    let expires_in = expires_load
                                        .as_deref()
                                        .and_then(|p| extract_expires_in_from_url(url, p));
                                    guard.captured = Some(BrowserStepOutcome { value, expires_in });
                                }
                            }
                            BrowserCapture::Fragment { name } => {
                                if let Ok(value) = capture_from_fragment(url, name.as_deref()) {
                                    let expires_in = expires_load
                                        .as_deref()
                                        .and_then(|p| extract_expires_in_from_url(url, p));
                                    guard.captured = Some(BrowserStepOutcome { value, expires_in });
                                }
                            }
                            BrowserCapture::Cookie { .. } => {
                                guard.cookie_pending = true;
                            }
                        }
                    }

                    if guard.captured.is_none()
                        && guard.cookie_pending
                        && let BrowserCapture::Cookie { name } = &capture_load
                    {
                        let cookie_name = name.clone();
                        let expires_in = expires_load
                            .as_deref()
                            .and_then(|p| extract_expires_in_from_url(url, p));
                        let win_bg = win.clone();
                        let origin = env_origin_url.clone();
                        let state_bg = state_load.clone();
                        drop(guard);
                        // Read cookies off the GTK main thread so WebKitGTK's sync message loop cannot deadlock.
                        std::thread::spawn(move || {
                            let Ok(cookies) = win_bg.cookies_for_url(origin) else {
                                return;
                            };
                            let pairs: Vec<(String, String)> = cookies
                                .into_iter()
                                .map(|c| (c.name().to_owned(), c.value().to_owned()))
                                .collect();
                            if let Ok(value) = capture_from_cookies(&pairs, &cookie_name) {
                                let mut guard = state_bg.lock().unwrap();
                                guard.cookie_pending = false;
                                if guard.captured.is_none() {
                                    guard.captured = Some(BrowserStepOutcome { value, expires_in });
                                }
                                guard.maybe_complete(has_finish_url);
                            }
                        });
                        return;
                    }

                    guard.maybe_complete(has_finish_url);
                })
                .build()
                .map_err(|_| {
                    OdxError::validation(
                        "system.credential_browser_unavailable",
                        "could not open the sign-in window",
                    )
                })?;

            let state_close = state.clone();
            window.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Destroyed)
                    && let Some(tx) = state_close.lock().unwrap().done.take()
                {
                    let _ = tx.send(Err(OdxError::validation(
                        "app.credential_flow_cancelled",
                        "sign-in window was closed",
                    )));
                }
            });

            let mut session_watch = request.session_watch;
            let expected_session = request.session;
            let wait_lock = async {
                loop {
                    if *session_watch.borrow() != expected_session {
                        return;
                    }
                    if session_watch.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
            };
            let mut cancel_watch = request.cancel;
            let wait_cancel = async {
                match cancel_watch.as_mut() {
                    Some(rx) => loop {
                        if *rx.borrow() {
                            return;
                        }
                        if rx.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    },
                    None => std::future::pending::<()>().await,
                }
            };

            let result = tokio::select! {
                res = rx => match res {
                    Ok(outcome) => outcome,
                    Err(_) => Err(OdxError::validation(
                        "app.credential_flow_cancelled",
                        "sign-in was cancelled",
                    )),
                },
                _ = wait_cancel => Err(OdxError::validation(
                    "app.credential_flow_cancelled",
                    "sign-in was cancelled",
                )),
                _ = wait_lock => Err(OdxError::Locked),
                _ = tokio::time::sleep(request.timeout) => Err(OdxError::validation(
                    "upstream.credential_flow_timeout",
                    "credential sign-in timed out",
                )),
            };

            close_cred_window(&self.app, &label);
            result
        })
    }
}
