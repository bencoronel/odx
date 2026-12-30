<div align="center">

<img src="apps/desktop/src-tauri/icons/icon.png" alt="Odx logo" width="96" />

# Odx

**A local desktop gateway between AI agents and Odoo.**

[![Release](https://img.shields.io/github/v/release/bencoronel/odx?include_prereleases&label=release)](https://github.com/bencoronel/odx/releases)
[![Platform](https://img.shields.io/badge/platform-Linux%20x86--64-blue)](#install)
[![License](https://img.shields.io/badge/license-AGPL--3.0--or--later-green)](LICENSE)

[Features](#features) • [Install](#install) • [Connect an agent](#connect-an-agent) • [Usage](#usage) • [Tools](#mcp-tools) • [Troubleshooting](#troubleshooting) • [Not yet available](#not-yet-available)

</div>

Odx gives AI agents such as Claude Code and Codex a set of Odoo tools over MCP, while you keep the
credentials, decide what they may write, and see every call they make.

> [!WARNING]
> **Work in progress.** Odx is a personal tool I am building to make my own work with Odoo more
> comfortable, and it is shared as is. It is in early alpha (`0.1.0-alpha`) and still lacks testing:
> expect breaking changes, rough edges and bugs.

## How it works

```mermaid
flowchart LR
    agent["AI agent"] -- "MCP (stdio)" --> odx["Odx desktop app"]
    odx -- "XML-RPC / JSON-RPC / JSON-2" --> odoo["Odoo"]
    odx --- vault[("Encrypted vault: environments, credentials, activity")]
    odx --- you(["You: write modes, approvals, Terminal"])
```

The agent never receives Odoo credentials. Each request goes through Odx, which checks it against the
environment's write mode, asks you when needed, sends it to Odoo, and records it.

## Features

- **Environments:** any number of Odoo environments (URL, database, login, password or API key),
  grouped by server, with tags, filters, cloning and a connection check that explains failures (DNS,
  TLS, timeout…). Each one can add Odoo context (`lang`, `allowed_company_ids`…), HTTP headers and a
  named HTTP, HTTPS or SOCKS5 (`socks5h://`) proxy on top of the global ones.
- **Protocols:** XML-RPC, classic JSON-RPC and JSON-2 (Odoo 19+), detected automatically.
- **Encrypted vault:** opened with your password, which you can change. Locks on demand, when the
  computer sleeps and when the screen locks; locking revokes pending requests. A forgotten password can
  only be solved by resetting the vault.
- **25 MCP tools:** search, read, group, inspect fields, views and access rights, compare two
  environments, download attachments, create, update, delete and call methods.
- **Write control:** read-only, approval, temporary or permanent write modes per environment. Deletes,
  including relational deletes inside `write` or `call`, always need your approval.
- **Approvals:** see what will change before confirming, decide one by one or in batches (keyboard
  included), reject with a reason for the agent, get desktop notifications; unanswered requests expire.
- **Activity:** every call with its client, environment, arguments, outcome and timing, searchable, with
  configurable retention.
- **Terminal:** an Odoo command shell, one environment per tab, saved in the vault across restarts,
  that agents can also read and drive.
- **Settings:** global context and headers, concurrency limits, request timeout, approval validity and
  activity retention.
- **Desktop:** tray, notifications, command palette (Ctrl+K), keep above other windows, light and dark
  themes, English and Spanish, self-updating AppImage.

## Install

Odx runs on Linux x86-64 with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later).
Download a package from [Releases](https://github.com/bencoronel/odx/releases).

| Package | Updates |
| --- | --- |
| `odx-linux-x86_64.AppImage` | Built in and signed: Odx offers "Update and restart" |
| `odx-linux-amd64.deb` | Odx shows a copyable command for each new version |
| `odx-linux-x86_64.rpm` | Odx shows a copyable command for each new version |

Install the AppImage, checking the download first:

```bash
version=v0.1.0-alpha.4  # a tag from the Releases page
base=https://github.com/bencoronel/odx/releases/download/$version
curl -fL -O "$base/odx-linux-x86_64.AppImage" -O "$base/odx-linux-x86_64.AppImage.sha256"
sha256sum -c odx-linux-x86_64.AppImage.sha256
chmod +x odx-linux-x86_64.AppImage
./odx-linux-x86_64.AppImage
```

Or install the `.deb` on Debian and Ubuntu (for Fedora and RHEL, use `odx-linux-x86_64.rpm` and
`sudo dnf install`):

```bash
version=v0.1.0-alpha.4  # a tag from the Releases page
base=https://github.com/bencoronel/odx/releases/download/$version
curl -fL -O "$base/odx-linux-amd64.deb" -O "$base/odx-linux-amd64.deb.sha256"
sha256sum -c odx-linux-amd64.deb.sha256
sudo apt install ./odx-linux-amd64.deb
```

On first launch, Odx asks you to create the vault password. Then add an Odoo environment in
**Environments**.

## Connect an agent

Odx must be running and unlocked while an agent works. Open **MCP → Local** in Odx:

- **Claude Code or Codex:** click to add Odx to the agent. Odx detects whether the agent is installed
  and warns you if it was registered from another path, e.g. after moving the AppImage.
- **Any other MCP client:** copy the JSON snippet from the same page. It has this shape, with the path
  of your Odx executable:

```json
{
  "mcpServers": {
    "odx": {
      "command": "/home/you/Applications/odx-linux-x86_64.AppImage",
      "args": ["mcp-stdio"]
    }
  }
}
```

To register it by hand instead:

```bash
# Claude Code
claude mcp add --transport stdio --scope user odx -- /path/to/odx-linux-x86_64.AppImage mcp-stdio

# Codex: it starts MCP servers with a reduced environment, so pass XDG_RUNTIME_DIR through
codex mcp add odx --env XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" -- /path/to/odx-linux-x86_64.AppImage mcp-stdio
```

All local agents share one profile. On the same page, choose which environments they can reach and
whether they may only read or also request writes.

> [!IMPORTANT]
> The local profile starts with access to all environments, including write requests. Narrow it before
> connecting an agent if some environments should stay out of reach. Write modes still apply.

## Usage

### Ask your agent

Once connected, ask in plain language and the agent picks the tools. For example:

> - List the Odoo environments you can use.
> - In staging, find the 10 companies with the most open invoices and show their totals.
> - Compare the product.template records between staging and production by XML ID.
> - Set the phone of res.partner 42 in staging to +34 600 000 000.

Under the hood these are MCP tool calls. For example, `search_read` with:

```json
{
  "env": "staging",
  "model": "res.partner",
  "domain": [["is_company", "=", true], ["name", "ilike", "Acme"]],
  "fields": ["name", "email", "phone"],
  "limit": 10
}
```

### Control writes

Each environment has a write mode, set in **Environments**:

| Mode | create / write / call | unlink |
| --- | --- | --- |
| Read-only | Rejected | Rejected |
| Approval | Each one waits for you in **Approvals** | Needs approval |
| Temporary | Sent directly until the timer expires, then read-only | Needs approval |
| Permanent | Sent directly until you change the mode | Needs approval |

A request waiting for approval shows the records and values it will change. Approve or reject it in
**Approvals**, alone or in a batch; a rejection can carry a reason for the agent. Changing an
environment's mode or locking the vault revokes pending requests.

A relational delete inside `write` or `call` (an x2many command that deletes records) counts as a
delete: it needs approval and each request may contain only one.

### Rules

Rules can approve writes or block reads, writes, and deletes. A matching block always wins over an
approval rule, human confirmation, and temporary or permanent write mode. Rules can be local to an
environment or global; global rules also apply to environments added later. Exact model and field
selectors and bounded Rust regular expressions are supported. For example, `(?i)(token|password)`
matches field names containing `token` or `password`, without regard to case.

Field blocks remove explicitly selected fields from `read` and `search_read` before Odoo receives the
request. Returned rows show `[REDACTED]` and a `__odx_redacted_fields` list. If field protection
applies, structured reads use an explicit safe field list; a read that would send an implicit empty
or all-fields selection is rejected rather than letting Odoo interpret it as “all fields.”
`fields_get` omits protected definitions. Generic or opaque reads are rejected under field protection.
Block rules also reject arguments containing protected field names, including domains, which avoids
using those fields as filters. Relational paths, aliases, and custom aggregate results are not
rewritten; operations that cannot be safely analyzed are denied where the field policy is applicable.

Rules do not erase data already present in older Activity entries or external exports. They prevent
new protected reads and sanitize new row-shaped read responses before audit and return.

> [!NOTE]
> Writes typed in the Terminal, including those an agent runs with `terminal_run`, are confirmed in the
> Terminal tab itself: that confirmation stands in for the approval. Read-only and an expired temporary
> mode still reject them.

### Use the Terminal

The Terminal is an Odoo command shell with `psql`-style meta-commands. Each tab stays on one
environment: open a tab with **+** or Ctrl+T, pick the environment, and type `\?` for help:

```text
search res.partner -d [('name','ilike','Acme')] -f name,email,phone -l 5
write res.partner $_ {'lang': 'es_ES'}
count sale.order -d [('state','=','sale')]
read_group account.move partner_id -d [('move_type','=','out_invoice')] -f amount_total:sum
\d res.partner phone
```

`$_` holds the IDs of the last result, so `write` above updates the partners just found. Writes ask
for confirmation. Other commands include `whoami`, `cam` (access rights), `uhg` (user has group),
`metadata`, `ref`, `\set` (named ID lists), `\alias`, `\grep`, `\cols`, `\context`, `\x` and
`\next`/`\prev`. Ctrl+R searches history, Tab completes models and fields, tabs can be pinned and
reordered, and result tables can open in their own window. Agents can list tabs, read their output and run commands in them (`terminals`,
`terminal_read`, `terminal_run`, `show`).

### Plugins: credential flows

Plugins with the `credentials` permission can declare one or more `credential_flows` in their manifest
so Odx can sign in to an environment and renew its credential without ever exposing the captured value
to the plugin page.

Each flow lists ordered `browser` and/or `http` steps and an `apply` destination (`secret` to store the
value as the environment's password/API key across XML-RPC, JSON-RPC and JSON-2, or `header` to set a
sensitive HTTP header with a `{{value}}` template). `browser` steps open an isolated, ephemeral web
window (no shared cookies, no Tauri API or plugin bridge) and capture from a query parameter, fragment
or environment cookie when a URL matches `match_url`; `http` steps make direct HTTPS requests without
redirects to hosts declared in `hosts`, using plugin secrets (`{{secret:NAME}}`) or values captured by
earlier steps (`{{capture}}`, `{{capture:NAME}}`).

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
          "capture": { "from": "json", "pointer": "/access_token" },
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
automatically when you delete the plugin or reset the vault. Once an environment is linked to a flow in **Environments**, click **Sign in** to run it;
if Odoo later rejects the credential, Odx marks the environment as needing sign-in (and informs MCP
agents that you must sign in again in Odx) without opening windows automatically or revoking pending
approvals when you renew. To sign in across multiple environments at once, use **Sign in to all** from
the Environments list menu, the multi-select bulk panel, or the command palette (`Ctrl+K`): Odx runs
each flow sequentially, lets you cancel at any point, skips failures without stopping the rest, and
writes one Activity record summarizing the batch.

## Plugins: rule packs

A plugin with the `rules` permission can declare named `rule_packs` using the same rule format as
Odx's built-in rules (block rules for read, write or delete with exact or bounded-regex selectors, or
write auto-approval rules). Any change to `rule_packs` turns the plugin off until you review and
re-enable it.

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
immediately when the plugin is turned off, and can never relax a block rule you defined yourself.

## Plugins: health checks

A plugin can declare per-environment `health_checks`: either declarative `search_count` / `read_group`
queries on its declared `models` (requiring `odoo:read`, with `warn_above` and `error_above` thresholds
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
for their configured interval. Failing checks surface in `HealthChip` / `HealthDot`, the connection
problems filter, the status bar (when the plugin includes the `status` placement) and the MCP `envs`
tool, without marking the environment itself unreachable. Changing `health_checks` turns the plugin
off until reviewed.

## Plugins: environment facts

A plugin can declare computed per-environment metadata in `environment_facts`: declarative reads
with a per-fact `ttl_secs` (60–604800, default 3600) or `bridge` facts reported from its sandboxed
code via `odx.reportFact({ environment, key, value })`. Each fact has a unique `key` (up to 40
letters, digits, `_` or `-`), a `label`, and a `kind`: `server_version` (Odoo `common.version`, no
`odoo:read` needed), `exists` or `count` (`search_count` on a declared model), `field`
(`search_read(limit=1)` returning the formatted scalar or many2one display value), or `bridge`.
Declarative model reads require `odoo:read` and the model in `models`; domains cannot follow
relations and values are capped at 200 characters.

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

Declarative facts run through the same policy rules, field redactions and Activity log as any other
Odoo read and are cached until their TTL expires (or until the environment or plugin changes).
Environment detail shows a **Metadata** panel with key/label/value rows, a plugin badge and a
Refresh button, and the environment list can filter and search by facts. MCP `envs` and `whoami`
include cached facts namespaced by plugin slug (`{ "example-environment-info": { "version":
"17.0" } }`). Changing `environment_facts` turns the plugin off until reviewed.

## Plugins: Terminal table views

A plugin can replace the default Terminal table for one or more models with its own view. Declare
`"table_view"` in `placements` and list up to 10 unique models with labels in `table_views`
(`model` plus a 1 to 80 character `label`). A `table_view` plugin is never declarative-only: it
needs non-empty `html`, and it runs in the same artifact sandbox and bridge permissions as any
plugin. When a Terminal result has one of those models and runs on an environment in the plugin's
scope, its table footer shows a **View with label** toggle; the normal table stays the default view
until toggled, and a **Table view** button switches back to it (unmounting the plugin view).
Plugins placed only as `table_view` do not get a sidebar page.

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
its bridge (`odx.query`, `odx.read`, `odx.fields`) can load related records through the same policy
rules and redactions as every other read. Changing `table_views` or the `table_view` placement turns
the plugin off until reviewed.

```json
{
  "name": "Example Partner Table",
  "html": "<style>#root{padding:8px}</style><div id=\"root\"></div><script>window.odx.onData(({ context }) => { if (context && context.surface === \"table_view\") { document.getElementById(\"root\").textContent = context.rows.map((row) => row.join(\" · \")).join(\" | \"); } });</script>",
  "placements": ["table_view"],
  "table_views": [{ "model": "res.partner", "label": "Contact cards" }]
}
```

A plugin that also needs related records declares `"permissions": ["odoo:read"]` and
`"models": ["res.partner"]` alongside the same placement and `table_views`.

## Plugins: external links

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
enabled plugin in scope (deterministically by plugin id and key); a missing fact hides the link
instead of rendering a broken placeholder. Substituted values are URL-encoded except `{env.url}`
and `{env.host}`. Links with a `model` may also use `{model}` and `{id}`; they appear under Terminal
tables of that model (opening for the selected or first row), while environment links appear in the
environment's **External links** panel and in Ctrl+K as `<label> · <environment>`. Secrets
(`{{secret:...}}`, `{secret...}`), unknown placeholders, plain `http://` to non-loopback hosts and
non-web schemes are rejected. The final URL is validated and opened in the browser through
`openExternal`; changing `links` turns the plugin off until reviewed.

## Plugins: environment sources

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
      "label": "Company instances",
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
unchanged and missing) and applies only what you select. Sources can never supply secrets or sensitive
headers, and newly imported environments always start read-only with provenance recorded for future
syncs.

## Plugins: agent context (MCP resources & prompts)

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

## Plugins: context rules

A plugin with the `context_rules` permission can declare `context_rules` that transform the Odoo
context before calls matching their optional environment, model and method filters. Each rule has a
unique `id`, optional `environments` (subset of the plugin's scope; empty means all its environments),
optional exact `model` and `method`, `set` keys to add or override and `unset` keys to remove. At least
one of `set` or `unset` must be present (up to 20 rules, 32 keys per rule and 64 KiB of JSON per rule).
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
context always wins over a plugin `set` or `unset`. A key the user explicitly disabled on an
environment is never re-injected by a plugin rule. Security- and access-altering keys such as
`active_test`, `uid`, `sudo`, `superuser`, `disable_access_rules`, `install_mode`, `force_company` and
`allowed_company_ids` are rejected case-insensitively in both `set` and `unset`, and skipped again at
runtime. The final transformed context is what reaches Odoo, policy rules and Activity.

## MCP tools

| Group | Tools |
| --- | --- |
| Environments | `envs`, `whoami` |
| Read | `search_read`, `read`, `search`, `search_count`, `name_search`, `read_group`, `ref`, `wait` |
| Inspect | `fields`, `models`, `view`, `access`, `history`, `compare` |
| Files | `download` (binary fields such as attachments, saved to a local file) |
| Write | `create`, `write`, `unlink`, `call` |
| Terminal | `terminals`, `terminal_read`, `terminal_run`, `show` |

Tools that call Odoo take `env`, an environment name from `envs` (`compare` takes `env_a` and
`env_b`), and accept an optional Odoo `context`. `search_read`, `read`, `read_group`, `history`,
`view`, `compare` and `call` can save large results to a local file with `to_file` instead of
returning them inline.

## Troubleshooting

| Message or symptom | Fix |
| --- | --- |
| `Odx unavailable: … Odx is locked; unlock it in the app` | Unlock Odx, then reconnect the MCP server in the agent (for example `/mcp` in Claude Code). |
| The agent reports the Odx server disconnected (its log shows `Odx closed the connection; check whether the app locked or exited`) | Odx locked or quit during the session. Unlock or start it and reconnect the MCP server. |
| The agent cannot reach Odx at all | Start Odx. For Codex and other clients with a reduced environment, pass `XDG_RUNTIME_DIR` as shown in [Connect an agent](#connect-an-agent). |
| `update the MCP connector together with the app` | The agent starts a different Odx version than the open app, e.g. an old copy. Restart Odx after updating, or re-add the agent in **MCP → Local**. |
| "Runs Odx from another path" | The AppImage moved or was renamed. Click to update the registration. |
| A write never reaches Odoo | Check the environment's write mode and **Approvals**. |
| JSON-2 rejects positional arguments | With JSON-2, leave `args` empty and pass named `kwargs`, with records in `kwargs.ids`. |

> [!TIP]
> **Activity** shows every call with its arguments, outcome and timing. It is the fastest way to see
> what an agent actually did.

## Not yet available

- **Server mode:** Odx as a server for remote clients over MCP and an HTTP API, with the same
  permissions, approvals and audit. The HTTP API exists in the core but the app does not start it yet.
- **Per-agent profiles:** today all local agents share one profile.
- **Odoo reports:** generating and downloading PDF reports such as invoices or delivery slips.
- **Stable release:** Odx is still alpha.

More will be added as real needs come up.
