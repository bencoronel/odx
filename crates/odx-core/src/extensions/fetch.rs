//! Calls a plugin makes to its declared hosts: checked, given its secrets and recorded in Activity.
use super::*;

/// Whether one of `hosts` covers `host` on `port`: a pattern without a port covers 443 only.
pub(super) fn host_allowed(hosts: &[String], host: &str, port: u16) -> bool {
    hosts.iter().any(|pattern| {
        let (name, wanted) = match pattern.rsplit_once(':') {
            Some((name, port)) => (name, port.parse::<u16>().ok()),
            None => (pattern.as_str(), None),
        };
        let name_ok = match name.strip_prefix("*.") {
            Some(suffix) => host
                .strip_suffix(suffix)
                .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
            None => host == name,
        };
        name_ok && wanted.unwrap_or(443) == port
    })
}

/// Refuses the headers Odx sets on every call a plugin declares or makes.
pub(super) fn check_not_reserved(name: &reqwest::header::HeaderName) -> Result<()> {
    if matches!(
        name.as_str(),
        "host" | "content-length" | "connection" | "transfer-encoding"
    ) {
        return Err(invalid(format!("Odx sets the {name} header itself")));
    }
    Ok(())
}

/// Whether `name` may name a secret or a credential capture.
pub(super) fn valid_ident(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `value` with each `{{secret:NAME}}` replaced by the stored secret.
pub(super) fn with_secrets(value: &str, secrets: &BTreeMap<String, String>) -> Result<String> {
    const OPEN: &str = "{{secret:";
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find(OPEN) {
        out.push_str(&rest[..start]);
        let after = &rest[start + OPEN.len()..];
        let end = after
            .find("}}")
            .ok_or_else(|| invalid("{{secret:NAME}} is not closed"))?;
        let name = &after[..end];
        out.push_str(secrets.get(name).ok_or_else(|| {
            invalid(format!(
                "no secret named {name}: the user sets it in Settings > Plugins"
            ))
        })?);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

impl Core {
    /// A call to one of the plugin's hosts, made here so it is checked, recorded in Activity and
    /// given the plugin's secrets without the page seeing them. No redirects are followed.
    pub async fn plugin_fetch(&self, id: &str, request: PluginFetch) -> Result<Value> {
        let plugin = self.allowed_plugin(id, PluginPermission::Net).await?;
        let url = reqwest::Url::parse(request.url.trim())
            .map_err(|_| invalid("url must be an absolute https:// URL"))?;
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return Err(invalid("url must be https://, without credentials in it"));
        }
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let port = url.port_or_known_default().unwrap_or(443);
        if !host_allowed(&plugin.hosts, &host, port) {
            return Err(invalid(format!(
                "{host}:{port} is not among the plugin's hosts"
            )));
        }
        let method = request
            .method
            .as_deref()
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        if !["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"].contains(&method.as_str()) {
            return Err(invalid("method: GET, POST, PUT, PATCH, DELETE or HEAD"));
        }
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|_| invalid("method is not valid"))?;
        let body = request.body.unwrap_or_default();
        if body.len() > MAX_FETCH_BODY {
            return Err(invalid(format!(
                "a request body is up to {MAX_FETCH_BODY} bytes"
            )));
        }
        let given = request.headers.unwrap_or_default();
        if given.len() > MAX_FETCH_HEADERS {
            return Err(invalid(format!("up to {MAX_FETCH_HEADERS} headers")));
        }
        let (secrets, proxy): (BTreeMap<String, String>, _) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let data = v.data();
            // The default proxy, the one environments inherit.
            let proxy = data
                .default_proxy
                .as_ref()
                .and_then(|id| data.proxies.iter().find(|p| &p.id == id))
                .map(|p| p.settings.clone());
            (get(v, SECRETS, &secrets_id(id))?.unwrap_or_default(), proxy)
        };
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in given {
            let name = reqwest::header::HeaderName::from_bytes(name.trim().as_bytes())
                .map_err(|_| invalid(format!("header name {name} is not valid")))?;
            check_not_reserved(&name)?;
            let mut value =
                reqwest::header::HeaderValue::from_str(&with_secrets(&value, &secrets)?)
                    .map_err(|_| invalid(format!("header {name} has a value that is not valid")))?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        // The record names the call, never header values or the body: they may hold secrets.
        let operation = format!("fetch:{host}");
        let mut audit = self
            .log_as(
                None,
                "",
                &operation,
                AuditOutcome::Attempted,
                AuditDetails::outside(&serde_json::json!({
                    "plugin": plugin.name,
                    "method": method.as_str(),
                    "url": url.as_str(),
                    "headers": headers.keys().map(|k| k.as_str()).collect::<Vec<_>>(),
                    "body_bytes": body.len(),
                })),
            )
            .await?;
        // Some APIs echo the request, headers included: the page gets them masked (encoded echoes
        // still pass). Read a little past the limit so a secret at the cut is masked whole.
        let longest = secrets.values().map(String::len).max().unwrap_or(0);
        let result = fetch(
            proxy.as_ref(),
            method,
            url,
            headers,
            body,
            MAX_FETCH_RESPONSE + longest,
        )
        .await
        .map(|mut response| {
            if let Some(text) = response["body"].as_str() {
                let (text, cut) = masked_body(text, &secrets, MAX_FETCH_RESPONSE);
                response["body"] = text.into();
                if cut {
                    response["truncated"] = true.into();
                }
            }
            response
        });
        let nowhere = crate::config::Environment::default();
        match &result {
            Ok(response) => audit.finish(
                &nowhere,
                Ok(&serde_json::json!({
                    "status": response["status"],
                    "truncated": response["truncated"],
                })),
            ),
            Err(error) => audit.finish_odx_error(&nowhere, error),
        }
        let outcome = if result.is_ok() {
            AuditOutcome::Succeeded
        } else {
            AuditOutcome::Failed
        };
        self.log_outcome_as(audit, None, "", &operation, outcome)
            .await?;
        result
    }
}

/// Each secret value replaced by its name; longest first, so a secret inside another one is not split.
pub(super) fn hide_secrets(text: &str, secrets: &BTreeMap<String, String>) -> String {
    let mut secrets: Vec<_> = secrets.iter().collect();
    secrets.sort_by_key(|(_, value)| std::cmp::Reverse(value.len()));
    let mut text = text.to_owned();
    for (name, value) in secrets {
        text = text.replace(value.as_str(), &format!("[secret:{name}]"));
    }
    text
}

/// `text` with its secrets masked, then cut to `max` bytes; also drops a tail that starts a secret.
pub(super) fn masked_body(
    text: &str,
    secrets: &BTreeMap<String, String>,
    max: usize,
) -> (String, bool) {
    let mut text = hide_secrets(text, secrets);
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    let tail = secrets
        .values()
        .flat_map(|value| {
            (1..value.len())
                .filter(|&k| value.is_char_boundary(k))
                .map(|k| &value[..k])
        })
        .filter(|prefix| text.ends_with(prefix))
        .map(str::len)
        .max()
        .unwrap_or(0);
    text.truncate(text.len() - tail);
    (text, true)
}

/// An address a plugin may reach: none on this machine, its networks or other special ranges.
pub(super) fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    let v4 = |ip: std::net::Ipv4Addr| {
        let [a, b, ..] = ip.octets();
        !(ip.is_loopback()
            || ip.is_private()
            || ip.is_link_local()
            || ip.is_unspecified()
            || ip.is_multicast()
            || ip.is_broadcast()
            || a == 0
            || (a == 100 && (64..128).contains(&b)))
    };
    match ip {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(mapped) => v4(mapped),
            None => {
                !(ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || ip.is_unique_local()
                    || ip.is_unicast_link_local())
            }
        },
    }
}

/// Resolves plugin hosts and keeps only public addresses, so a name cannot point a fetch inward.
struct PublicResolver;
impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<_> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| public_ip(a.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(format!("{host} resolves to no public address").into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// HTTP client for a plugin's own hosts: no redirects; public addresses only when direct.
pub(super) fn http_client(
    proxy: Option<&ProxySettings>,
    connect: std::time::Duration,
    total: Option<std::time::Duration>,
) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("Odx/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect);
    if let Some(total) = total {
        builder = builder.timeout(total);
    }
    let builder = match proxy {
        // shortcut: Basic auth only, no Digest relay like Odoo calls have; add it if a plugin proxy needs Digest.
        // The proxy resolves the host, so private addresses can't be refused here: it decides what it reaches.
        Some(p) => {
            let mut config = reqwest::Proxy::all(p.url.as_str()).map_err(|_| {
                OdxError::validation("validation.proxy.url_invalid", "invalid proxy URL")
            })?;
            if !p.username.is_empty() {
                config = config.basic_auth(p.username.as_str(), p.password.as_str());
            }
            builder.proxy(config)
        }
        // Direct: only public addresses, checked on the address connected to.
        None => builder.no_proxy().dns_resolver(PublicResolver),
    };
    builder
        .build()
        .map_err(|_| OdxError::Upstream("could not create HTTP client".into()))
}

pub(super) async fn fetch(
    proxy: Option<&ProxySettings>,
    method: reqwest::Method,
    url: reqwest::Url,
    headers: reqwest::header::HeaderMap,
    body: String,
    limit: usize,
) -> Result<Value> {
    let failed = |e: reqwest::Error| OdxError::Upstream(e.without_url().to_string());
    // The client of the last proxy used; a change of proxy builds a new one.
    static CLIENT: std::sync::Mutex<Option<(Option<ProxySettings>, reqwest::Client)>> =
        std::sync::Mutex::new(None);
    let client = {
        let mut cached = CLIENT.lock().unwrap_or_else(|e| e.into_inner());
        match cached.as_ref() {
            Some((used, client)) if used.as_ref() == proxy => client.clone(),
            _ => {
                let client = http_client(
                    proxy,
                    std::time::Duration::from_secs(5),
                    Some(std::time::Duration::from_secs(30)),
                )?;
                *cached = Some((proxy.cloned(), client.clone()));
                client
            }
        }
    };
    let mut call = client.request(method, url).headers(headers);
    if !body.is_empty() {
        call = call.body(body);
    }
    let mut response = call.send().await.map_err(failed)?;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        let room = limit - bytes.len();
        if chunk.len() > room {
            bytes.extend_from_slice(&chunk[..room]);
            truncated = true;
            break;
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::json!({
        "status": status,
        "ok": (200..300).contains(&status),
        "content_type": content_type,
        "body": String::from_utf8_lossy(&bytes),
        "truncated": truncated,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetches_reach_only_public_addresses() {
        for (ip, public) in [
            ("93.184.216.34", true),
            ("2606:2800:220:1::1", true),
            ("100.128.0.1", true),
            ("127.0.0.1", false),
            ("10.1.2.3", false),
            ("172.16.0.1", false),
            ("172.31.255.255", false),
            ("192.168.1.1", false),
            ("169.254.169.254", false),
            ("100.64.0.1", false),
            ("100.127.255.255", false),
            ("0.0.0.0", false),
            ("0.1.2.3", false),
            ("224.0.0.1", false),
            ("255.255.255.255", false),
            ("::1", false),
            ("::", false),
            ("fe80::1", false),
            ("fc00::1", false),
            ("fd12:3456::1", false),
            ("ff02::1", false),
            ("::ffff:127.0.0.1", false),
            ("::ffff:169.254.169.254", false),
            ("::ffff:93.184.216.34", true),
        ] {
            assert_eq!(public_ip(ip.parse().unwrap()), public, "{ip}");
        }
    }

    #[test]
    fn calls_reach_only_listed_hosts_and_secrets_fill_headers() {
        let hosts = [
            "api.example.com".to_owned(),
            "*.example.org:8443".to_owned(),
        ];
        assert!(host_allowed(&hosts, "api.example.com", 443));
        assert!(!host_allowed(&hosts, "api.example.com", 8443));
        assert!(!host_allowed(&hosts, "evil-api.example.com", 443));
        assert!(host_allowed(&hosts, "eu.example.org", 8443));
        assert!(
            !host_allowed(&hosts, "example.org", 8443),
            "a wildcard needs a subdomain"
        );
        assert!(!host_allowed(&hosts, "badexample.org", 8443));
        let secrets = BTreeMap::from([("TOKEN".to_owned(), "s3cr3t".to_owned())]);
        assert_eq!(
            with_secrets("Bearer {{secret:TOKEN}}", &secrets).unwrap(),
            "Bearer s3cr3t"
        );
        assert!(with_secrets("{{secret:OTHER}}", &secrets).is_err());
        assert!(with_secrets("{{secret:TOKEN", &secrets).is_err());
        assert_eq!(with_secrets("plain", &secrets).unwrap(), "plain");
        assert_eq!(
            hide_secrets(r#"{"sent":"Bearer s3cr3t"}"#, &secrets),
            r#"{"sent":"Bearer [secret:TOKEN]"}"#
        );
        // Masked before the cut: a secret across it does not leak its start.
        assert_eq!(masked_body("abcds3c", &secrets, 6), ("abcd".into(), true));
        assert_eq!(
            masked_body("ab s3cr3t", &secrets, 100),
            ("ab [secret:TOKEN]".into(), false)
        );
    }
}
