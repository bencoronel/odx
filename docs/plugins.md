# Plugin reference

What a plugin manifest can declare, with an example of each. An agent creates plugins with the
`plugin_save` tool; you can also import one in **Settings → Plugins**. Every plugin starts turned off:
review what it declares there and turn it on.

- [Credential flows](#credential-flows)
- [Rule packs](#rule-packs)
- [Health checks](#health-checks)
- [Environment facts](#environment-facts)
- [Terminal table views](#terminal-table-views)
- [Events](#events)
- [External links](#external-links)
- [Environment sources](#environment-sources)
- [Agent context (MCP resources & prompts)](#agent-context-mcp-resources--prompts)
- [Context rules](#context-rules)

## Credential flows

Plugins with the `credentials` permission can declare one or more `credential_flows` in their manifest
so Odx can sign in to an environment and renew its credential without ever exposing the captured value
to the plugin page.

Each flow lists ordered `browser` and/or `http` steps and an `apply` destination (`secret` to store the
value as the environment's password/API key across XML-RPC, JSON-RPC and JSON-2, or `header` to set a
sensitive HTTP header with a `{{value}}` template). `browser` steps open an isolated, ephemeral web
window (no shared cookies, no Tauri API or plugin bridge) and capture from a query parameter, fragment
or environment cookie when a URL matches `match_url`; `http` steps make direct HTTPS requests without
redirects to hosts declared in `hosts`, using plugin secrets (`{{secret:NAME}}`) or values captured by
earlier steps (`{{capture}}`, `{{capture:NAME}}`). A `browser` step starts on the environment itself or on
a host in `hosts`; its window title always shows the host it is on. `cancel_navigation` stops at the
captured page, so it cannot be combined with `finish_url`.

Write placeholders without encoding them yourself. Odx percent-encodes every value in a URL except
`{env.url}` and `{env.host}`, and in a body it follows the step's `Content-Type`: form encoding for
`application/x-www-form-urlencoded`, JSON string escaping for `application/json` (put the placeholder
inside quotes), and the value as it is for anything else. Header values are never encoded, and control
characters in them are refused.

Both kinds of step use the environment's proxy. The sign-in window takes `http://` and `socks5h://`
proxies without username and password; with any other proxy the sign-in fails instead of connecting
directly.

```json
{
  "name": "Example sign-in",
  "html": "<p>Declarative sign-in provider.</p>",
  "permissions": ["credentials"],
  "hosts": ["login.example.test"],
  "credential_flows": [
    {
      "id": "sign-in",
      "label": "Example sign-in",
      "steps": [
        {
          "kind": "browser",
          "url": "https://login.example.test/authorize?target={env.url}&db={env.database}&login={env.login}",
          "match_url": "https://{env.host}/auth/callback*",
          "capture": { "from": "query", "name": "code" },
          "finish_url": "https://{env.host}/web*",
          "save_as": "auth_code"
        },
        {
          "kind": "http",
          "url": "https://login.example.test/token",
          "method": "POST",
          "headers": {
            "Authorization": "Basic {{secret:CLIENT_BASIC}}",
            "Content-Type": "application/x-www-form-urlencoded"
          },
          "body": "code={{capture:auth_code}}",
          "capture": { "from": "json", "pointer": "/session_token" },
          "expires_in_pointer": "/expires_in"
        }
      ],
      "apply": { "target": "secret" },
      "timeout_secs": 180
    }
  ]
}
```

Any change to a plugin's permissions, hosts or `credential_flows` (including switching `browser_profile`)
turns it off until you review and re-enable it. By default, browser steps use an `ephemeral` profile
that discards cookies and storage after each run; setting `"browser_profile": "persistent"` stores
session cookies in a dedicated per-plugin, per-flow directory beside the vault so the provider
can remember the session between sign-ins (less isolation between runs in exchange for less sign-in
friction). You can clear a flow's browser profile from **Settings → Plugins**, and Odx deletes it
automatically when the flow is removed or stops being persistent, when you delete the plugin or when you
reset the vault. Once an environment is linked to a flow in **Environments**, click **Sign in** to run it;
if Odoo later rejects the credential, Odx marks the environment as needing sign-in (and informs MCP
agents that you must sign in again in Odx) without opening windows automatically or revoking pending
approvals when you renew. If the environment or its plugin changes while you sign in, the credential is not
saved. Moving a linked environment to another server, database or user, or changing or removing its flow,
also removes its sensitive headers. An environment being created can only use flows of plugins that cover
every environment. To sign in across multiple environments at once, use **Sign in to all** from
the Environments list menu, the multi-select bulk panel, or the command palette (`Ctrl+K`): Odx runs
each flow sequentially, lets you cancel at any point, skips failures without stopping the rest, and
writes one Activity record summarizing the batch.

## Rule packs

A plugin with the `rules` permission can declare named `rule_packs` using the same rule format as
Odx's built-in rules (block rules for read, write or delete with exact or bounded-regex selectors, or
write auto-approval rules), up to 64 KiB of JSON in all. Any change to `rule_packs` turns the plugin off
until you review and re-enable it, and packs whose rules changed have to be activated again. While one
of its packs is active, agents can rename the plugin but not edit, restore or delete it.

```json
{
  "name": "Example Safety Rules",
  "html": "<p>Policy rule pack provider.</p>",
  "permissions": ["rules"],
  "rule_packs": [
    {
      "id": "protect-partners",
      "name": "Protect partner deletes",
      "description": "Blocks deleting res.partner records.",
      "rules": [
        {
          "action": "block",
          "name": "No partner delete",
          "model_selector": { "kind": "exact", "value": "res.partner" },
          "operations": ["delete"],
          "method": "all",
          "kind": "method"
        }
      ]
    }
  ]
}
```

Enable or disable packs globally in **Settings → Security** or per environment in the environment's
**Rules** tab. Rules from an active pack appear read-only tagged with their plugin name, disappear
immediately when the plugin is turned off, and can never relax a block rule you defined yourself. A
blocked call names its rule, pack and plugin. If an active pack cannot be read, Odx sends nothing until
you turn the pack off or fix the plugin.

## Health checks

A plugin can declare per-environment `health_checks`: either declarative `search_count` / `read_group`
queries on its declared `models` (requiring `odoo:read`, with `warn_above`, `error_above` or both
and a minimum `interval_secs` of 30 seconds) or `bridge` checks reported from its sandboxed code via
`odx.reportHealthCheck({ environment, check_id, status, label, detail })`.

```json
{
  "name": "Example Queue Monitor",
  "html": "<p>Monitors failed messages.</p>",
  "permissions": ["odoo:read"],
  "models": ["mail.mail"],
  "placements": ["page", "status"],
  "health_checks": [
    {
      "id": "failed-mail",
      "label": "Failed emails",
      "kind": "search_count",
      "model": "mail.mail",
      "domain": [["state", "=", "exception"]],
      "warn_above": 5,
      "error_above": 25,
      "interval_secs": 120
    }
  ]
}
```

Declarative checks run through the same rules, redactions and Activity log as any other read, cached
for their configured interval, or for up to a minute when they could not be read. They run four at a
time and hold back a connection's report for at most 15 seconds. While the vault is unlocked and its
window is visible, Odx also runs them in the background: one environment every ten seconds, each at most
once every five minutes, so a full round of 200 environments takes over half an hour. Failing checks surface in `HealthChip` / `HealthDot`, the connection
problems filter, the status bar (when the plugin includes the `status` placement) and the MCP `envs`
tool, without marking the environment itself unreachable. Changing `health_checks` turns the plugin
off until reviewed.

## Environment facts

A plugin can declare computed per-environment metadata in `environment_facts`: declarative reads
with a per-fact `ttl_secs` (60–604800, default 3600) or `bridge` facts reported from its sandboxed
code via `odx.reportFact({ environment, key, value })`. Each fact has a unique `key` (up to 40
letters, digits, `_` or `-`), a `label`, and a `kind`: `server_version` (Odoo `common.version`, no
`odoo:read` needed), `exists` or `count` (`search_count` on a declared model), `field`
(`search_read(limit=1)` returning the formatted scalar or many2one display value), or `bridge`.
Declarative model reads require `odoo:read` and the model in `models`; domains cannot follow
relations and values are capped at 200 characters. A field that is empty, or has no record, gives an
empty value.

```json
{
  "name": "Example Environment Info",
  "html": "<p>Publishes environment metadata.</p>",
  "permissions": ["odoo:read"],
  "models": ["ir.module.module", "res.company"],
  "environment_facts": [
    { "key": "version", "label": "Odoo version", "kind": "server_version", "ttl_secs": 3600 },
    {
      "key": "has-sales",
      "label": "Sales installed",
      "kind": "exists",
      "model": "ir.module.module",
      "domain": [["name", "=", "sale"], ["state", "=", "installed"]]
    },
    {
      "key": "company-count",
      "label": "Companies",
      "kind": "count",
      "model": "res.company",
      "domain": []
    },
    {
      "key": "main-company",
      "label": "Main company",
      "kind": "field",
      "model": "res.company",
      "domain": [["id", "=", 1]],
      "field": "name"
    },
    { "key": "build", "label": "Build", "kind": "bridge" }
  ]
}
```

Facts that read a model run through the same policy rules, field redactions and Activity log as any
other Odoo read. `server_version` only asks the server for its version and reads no
records, so no rule applies and Activity does not list it. All are cached until their TTL expires (or until the environment or plugin changes).
Environment detail shows a **Metadata** panel with key/label/value rows, a plugin badge and a
Refresh button, and the environment list can filter and search by facts. MCP `envs` and `whoami`
include cached facts under a stable `<slug>__<plugin_id>` namespace (for example
`{ "example-environment-info__<id>": { "version": "17.0" } }`) so installing another plugin with
the same display name never changes existing keys. Changing `environment_facts` turns the plugin
off until reviewed.

## Terminal table views

A plugin can replace the default Terminal table for one or more models with its own view. Declare
`"table_view"` in `placements`, hold `"odoo:read"` with those models listed in `models`, and list
up to 10 unique models with labels in `table_views` (`model` plus a 1 to 80 character `label`). A
`table_view` plugin is never declarative-only: it needs non-empty `html`, and it runs in the same
artifact sandbox and bridge permissions as any plugin. When a Terminal result has one of those
models and runs on an environment in the plugin's scope, its table footer shows a **View with
label** toggle; the normal table stays the default view until toggled, and a **Table view** button
switches back to it (unmounting the plugin view). Plugins placed only as `table_view` do not get a
sidebar page.

The plugin receives the already-redacted rows the Terminal received in `odx.context`:

```json
{
  "surface": "table_view",
  "environment": "<environment id>",
  "model": "res.partner",
  "rows": [[7, "Ada", "[REDACTED]"]],
  "columns": ["id", "name", "password"],
  "ids": [7]
}
```

It can render those rows directly. When it also holds `odoo:read` with models listed in `models`,
its bridge (`odx.query`, `odx.call`, `odx.fields`) can load related records through the same policy
rules and redactions as every other read. Changing `table_views` or the `table_view` placement turns
the plugin off until reviewed.

```json
{
  "name": "Example Partner Table",
  "html": "<style>#root{padding:8px}</style><div id=\"root\"></div><script>window.odx.onData(({ context }) => { if (context && context.surface === \"table_view\") { document.getElementById(\"root\").textContent = context.rows.map((row) => row.join(\" · \")).join(\" | \"); } });</script>",
  "permissions": ["odoo:read"],
  "models": ["res.partner"],
  "placements": ["table_view"],
  "table_views": [{ "model": "res.partner", "label": "Contact cards" }]
}
```

## Events

A plugin page can tell something outside Odx that something happened, for example when you press one
of its buttons. The plugin declares up to 10 `events` (lowercase letters, digits and `-`, up to 40)
and emits them with `odx.emit(name, data)`. It needs no permission: the plugin names the event and its
data, and nothing else. Who receives it is your decision.

```json
{
  "name": "Example Order Board",
  "html": "<button onclick=\"odx.emit('order-ready', { order: 42, priority: 'high' })\">Send to my agent</button>",
  "events": [
    { "name": "order-ready", "description": "An order is ready: {order, priority}" }
  ]
}
```

`data` is up to 16 KiB of JSON. `odx.emit` answers with the event's id, works only from a page you can
see, at most once every 1.5 seconds, and is refused while another question waits for you. Changing
`events` turns the plugin off until reviewed, and drops the events still in its queue.

### Agents read the queue

Each event waits, encrypted in the vault, until an agent marks it as received: the newest 100 of each
plugin, for 7 days. Agents call `plugin_events`:

- `wait_seconds` (up to 300) waits for an event when there is none.
- `received` takes the ids already handled, which leave the queue.
- `plugin` limits it to one plugin.

An agent only gets events of plugins that are on and whose environments it may all use.

### Send an event to a program

In **Settings → Plugins** you can give each event a program and fixed arguments, one per line. The
program must be the absolute path of an executable file. Odx starts it without a shell, in your home
directory, and writes one JSON object to its standard input:

```json
{ "id": "…", "plugin": { "id": "…", "name": "Example Order Board" }, "event": "order-ready", "at": "2026-12-01T10:00:00Z", "data": { "order": 42, "priority": "high" } }
```

For example, this script writes each order to a file (it needs `jq`):

```sh
#!/bin/sh
jq -r '"\(.data.order): \(.data.priority)"' >> "$HOME/orders-ready.txt"
```

Odx shows you the program, its arguments and the data, and asks before it runs. You can tell it not to
ask again; it asks again when the plugin or the destination changes. The program runs with your user's
permissions, so treat `data` in it as text written by someone else. Only you set the program, in the
window: plugins and agents cannot see or change it, and exported plugins and team bundles leave it out.

Up to 8 programs run at once, and they keep running when Odx closes. Activity records each event, each
run and how it ended, with the first 4 KiB of the program's errors. An event sent to a program also
stays in the queue for agents.

## External links

A plugin can declare external `links` to open from Odx: HTTPS (or loopback `http://localhost`,
`http://127.0.0.1`, `http://[::1]`, or `{env.url}`) URL templates with no secrets. Each link has a
unique `id` (up to 40 letters, digits, `_` or `-`), a `label`, an optional Odx `icon`, and an
optional `model` (an Odoo model name). Link-only plugins are declarative and need no `html` or
placement.

```json
{
  "name": "Example Ops Links",
  "links": [
    {
      "id": "instance",
      "label": "Ops instance",
      "icon": "globe",
      "url": "https://ops.example.test/instances/{env.database}?v={fact:version}"
    },
    {
      "id": "partner",
      "label": "Partner details",
      "icon": "user",
      "url": "https://ops.example.test/res.partner/{id}?db={env.database}",
      "model": "res.partner"
    }
  ]
}
```

Templates allow `{env.url}`, `{env.host}`, `{env.database}`, `{env.name}`, `{env.stage}`,
`{env.tags}` (sorted tags joined with `,`), and `{fact:KEY}`. `{fact:KEY}` reads the cached
`environment_facts` of the environment: the declaring plugin's own facts first, then any other
enabled plugin in scope (deterministically by plugin id); a missing or empty fact hides the link
instead of rendering a broken placeholder. Substituted values are URL-encoded except `{env.url}`
and `{env.host}`. Links with a `model` may also use `{model}` and `{id}`; they appear under Terminal
tables of that model (opening for the selected or first row), while environment links appear in the
environment's **External links** panel and in Ctrl+K as `<label> · <environment>`. Secrets
(`{{secret:...}}`, `{secret...}`), unknown placeholders and non-web schemes are rejected. Plain
`http://` is only allowed to loopback hosts, or to the environment's own host in a template that
starts with `{env.url}`. The final URL is validated and opened in the browser through
`openExternal`; changing `links` turns the plugin off until reviewed.

## Environment sources

A plugin with the `environment_sources` permission can declare one or more `environment_sources` that
propose environment drafts (name, URL, database, login, project, stage, tags, non-sensitive headers,
and an optional `credential_flow_id` pointing to a flow on the same plugin). A source can be
declarative (`kind: "http"` against a host in `hosts` using `{{secret:NAME}}`, a JSON `list_pointer`
and field `mapping`) or code-driven (`kind: "bridge"`, calling
`odx.submitEnvironmentSource(sourceId, drafts)`).

```json
{
  "name": "Example Catalog",
  "html": "<p>Syncs environments from a directory.</p>",
  "permissions": ["environment_sources"],
  "hosts": ["catalog.example.test"],
  "environment_sources": [
    {
      "id": "instances",
      "label": "Example instances",
      "kind": "http",
      "url": "https://catalog.example.test/api/instances",
      "headers": { "Authorization": "Bearer {{secret:API_TOKEN}}" },
      "list_pointer": "/items",
      "mapping": {
        "external_key": "id",
        "name": "name",
        "url": "/url",
        "database": "/db",
        "login": "/login",
        "stage": "/stage",
        "tags": "/tags"
      }
    }
  ]
}
```

Odx never creates, updates or deletes environments automatically: syncing shows a diff (new, changed,
unchanged and missing) and applies only what you select, all or nothing. Rows with an error are listed
with the reason and the rest can still be imported. Sources can never supply secrets or sensitive
headers, `{{secret:NAME}}` is not allowed in the host of a source `url`, and newly imported
environments always start read-only with provenance recorded for future syncs.

`project`, `stage`, `tags`, `headers` and `credential_flow_id` are only managed when the source sends
them. A field that is not mapped, or missing from the row or draft, keeps whatever you set in Odx. One
that is present but empty (`""` or `[]`; also `null` or `false` in an HTTP source) clears it; an
`http` source's own `credential_flow_id` only applies to rows that do not send one, and a `stage` Odx
does not know is ignored. A flow of another installed plugin is never replaced or unlinked. Changing
the URL, database or login clears the key, the sensitive headers, the rules and the write mode;
changing the flow clears the sensitive headers. If a plugin is reinstalled, its new source adopts the
environments of the old one that have the same URL, database and login.

An environment that would point to another server, database or user starts unselected in the diff.
`submitEnvironmentSource` works only from the plugin page on screen, and is refused while another diff
is open.

## Agent context (MCP resources & prompts)

A plugin with the `mcp_context` permission can declare static, text-only MCP `resources` (served at
`odx://plugin/<plugin_id>/<slug>`) and optional `prompts` (placeholders such as `{{environment}}`
are substituted when a client calls `prompts/get`). Odx serves the declared text directly and never
runs the plugin page to read a resource or render a prompt.

```json
{
  "name": "Example Sales Guide",
  "html": "<p>Reference notes for sales agents.</p>",
  "permissions": ["mcp_context"],
  "resources": [
    {
      "slug": "models/res.partner",
      "name": "Contact guide",
      "description": "How contacts, companies and addresses fit together",
      "mime_type": "text/markdown",
      "model": "res.partner",
      "environments": ["Production"],
      "content": "# res.partner\n\nContacts and companies for example.test customers."
    }
  ],
  "prompts": [
    {
      "name": "review_order",
      "description": "Prepare a sale.order review",
      "model": "sale.order",
      "arguments": [
        { "name": "environment", "description": "Environment name", "required": true }
      ],
      "template": "Review open sale.order records in {{environment}} and list risks."
    }
  ]
}
```

Resources can be `text/plain`, `text/markdown` (default) or `application/json`, up to 64 KiB each
and 256 KiB total per plugin (20 resources and 10 prompts, templates up to 32 KiB). A resource or
prompt is visible only to clients whose granted environments intersect its effective scope (the
plugin's `environments` intersected with the resource's or prompt's `environments`, empty meaning all). Disabling the
plugin hides its resources and prompts immediately. When a resource names a `model`, the MCP
`fields` tool adds `plugin_context` hints and `models` adds `plugin_context_models` for that model
on environments it covers. Changing `resources` or `prompts` turns the plugin off until reviewed.

## Context rules

A plugin with the `context_rules` permission can declare `context_rules` that transform the Odoo
context before calls matching their optional environment, model and method filters. Each rule has a
unique `id`, optional `environments` (subset of the plugin's scope; empty means all its environments),
optional exact `model` and `method`, `set` keys to add or override and `unset` keys to remove. At least
one of `set` or `unset` must be present (up to 20 rules, 32 keys per rule and 64 KiB of JSON per
rule and for all of them together).
Any change to `context_rules` (or its permission) turns the plugin off until you review and re-enable
it.

```json
{
  "name": "Example Context Defaults",
  "html": "<p>Sets regional context defaults.</p>",
  "permissions": ["context_rules"],
  "environments": ["Staging"],
  "context_rules": [
    {
      "id": "regional-defaults",
      "model": "res.partner",
      "method": "search_read",
      "set": { "lang": "es_ES", "tz": "Europe/Madrid" },
      "unset": ["active_id"]
    }
  ]
}
```

Rules apply in the order `global -> environment -> plugin -> explicit call`, so an explicit call
context always wins over a plugin `set` or `unset`. A key the user disabled for the environment or for
every environment is never re-injected by a plugin rule. Keys that change access or skip validation are
rejected case-insensitively in both `set` and `unset`, and skipped again at runtime: `active_test`, `uid`,
`sudo`, `superuser`, `disable_access_rules`, `install_mode`, `force_company`, `allowed_company_ids`,
`check_move_validity`, `force_delete` and similar, any key starting with `default_`, `bin_size`, `skip_`
or `bypass_`, and values carrying relational delete commands. The final transformed context is what
reaches Odoo, policy rules and Activity, which also names the context rules that applied. The Terminal
and plugin pages show it before you confirm a write.
