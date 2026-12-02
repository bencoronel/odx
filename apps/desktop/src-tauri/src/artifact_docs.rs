//! Artifact documents, served from their own `odx-artifact:` origin. A `srcdoc` frame inherits the
//! app's CSP (`script-src 'self'`), which blocks every inline script an artifact has; a document
//! from this scheme gets the artifact CSP instead.
use std::{borrow::Cow, collections::VecDeque, sync::Mutex};
use tauri::http::{Response, StatusCode, header};

pub const SCHEME: &str = "odx-artifact";
/// One per artifact frame, kept while frames may reload them; the least recently used go first
/// past either limit, so the frames of open dashboards (and kept-mounted pages) keep theirs.
const MAX_DOCS: usize = 1024;
const MAX_TOTAL_BYTES: usize = 64_000_000;
pub const MAX_DOC_BYTES: usize = 2_000_000;
const ARTIFACT_CSP: &str =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:";

#[derive(Default)]
pub struct ArtifactDocs {
    docs: Mutex<VecDeque<(String, String)>>,
    next: Mutex<u64>,
}

impl ArtifactDocs {
    /// Keeps a document and returns the id its frame loads. The same html again gets the same id
    /// (and becomes the most recently used), so a remounted frame reuses its document.
    pub fn put(&self, html: String) -> String {
        {
            let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = docs.iter().position(|(_, kept)| *kept == html)
                && let Some(doc) = docs.remove(pos)
            {
                let id = doc.0.clone();
                docs.push_back(doc);
                return id;
            }
        }
        let id = {
            let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
            *next += 1;
            format!("doc-{next}")
        };
        let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        docs.push_back((id.clone(), html));
        let mut bytes: usize = docs.iter().map(|(_, html)| html.len()).sum();
        while docs.len() > 1 && (docs.len() > MAX_DOCS || bytes > MAX_TOTAL_BYTES) {
            if let Some((_, html)) = docs.pop_front() {
                bytes -= html.len();
            }
        }
        id
    }

    /// A document by id; reading it makes it the most recently used.
    fn get(&self, id: &str) -> Option<String> {
        let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        let pos = docs.iter().position(|(k, _)| k == id)?;
        let doc = docs.remove(pos)?;
        let html = doc.1.clone();
        docs.push_back(doc);
        Some(html)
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
        assert_eq!(docs.put("<p>first</p>".into()), first, "same html, same document");
        let second = docs.put("<p>second</p>".into());
        for n in 0..MAX_DOCS - 2 {
            docs.put(n.to_string());
        }
        // Reloading the first keeps it; the second, untouched, is the next to go.
        assert_eq!(docs.respond(&format!("/{first}")).status(), StatusCode::OK);
        docs.put("one more".into());
        assert_eq!(docs.respond(&format!("/{first}")).status(), StatusCode::OK);
        assert_eq!(
            docs.respond(&format!("/{second}")).status(),
            StatusCode::NOT_FOUND
        );
        // Large documents are dropped by total size too.
        for n in 0..MAX_TOTAL_BYTES / MAX_DOC_BYTES + 1 {
            docs.put(format!("{}{n:08}", "x".repeat(MAX_DOC_BYTES - 8)));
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
