//! Artifact documents, served from their own `odx-artifact:` origin. A `srcdoc` frame inherits the
//! app's CSP (`script-src 'self'`), which blocks every inline script an artifact has; a document
//! from this scheme gets the artifact CSP instead.
use std::{borrow::Cow, collections::VecDeque, sync::Mutex};
use tauri::http::{Response, StatusCode, header};

pub const SCHEME: &str = "odx-artifact";
/// One per artifact on screen; the oldest is dropped past this.
const MAX_DOCS: usize = 64;
pub const MAX_DOC_BYTES: usize = 2_000_000;
const ARTIFACT_CSP: &str =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:";

#[derive(Default)]
pub struct ArtifactDocs {
    docs: Mutex<VecDeque<(String, String)>>,
    next: Mutex<u64>,
}

impl ArtifactDocs {
    /// Keeps a document and returns the id its frame loads.
    pub fn put(&self, html: String) -> String {
        let id = {
            let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
            *next += 1;
            format!("doc-{next}")
        };
        let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        docs.push_back((id.clone(), html));
        while docs.len() > MAX_DOCS {
            docs.pop_front();
        }
        id
    }

    fn get(&self, id: &str) -> Option<String> {
        let docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        docs.iter()
            .find(|(k, _)| k == id)
            .map(|(_, html)| html.clone())
    }

    /// The response for `odx-artifact://localhost/<id>`.
    pub fn respond(&self, path: &str) -> Response<Cow<'static, [u8]>> {
        let found = self.get(path.trim_start_matches('/'));
        let builder = Response::builder()
            .header(header::CACHE_CONTROL, "no-store")
            .header("X-Content-Type-Options", "nosniff");
        let response = match found {
            Some(html) => builder
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header("Content-Security-Policy", ARTIFACT_CSP)
                .body(Cow::Owned(html.into_bytes())),
            None => builder
                .status(StatusCode::NOT_FOUND)
                .body(Cow::Borrowed(&b""[..])),
        };
        response.unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_are_served_with_the_artifact_csp_and_expire() {
        let docs = ArtifactDocs::default();
        let first = docs.put("<p>first</p>".into());
        let ok = docs.respond(&format!("/{first}"));
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.body().as_ref(), b"<p>first</p>");
        assert_eq!(ok.headers()["Content-Security-Policy"], ARTIFACT_CSP);
        for _ in 0..MAX_DOCS {
            docs.put(String::new());
        }
        assert_eq!(
            docs.respond(&format!("/{first}")).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            docs.respond("/../etc/passwd").status(),
            StatusCode::NOT_FOUND
        );
    }
}
