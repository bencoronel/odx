//! Isolated ephemeral browser window driver for plugin credential flows.
//!
//! Each flow window uses a `cred-flow-*` label that matches no capability file (no Tauri IPC
//! permissions, no plugin bridge) and runs in incognito mode (fresh ephemeral WebKitWebContext,
//! zero shared cookies or storage across windows or runs).
use super::*;
use odx_core::{
    BrowserCapture, BrowserFlowDriver, BrowserStepOutcome, BrowserStepRequest,
    browser_capture_url_allowed, capture_from_cookies, capture_from_fragment, capture_from_query,
    error::OdxError, extract_expires_in_from_url, url_matches_pattern,
};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicU64;
use tokio::sync::{oneshot, watch};

static NEXT_WINDOW: AtomicU64 = AtomicU64::new(1);

type Done = oneshot::Sender<odx_core::error::Result<BrowserStepOutcome>>;

#[derive(Default)]
struct Progress {
    captured: Option<BrowserStepOutcome>,
    cookie_pending: bool,
    finish_matched: bool,
    last_base_url: Option<String>,
    done: Option<Done>,
}

/// What one `browser` step waits for, fed with every address its window goes to.
struct StepWatch {
    request: BrowserStepRequest,
    progress: Mutex<Progress>,
}

impl StepWatch {
    fn new(request: BrowserStepRequest, done: Done) -> Self {
        Self {
            request,
            progress: Mutex::new(Progress {
                done: Some(done),
                ..Default::default()
            }),
        }
    }

    fn expires_in(&self, url: &tauri::Url) -> Option<u64> {
        let param = self.request.expires_in_param.as_deref()?;
        extract_expires_in_from_url(url, param)
    }

    fn is_finish(&self, url: &tauri::Url) -> bool {
        let pattern = self.request.finish_url.as_deref();
        pattern.is_some_and(|pattern| url_matches_pattern(url.as_str(), pattern))
    }

    /// Takes the value from `url` when it is the capture page; whether it did.
    fn capture(&self, progress: &mut Progress, url: &tauri::Url) -> bool {
        let request = &self.request;
        if progress.captured.is_some()
            || !browser_capture_url_allowed(url, &request.env_url, &request.allowed_hosts)
            || !url_matches_pattern(url.as_str(), &request.match_url)
        {
            return false;
        }
        let value = match &request.capture {
            BrowserCapture::Query { name } => capture_from_query(url, name),
            BrowserCapture::Fragment { name } => capture_from_fragment(url, name.as_deref()),
            BrowserCapture::Cookie { .. } => {
                progress.cookie_pending = true;
                return false;
            }
        };
        progress.captured = value.ok().map(|value| BrowserStepOutcome {
            value,
            expires_in: self.expires_in(url),
        });
        progress.captured.is_some()
    }

    fn complete(&self, progress: &mut Progress) {
        if (self.request.finish_url.is_none() || progress.finish_matched)
            && progress.captured.is_some()
            && let Some(done) = progress.done.take()
            && let Some(outcome) = progress.captured.take()
        {
            let _ = done.send(Ok(outcome));
        }
    }

    /// Whether the window may go to `url`.
    fn navigate(&self, url: &tauri::Url) -> bool {
        if url.as_str() == BLANK {
            return true;
        }
        if !matches!(url.scheme(), "https" | "http") {
            return false;
        }
        let mut progress = self.progress.lock().unwrap();
        let mut base = url.clone();
        base.set_fragment(None);
        // A change of fragment alone loads no page, so nothing else would report it.
        let same_page =
            url.fragment().is_some() && progress.last_base_url.as_deref() == Some(base.as_str());
        progress.last_base_url = Some(base.into());

        let cancel = self.request.cancel_navigation && self.request.finish_url.is_none();
        let captured_now = self.capture(&mut progress, url);
        if progress.captured.is_some() && self.is_finish(url) {
            progress.finish_matched = true;
        }
        if same_page || (captured_now && cancel) {
            self.complete(&mut progress);
        }
        !(captured_now && cancel)
    }

    /// `url` finished loading; the cookie to look for now, if that is what the step captures.
    fn loaded(&self, url: &tauri::Url) -> Option<String> {
        let mut progress = self.progress.lock().unwrap();
        self.capture(&mut progress, url);
        // As in navigate: a page loaded before the capture page is not the finish, even if it matches.
        if (progress.captured.is_some() || progress.cookie_pending) && self.is_finish(url) {
            progress.finish_matched = true;
        }
        if progress.captured.is_none()
            && progress.cookie_pending
            && let BrowserCapture::Cookie { name } = &self.request.capture
        {
            return Some(name.clone());
        }
        self.complete(&mut progress);
        None
    }

    fn cookies(&self, cookies: &[(String, String)], name: &str, expires_in: Option<u64>) {
        if let Ok(value) = capture_from_cookies(cookies, name) {
            let mut progress = self.progress.lock().unwrap();
            progress.cookie_pending = false;
            progress
                .captured
                .get_or_insert(BrowserStepOutcome { value, expires_in });
            self.complete(&mut progress);
        }
    }

    fn fail(&self, error: OdxError) {
        if let Some(done) = self.progress.lock().unwrap().done.take() {
            let _ = done.send(Err(error));
        }
    }
}

const BLANK: &str = "about:blank";

fn unavailable(message: &str) -> OdxError {
    OdxError::validation("system.credential_browser_unavailable", message)
}

/// The host first: the rest of the title is the plugin's text.
fn window_title(url: &tauri::Url, title: &str) -> String {
    format!("{} — {title}", url.host_str().unwrap_or_default())
}

/// The sign-in window, closed however its step ends: the core drops the step to stop it.
struct SignInWindow(tauri::WebviewWindow);

impl Drop for SignInWindow {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        terminate_web_process(&self.0);
        let _ = self.0.destroy();
    }
}

/// Opens the first page through `proxy`, or directly without one. A stored profile keeps its web context,
/// and the proxy an earlier sign-in gave it, until Odx quits; wry can set a proxy but not remove it.
// shortcut: two windows open at once on the same stored profile share the last proxy set; refuse the second if environments of one flow use different proxies.
#[cfg(target_os = "linux")]
fn open_first_page(
    window: &tauri::WebviewWindow,
    url: Zeroizing<String>,
    proxy: Option<String>,
    watch: Arc<StepWatch>,
) -> tauri::Result<()> {
    use webkit2gtk::{NetworkProxyMode, NetworkProxySettings, WebViewExt, WebsiteDataManagerExt};
    window.with_webview(move |webview| {
        let view = webview.inner();
        let Some(data) = view.website_data_manager() else {
            return watch.fail(unavailable("could not set the proxy of the sign-in window"));
        };
        match proxy {
            Some(proxy) => data.set_network_proxy_settings(
                NetworkProxyMode::Custom,
                Some(&mut NetworkProxySettings::new(Some(&proxy), &[])),
            ),
            None => data.set_network_proxy_settings(NetworkProxyMode::NoProxy, None),
        }
        view.load_uri(&url);
    })
}

/// Coordinated state for single-environment and batch sign-in windows under a single mutex so
/// concurrent acquire calls cannot both open browser windows at once.
#[derive(Default)]
pub(super) struct SignInState {
    active_flows: std::collections::HashMap<String, watch::Sender<bool>>,
    batch_cancel: Option<watch::Sender<bool>>,
}

/// Guard preventing two concurrent sign-in flows for the same environment (or during an active batch),
/// and exposing the cancellation handle of its own.
pub struct ActiveFlowGuard {
    desktop: Arc<Desktop>,
    env_id: String,
}

impl ActiveFlowGuard {
    pub fn acquire(
        desktop: Arc<Desktop>,
        env_id: &str,
    ) -> Result<(Self, watch::Receiver<bool>), OdxError> {
        let mut state = desktop.sign_in.lock().unwrap();
        if state.batch_cancel.is_some() {
            return Err(OdxError::validation(
                "app.batch_sign_in_in_progress",
                "a batch sign-in is already in progress",
            ));
        }
        if state.active_flows.contains_key(env_id) {
            return Err(OdxError::validation(
                "app.credential_flow_in_progress",
                "a sign-in flow is already open for this environment",
            ));
        }
        let (tx, rx) = watch::channel(false);
        state.active_flows.insert(env_id.to_owned(), tx);
        Ok((
            Self {
                desktop: desktop.clone(),
                env_id: env_id.to_owned(),
            },
            rx,
        ))
    }
}

impl Drop for ActiveFlowGuard {
    fn drop(&mut self) {
        self.desktop
            .sign_in
            .lock()
            .unwrap()
            .active_flows
            .remove(&self.env_id);
    }
}

/// Guard ensuring only one batch sign-in runs at a time and exposing its cancellation handle.
pub struct BatchSignInGuard {
    desktop: Arc<Desktop>,
}

impl BatchSignInGuard {
    pub fn acquire(desktop: Arc<Desktop>) -> Result<(Self, watch::Receiver<bool>), OdxError> {
        let mut state = desktop.sign_in.lock().unwrap();
        if !state.active_flows.is_empty() {
            return Err(OdxError::validation(
                "app.credential_flow_in_progress",
                "a sign-in flow is already open",
            ));
        }
        if state.batch_cancel.is_some() {
            return Err(OdxError::validation(
                "app.batch_sign_in_in_progress",
                "a batch sign-in is already in progress",
            ));
        }
        let (tx, rx) = watch::channel(false);
        state.batch_cancel = Some(tx);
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
        self.desktop.sign_in.lock().unwrap().batch_cancel = None;
    }
}

pub fn cancel_batch_sign_in(desktop: &Desktop) -> bool {
    if let Some(tx) = desktop.sign_in.lock().unwrap().batch_cancel.as_ref() {
        let _ = tx.send(true);
        true
    } else {
        false
    }
}

/// Stops the sign-in running for `env_id`; whether there was one.
pub fn cancel_sign_in(desktop: &Desktop, env_id: &str) -> bool {
    let state = desktop.sign_in.lock().unwrap();
    state
        .active_flows
        .get(env_id)
        .is_some_and(|cancel| cancel.send(true).is_ok())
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
            let invalid = |what: &str| OdxError::Invalid(format!("invalid {what} URL"));
            let start: tauri::Url = request.url.parse().map_err(|_| invalid("browser step"))?;
            let mut env_origin: tauri::Url = request
                .env_url
                .parse()
                .map_err(|_| invalid("environment"))?;
            env_origin.set_path("/");
            env_origin.set_query(None);
            env_origin.set_fragment(None);

            let title = request.title.clone();
            #[cfg(target_os = "linux")]
            let first_page = BLANK.parse().map_err(|_| invalid("blank page"))?;
            #[cfg(not(target_os = "linux"))]
            let first_page = start.clone();
            let mut builder = tauri::WebviewWindowBuilder::new(
                &self.app,
                format!("cred-flow-{}", NEXT_WINDOW.fetch_add(1, Ordering::Relaxed)),
                tauri::WebviewUrl::External(first_page),
            )
            .title(window_title(&start, &title))
            .inner_size(900.0, 700.0)
            .min_inner_size(480.0, 420.0)
            .center()
            .visible(true)
            .focused(true);
            #[cfg(not(target_os = "linux"))]
            if let Some(proxy) = &request.proxy {
                builder = builder.proxy_url(proxy.parse().map_err(|_| invalid("proxy"))?);
            }
            builder = match &request.profile_dir {
                Some(dir) => {
                    std::fs::create_dir_all(dir).map_err(|_| {
                        unavailable("could not create persistent sign-in profile directory")
                    })?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ =
                            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
                    }
                    builder.incognito(false).data_directory(dir.clone())
                }
                None => builder.incognito(true),
            };

            let (tx, rx) = oneshot::channel();
            let watch = Arc::new(StepWatch::new(request, tx));
            let (navigating, loading, closing) = (watch.clone(), watch.clone(), watch.clone());
            let window = builder
                .on_navigation(move |url| navigating.navigate(url))
                .on_page_load(move |window, payload| {
                    let url = payload.url();
                    if url.host_str().is_some() {
                        let _ = window.set_title(&window_title(url, &title));
                    }
                    if !matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                        return;
                    }
                    if let Some(name) = loading.loaded(url) {
                        let expires_in = loading.expires_in(url);
                        let (watch, origin) = (loading.clone(), env_origin.clone());
                        // Read cookies off the GTK main thread so WebKitGTK's sync message loop cannot deadlock.
                        std::thread::spawn(move || {
                            let Ok(cookies) = window.cookies_for_url(origin) else {
                                return;
                            };
                            let cookies: Vec<_> = cookies
                                .into_iter()
                                .map(|c| (c.name().to_owned(), c.value().to_owned()))
                                .collect();
                            watch.cookies(&cookies, &name, expires_in);
                        });
                    }
                })
                .build()
                .map_err(|_| unavailable("could not open the sign-in window"))?;
            let window = SignInWindow(window);
            window.0.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Destroyed) {
                    closing.fail(OdxError::validation(
                        "app.credential_flow_cancelled",
                        "sign-in window was closed",
                    ));
                }
            });
            #[cfg(target_os = "linux")]
            open_first_page(
                &window.0,
                watch.request.url.clone(),
                watch.request.proxy.clone(),
                watch.clone(),
            )
            .map_err(|_| unavailable("could not open the sign-in window"))?;

            rx.await.unwrap_or_else(|_| {
                Err(OdxError::validation(
                    "app.credential_flow_cancelled",
                    "sign-in was cancelled",
                ))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_flow_and_batch_guards_are_mutually_exclusive() {
        let desktop = Arc::new(Desktop::default());
        let (flow, cancelled) = ActiveFlowGuard::acquire(desktop.clone(), "env-1").unwrap();
        assert!(ActiveFlowGuard::acquire(desktop.clone(), "env-1").is_err());
        assert!(BatchSignInGuard::acquire(desktop.clone()).is_err());
        assert!(!cancel_sign_in(&desktop, "env-2"));
        assert!(!*cancelled.borrow());
        assert!(cancel_sign_in(&desktop, "env-1"));
        assert!(*cancelled.borrow());
        drop(flow);
        assert!(!cancel_sign_in(&desktop, "env-1"));

        let (batch, rx) = BatchSignInGuard::acquire(desktop.clone()).unwrap();
        assert!(ActiveFlowGuard::acquire(desktop.clone(), "env-1").is_err());
        assert!(BatchSignInGuard::acquire(desktop.clone()).is_err());
        assert!(cancel_batch_sign_in(&desktop));
        assert!(*rx.borrow());
        drop(batch);

        assert!(!cancel_batch_sign_in(&desktop));
        assert!(ActiveFlowGuard::acquire(desktop, "env-1").is_ok());
    }

    fn step(
        capture: BrowserCapture,
        finish_url: Option<&str>,
        cancel_navigation: bool,
    ) -> (
        StepWatch,
        oneshot::Receiver<odx_core::error::Result<BrowserStepOutcome>>,
    ) {
        let (tx, rx) = oneshot::channel();
        let request = BrowserStepRequest {
            title: "Sign-in".into(),
            url: Zeroizing::new("https://login.example.test/login".into()),
            match_url: "https://odoo.example.test/cb*".into(),
            finish_url: finish_url.map(Into::into),
            capture,
            cancel_navigation,
            expires_in_param: Some("expires_in".into()),
            env_url: "https://odoo.example.test".into(),
            allowed_hosts: vec!["login.example.test".into()],
            browser_profile: odx_core::BrowserProfile::Ephemeral,
            profile_dir: None,
            proxy: None,
        };
        (StepWatch::new(request, tx), rx)
    }
    fn url(url: &str) -> tauri::Url {
        url.parse().unwrap()
    }
    fn value(
        rx: &mut oneshot::Receiver<odx_core::error::Result<BrowserStepOutcome>>,
    ) -> Option<String> {
        let outcome = rx.try_recv().ok()?.unwrap();
        Some(outcome.value.as_str().to_owned())
    }

    #[test]
    fn a_step_captures_once_its_page_loads_or_at_once_when_it_cancels_it() {
        let query = || BrowserCapture::Query { name: "t".into() };
        let (watch, mut rx) = step(query(), None, false);
        assert!(!watch.navigate(&url("file:///etc/passwd")));
        assert!(watch.navigate(&url("https://evil.example.test/cb?t=x")));
        assert!(watch.navigate(&url("https://odoo.example.test/cb?t=abc&expires_in=60")));
        assert_eq!(value(&mut rx), None, "waits for the page");
        watch.loaded(&url("https://odoo.example.test/cb?t=abc&expires_in=60"));
        assert_eq!(value(&mut rx).as_deref(), Some("abc"));

        let (watch, mut rx) = step(query(), None, true);
        assert!(!watch.navigate(&url("https://odoo.example.test/cb?t=abc")));
        assert_eq!(value(&mut rx).as_deref(), Some("abc"));

        let (watch, mut rx) = step(query(), Some("https://odoo.example.test/web*"), false);
        let captured = url("https://odoo.example.test/cb?t=abc");
        assert!(watch.navigate(&captured));
        watch.loaded(&captured);
        assert_eq!(value(&mut rx), None, "waits for finish_url");
        watch.loaded(&url("https://odoo.example.test/web"));
        assert_eq!(value(&mut rx).as_deref(), Some("abc"));

        // The first page may match finish_url too; only one after the capture counts.
        let (watch, mut rx) = step(query(), Some("https://odoo.example.test/web*"), false);
        watch.loaded(&url("https://odoo.example.test/web/login"));
        assert!(watch.navigate(&captured));
        watch.loaded(&captured);
        assert_eq!(value(&mut rx), None, "still waits for finish_url");
        watch.loaded(&url("https://odoo.example.test/web"));
        assert_eq!(value(&mut rx).as_deref(), Some("abc"));
    }

    #[test]
    fn a_step_captures_fragments_set_without_a_load_and_cookies() {
        let fragment = BrowserCapture::Fragment {
            name: Some("t".into()),
        };
        let (watch, mut rx) = step(fragment, None, false);
        assert!(watch.navigate(&url("https://odoo.example.test/cb")));
        assert!(watch.navigate(&url("https://odoo.example.test/cb#t=abc")));
        assert_eq!(value(&mut rx).as_deref(), Some("abc"));

        let (watch, mut rx) = step(BrowserCapture::Cookie { name: "sid".into() }, None, false);
        let page = url("https://odoo.example.test/cb");
        assert!(watch.navigate(&page));
        assert_eq!(watch.loaded(&page).as_deref(), Some("sid"));
        watch.cookies(&[("other".into(), "x".into())], "sid", None);
        assert_eq!(value(&mut rx), None);
        watch.cookies(&[("sid".into(), "abc".into())], "sid", None);
        assert_eq!(value(&mut rx).as_deref(), Some("abc"));
    }

    #[test]
    fn the_window_title_starts_with_the_host() {
        assert_eq!(
            window_title(&url("https://login.example.test/login"), "Odoo · Prod"),
            "login.example.test — Odoo · Prod"
        );
    }
}
