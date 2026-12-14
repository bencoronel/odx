//! Artifact documents, served from their own `odx-artifact:` origin. A `srcdoc` frame inherits the
//! app's CSP (`script-src 'self'`), which blocks every inline script an artifact has; a document
//! from this scheme gets the artifact CSP instead.
use std::{
    borrow::Cow,
    collections::{VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Mutex,
};
use tauri::http::{Response, StatusCode, header};

pub const SCHEME: &str = "odx-artifact";
/// One per artifact frame, kept while frames may reload them; the least recently used go first
/// past either limit, so the frames of open dashboards (and kept-mounted pages) keep theirs.
const MAX_DOCS: usize = 1024;
const MAX_TOTAL_BYTES: usize = 64_000_000;
pub const MAX_DOC_BYTES: usize = 2_000_000;
const ARTIFACT_CSP: &str =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:";

struct StoredDoc {
    id: String,
    hash: u64,
    html: String,
}

#[derive(Default)]
struct ArtifactStore {
    docs: VecDeque<StoredDoc>,
    next: u64,
    total_bytes: usize,
}

#[derive(Default)]
pub struct ArtifactDocs {
    store: Mutex<ArtifactStore>,
}

fn hash_html(html: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    html.hash(&mut hasher);
    hasher.finish()
}

impl ArtifactDocs {
    /// Keeps a document and returns the id its frame loads. The same html again gets the same id
    /// (and becomes the most recently used), so a remounted frame reuses its document.
    pub fn put(&self, html: String) -> String {
        let hash = hash_html(&html);
        let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = store
            .docs
            .iter()
            .position(|kept| kept.hash == hash && kept.html == html)
            && let Some(doc) = store.docs.remove(pos)
        {
            let id = doc.id.clone();
            store.docs.push_back(doc);
            return id;
        }
        store.next += 1;
        let id = format!("doc-{}", store.next);
        store.total_bytes += html.len();
        store.docs.push_back(StoredDoc {
            id: id.clone(),
            hash,
            html,
        });
        while store.docs.len() > 1
            && (store.docs.len() > MAX_DOCS || store.total_bytes > MAX_TOTAL_BYTES)
        {
            if let Some(removed) = store.docs.pop_front() {
                store.total_bytes -= removed.html.len();
            }
        }
        id
    }

    /// A document by id; reading it makes it the most recently used.
    fn get(&self, id: &str) -> Option<String> {
        let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let pos = store.docs.iter().position(|d| d.id == id)?;
        let doc = store.docs.remove(pos)?;
        let html = doc.html.clone();
        store.docs.push_back(doc);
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
        assert_eq!(
            docs.put("<p>first</p>".into()),
            first,
            "same html, same document"
        );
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

    #[test]
    fn concurrent_puts_of_same_html_deduplicate_to_one_id() {
        use std::sync::{Arc, Barrier};
        let docs = Arc::new(ArtifactDocs::default());
        let threads = 8;
        let barrier = Arc::new(Barrier::new(threads));
        let html = "<div>same artifact</div>".to_owned();
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                let docs = Arc::clone(&docs);
                let barrier = Arc::clone(&barrier);
                let html = html.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    docs.put(html)
                })
            })
            .collect();
        let ids: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(ids.iter().all(|id| id == &ids[0]), "{ids:?}");
    }
}
