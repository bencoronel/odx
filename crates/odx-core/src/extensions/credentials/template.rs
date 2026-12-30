//! Templates in credential flows: `{env.*}`, `{{secret:NAME}}`, `{{capture}}` and `{{capture:NAME}}`,
//! read by one tokenizer when a plugin is saved and when a flow runs.
use super::*;
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
enum Part<'a> {
    Text(&'a str),
    EnvUrl,
    EnvHost,
    EnvDatabase,
    EnvLogin,
    Secret(&'a str),
    /// The last captured value, or the one an earlier step saved under this name.
    Capture(Option<&'a str>),
}

fn tokenize(template: &str) -> Result<Vec<Part<'_>>> {
    let mut parts = Vec::new();
    let mut rest = template;
    while let Some(start) = [rest.find("{{"), rest.find("{env.")]
        .into_iter()
        .flatten()
        .min()
    {
        if start > 0 {
            parts.push(Part::Text(&rest[..start]));
        }
        let (open, close) = if rest[start..].starts_with("{{") {
            ("{{", "}}")
        } else {
            ("{", "}")
        };
        let after = &rest[start + open.len()..];
        let end = after
            .find(close)
            .ok_or_else(|| invalid(format!("unclosed {open}...{close} placeholder")))?;
        let tag = &after[..end];
        parts.push(match (open, tag) {
            ("{", "env.url") => Part::EnvUrl,
            ("{", "env.host") => Part::EnvHost,
            ("{", "env.database") => Part::EnvDatabase,
            ("{", "env.login") => Part::EnvLogin,
            ("{{", "capture") => Part::Capture(None),
            ("{{", _) if tag.starts_with("secret:") => Part::Secret(&tag["secret:".len()..]),
            ("{{", _) if tag.starts_with("capture:") => {
                Part::Capture(Some(&tag["capture:".len()..]))
            }
            _ => {
                return Err(invalid(format!(
                    "unknown placeholder {open}{tag}{close}; use {{env.url}}, {{env.host}}, {{env.database}}, {{env.login}}, {{{{secret:NAME}}}}, {{{{capture}}}} or {{{{capture:NAME}}}}"
                )));
            }
        });
        rest = &after[end + close.len()..];
    }
    if !rest.is_empty() {
        parts.push(Part::Text(rest));
    }
    Ok(parts)
}

/// How a value is written where the template puts it, so it cannot change what surrounds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Encoding {
    Raw,
    /// Percent-encoded, except `{env.url}` and `{env.host}`, which are parts of a URL already.
    Url,
    /// Like `Url`, for `match_url` and `finish_url`: a `*` in a value is not a wildcard, and secrets are refused.
    Pattern,
    Form,
    /// Escaped for the inside of a JSON string.
    Json,
}

impl Encoding {
    /// The encoding for a request body sent with this Content-Type.
    pub(super) fn of_body(content_type: Option<&str>) -> Self {
        let media = content_type
            .and_then(|value| value.split(';').next())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match media.as_str() {
            "application/x-www-form-urlencoded" => Self::Form,
            "application/json" => Self::Json,
            _ if media.ends_with("+json") => Self::Json,
            _ => Self::Raw,
        }
    }

    fn write(self, value: &str, out: &mut String) -> Result<()> {
        match self {
            Self::Raw => out.push_str(value),
            Self::Url | Self::Pattern | Self::Form => {
                out.push_str(&Zeroizing::new(links::url_encode(value)));
            }
            Self::Json => {
                let quoted = Zeroizing::new(serde_json::to_string(value)?);
                out.push_str(&quoted[1..quoted.len() - 1]);
            }
        }
        Ok(())
    }
}

/// What a running flow can put in its templates.
pub(super) struct Values<'a> {
    pub(super) env: &'a Environment,
    pub(super) secrets: &'a BTreeMap<String, String>,
    pub(super) captures: BTreeMap<String, Zeroizing<String>>,
    pub(super) last_capture: Option<Zeroizing<String>>,
}

impl Values<'_> {
    pub(super) fn render(&self, template: &str, encoding: Encoding) -> Result<Zeroizing<String>> {
        let env_url = self.env.url.trim_end_matches('/');
        let env_host = env_host_authority(env_url);
        let mut out = Zeroizing::new(String::with_capacity(template.len()));
        for part in tokenize(template)? {
            let value = match part {
                Part::Text(text) => {
                    out.push_str(text);
                    continue;
                }
                Part::EnvUrl | Part::EnvHost
                    if matches!(encoding, Encoding::Url | Encoding::Pattern) =>
                {
                    out.push_str(if part == Part::EnvUrl {
                        env_url
                    } else {
                        &env_host
                    });
                    continue;
                }
                Part::EnvUrl => env_url,
                Part::EnvHost => &env_host,
                Part::EnvDatabase => &self.env.database,
                Part::EnvLogin => &self.env.login,
                Part::Secret(_) if encoding == Encoding::Pattern => {
                    return Err(invalid("secrets are not allowed in URL match patterns"));
                }
                Part::Secret(name) => self.secrets.get(name).ok_or_else(|| {
                    invalid(format!(
                        "no secret named {name}: the user sets it in Settings > Plugins"
                    ))
                })?,
                Part::Capture(None) => self
                    .last_capture
                    .as_ref()
                    .ok_or_else(|| invalid("{{capture}} requires a previous step in the flow"))?,
                Part::Capture(Some(name)) => self.captures.get(name).ok_or_else(|| {
                    invalid(format!(
                        "{{{{capture:{name}}}}} requires a previous step with save_as \"{name}\""
                    ))
                })?,
            };
            encoding.write(value, &mut out)?;
        }
        Ok(out)
    }
}

pub(super) fn valid_ident(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// What the steps before a template make available to it.
pub(super) struct Earlier {
    pub(super) any: bool,
    pub(super) saved: HashSet<String>,
}

/// Placeholders of a template, checked when the plugin is saved.
pub(super) fn check_placeholders(
    template: &str,
    what: &str,
    allow_secrets: bool,
    earlier: &Earlier,
) -> Result<()> {
    for part in tokenize(template).map_err(|error| invalid(format!("{what}: {error}")))? {
        match part {
            Part::Secret(_) if !allow_secrets => {
                return Err(invalid(format!("{what}: secrets are not allowed here")));
            }
            Part::Secret(name) if !valid_ident(name) => {
                return Err(invalid(format!(
                    "{what}: secret names are 1 to 40 letters, digits or _"
                )));
            }
            Part::Capture(None) if !earlier.any => {
                return Err(invalid(format!(
                    "{what}: {{{{capture}}}} needs an earlier step"
                )));
            }
            Part::Capture(Some(name)) if !earlier.saved.contains(name) => {
                return Err(invalid(format!(
                    "{what}: {{{{capture:{name}}}}} has no earlier step saving \"{name}\""
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

/// `host` or `host:port` (when non-default) of an environment URL.
pub(in crate::extensions) fn env_host_authority(env_url: &str) -> String {
    let Ok(parsed) = url::Url::parse(env_url) else {
        return String::new();
    };
    let host = parsed.host_str().unwrap_or_default();
    match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// One spelling for URLs that mean the same: lowercase origin without its default port, and every
/// character but the separators `/ ? # & =` percent-encoded, so a rendered `%40` matches a literal `@`.
/// In a pattern, `*` stays a wildcard.
fn canonical(url: &str, pattern: bool) -> String {
    let after_scheme = url.find("://").map_or(0, |at| at + 3);
    let path_at = url[after_scheme..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |at| after_scheme + at);
    let (origin, rest) = url.split_at(path_at);
    let origin = origin.to_ascii_lowercase();
    let default_port = if origin.starts_with("https:") {
        ":443"
    } else {
        ":80"
    };
    let mut out = origin
        .strip_suffix(default_port)
        .unwrap_or(&origin)
        .to_owned();
    let bytes = rest.as_bytes();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        let escaped = bytes
            .get(at..at + 2)
            .filter(|_| byte == b'%')
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        let byte = match (escaped, byte) {
            (Some(value), _) => {
                at += 2;
                value
            }
            (None, b'/' | b'?' | b'#' | b'&' | b'=') => {
                out.push(char::from(byte));
                continue;
            }
            (None, b'*') if pattern => {
                out.push('*');
                continue;
            }
            // Form encoding writes spaces as `+`.
            (None, b'+') => b' ',
            (None, byte) => byte,
        };
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Whether `url` matches `pattern`, where `*` stands for any text (even none), however each one encodes its characters.
pub fn url_matches_pattern(url: &str, pattern: &str) -> bool {
    let (url, pattern) = (canonical(url, false), canonical(pattern, true));
    let (u, p) = (url.as_bytes(), pattern.as_bytes());
    let (mut ui, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut star_ui) = (None, 0usize);
    while ui < u.len() {
        if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            star_ui = ui;
            pi += 1;
        } else if pi < p.len() && p[pi] == u[ui] {
            ui += 1;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ui += 1;
            ui = star_ui;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Environment {
        Environment {
            url: "https://odoo.example.test:8443".into(),
            database: "prod&db*".into(),
            login: "alice@example.test".into(),
            ..Default::default()
        }
    }

    fn values<'a>(env: &'a Environment, secrets: &'a BTreeMap<String, String>) -> Values<'a> {
        Values {
            env,
            secrets,
            captures: BTreeMap::from([("code".into(), Zeroizing::new("a+b&c=d/e".into()))]),
            last_capture: Some(Zeroizing::new("last\"2\n".into())),
        }
    }

    #[test]
    fn values_are_encoded_for_the_place_they_go_to() {
        let env = env();
        let secrets = BTreeMap::from([("KEY".into(), "s e\"c".into())]);
        let values = values(&env, &secrets);
        let render = |template: &str, encoding| values.render(template, encoding).unwrap();

        assert_eq!(
            render(
                "{env.url}/cb?h={env.host}&db={env.database}&u={env.login}&c={{capture:code}}&s={{secret:KEY}}",
                Encoding::Url
            )
            .as_str(),
            "https://odoo.example.test:8443/cb?h=odoo.example.test:8443&db=prod%26db%2A&u=alice%40example.test&c=a%2Bb%26c%3Dd%2Fe&s=s%20e%22c"
        );
        let form = render(
            "code={{capture:code}}&redirect_uri={env.url}/cb&note={{capture}}",
            Encoding::Form,
        );
        let pairs: Vec<_> = url::form_urlencoded::parse(form.as_bytes())
            .into_owned()
            .collect();
        assert_eq!(
            pairs,
            [
                ("code".to_owned(), "a+b&c=d/e".to_owned()),
                (
                    "redirect_uri".to_owned(),
                    "https://odoo.example.test:8443/cb".to_owned()
                ),
                ("note".to_owned(), "last\"2\n".to_owned()),
            ]
        );
        let json: Value = serde_json::from_str(&render(
            r#"{"a":{"code":"{{capture}}","key":"{{secret:KEY}}"}}"#,
            Encoding::Json,
        ))
        .unwrap();
        assert_eq!(json["a"]["code"], "last\"2\n");
        assert_eq!(json["a"]["key"], "s e\"c");
        assert_eq!(
            render("Basic {{secret:KEY}}", Encoding::Raw).as_str(),
            "Basic s e\"c"
        );
        assert!(
            values
                .render("https://x/{{secret:KEY}}", Encoding::Pattern)
                .is_err()
        );
        for broken in ["{{capture", "{env.url", "{{nope}}", "{env.password}"] {
            assert!(values.render(broken, Encoding::Raw).is_err(), "{broken}");
        }
    }

    #[test]
    fn body_encoding_follows_the_content_type() {
        for (content_type, wanted) in [
            (
                Some("application/x-www-form-urlencoded; charset=UTF-8"),
                Encoding::Form,
            ),
            (Some("Application/JSON"), Encoding::Json),
            (Some("application/vnd.api+json"), Encoding::Json),
            (Some("text/plain"), Encoding::Raw),
            (None, Encoding::Raw),
        ] {
            assert_eq!(Encoding::of_body(content_type), wanted, "{content_type:?}");
        }
    }

    #[test]
    fn patterns_match_however_each_side_is_encoded() {
        for (url, pattern) in [
            (
                "https://odoo.example.test/auth/cb?token=abc",
                "https://odoo.example.test/auth/cb*",
            ),
            (
                "https://sub.login.example.test/a/b/done",
                "https://*.login.example.test/*/done",
            ),
            (
                "https://odoo.example.test/cb",
                "https://ODOO.example.test:443/cb",
            ),
        ] {
            assert!(url_matches_pattern(url, pattern), "{url} ~ {pattern}");
        }
        for (url, pattern) in [
            (
                "https://evil.example.test/auth/cb",
                "https://odoo.example.test/auth/cb*",
            ),
            (
                "https://odoo.example.test/cb?a=1%26b=2",
                "https://odoo.example.test/cb?a=1&b=2",
            ),
            (
                "https://odoo.example.test:8443/cb",
                "https://odoo.example.test/cb",
            ),
        ] {
            assert!(!url_matches_pattern(url, pattern), "{url} ~ {pattern}");
        }

        let env = env();
        let secrets = BTreeMap::new();
        let pattern = values(&env, &secrets)
            .render(
                "{env.url}/cb?db={env.database}&u={env.login}*",
                Encoding::Pattern,
            )
            .unwrap();
        for url in [
            "https://odoo.example.test:8443/cb?db=prod%26db*&u=alice@example.test&t=1",
            "https://odoo.example.test:8443/cb?db=prod%26db%2a&u=alice%40example.test",
        ] {
            assert!(url_matches_pattern(url, &pattern), "{url}");
        }
        assert!(
            !url_matches_pattern(
                "https://odoo.example.test:8443/cb?db=prod%26dbOTHER&u=alice@example.test",
                &pattern
            ),
            "a * in a value is not a wildcard"
        );
    }
}
