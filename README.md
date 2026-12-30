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
  only be solved by resetting the vault. An encrypted copy is saved every day, the last seven are kept, and any
  of them can be restored from the lock screen.
- **53 MCP tools:** search, read, group, inspect fields, views and access rights, compare two
  environments and copy chosen changes from one to the other, download and upload files, create, update,
  delete and call methods, and build dashboards, saved views, plugins and themes.
- **Notes per environment:** what an agent should know before using it ("ask before touching invoices");
  agents read them with the environment list.
- **Write control:** read-only, approval, temporary or permanent write modes per environment. Deletes,
  including relational deletes inside `write` or `call`, always need your approval.
- **Approvals:** see what will change before confirming, decide one by one or in batches (keyboard
  included), correct simple values first (the agent is told what was sent), reject with a reason for the agent, get desktop notifications; unanswered requests expire.
- **Activity:** every call with its client, environment, arguments, outcome and timing, searchable, with
  configurable retention. A `write` can be undone from its entry: Odx keeps the values it replaced and shows
  what will change back first.
- **Terminal:** an Odoo command shell, one environment per tab, saved in the vault across restarts,
  that agents can also read and drive.
- **Settings:** global context and headers, concurrency limits, request timeout, approval validity and
  activity retention.
- **Desktop:** tray, notifications, command palette (Ctrl+K), scale with Ctrl +/- (Ctrl+0 resets), keep above other windows, light and dark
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
version=v0.1.0-alpha.11  # a tag from the Releases page
base=https://github.com/bencoronel/odx/releases/download/$version
curl -fL -O "$base/odx-linux-x86_64.AppImage" -O "$base/odx-linux-x86_64.AppImage.sha256"
sha256sum -c odx-linux-x86_64.AppImage.sha256
chmod +x odx-linux-x86_64.AppImage
./odx-linux-x86_64.AppImage
```

Or install the `.deb` on Debian and Ubuntu (for Fedora and RHEL, use `odx-linux-x86_64.rpm` and
`sudo dnf install`):

```bash
version=v0.1.0-alpha.11  # a tag from the Releases page
base=https://github.com/bencoronel/odx/releases/download/$version
curl -fL -O "$base/odx-linux-amd64.deb" -O "$base/odx-linux-amd64.deb.sha256"
sha256sum -c odx-linux-amd64.deb.sha256
sudo apt install ./odx-linux-amd64.deb
```

On first launch, Odx asks you to create the vault password. Then add an Odoo environment in
**Environments**.

## Connect an agent

Odx must be running and unlocked while an agent works; if it locks or restarts, the agent's connection
resumes by itself afterwards. Open **MCP → Local** in Odx:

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

`copy_changes` makes chosen records of one environment match another. Each record that differs is a
request you approve or reject, whatever the write mode or rules. It matches records by XML ID or a key
field and never creates or deletes them.

### Uploads

Agents can send Odoo local files with `upload` only from the folders you add in **Settings › Security ›
Files agents can upload**; there are none at first. Subfolders count, hidden files do not. An upload is a write
like any other: the request shows the file's path and size, and Odx sends it only if it has not changed since.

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

A read block on a model also stops `call` with methods Odx does not know as reads, since they may return
its data. Any read block in the environment stops the known relational readers (`web_search_read`,
`export_data`…); use `search_read` or `read` instead. `history` follows the rules of the record's model.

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

### Plugins

Plugins add pages, tools and declarative features: sign-in flows, rule packs, health checks,
environment metadata, links, environment sources, agent context and context rules. A page can also
emit events that your agents wait for or that start a program you choose. Your agent can write one
with `plugin_save`, or you can import it in **Settings → Plugins**. A new plugin stays off until you
review what it can do and turn it on, and it turns off again when that changes.

See the [plugin reference](docs/plugins.md) for every feature with an example.

## MCP tools

| Group | Tools |
| --- | --- |
| Environments | `envs`, `whoami` |
| Read | `search_read`, `read`, `search`, `search_count`, `name_search`, `read_group`, `ref`, `wait` |
| Inspect | `fields`, `models`, `view`, `access`, `history`, `compare`, `onchange` |
| Files | `download` (binary fields such as attachments, saved to a local file), `upload` (a local file as an attachment or into a binary field), `export_csv` |
| Write | `create`, `write`, `unlink`, `call`, `batch_write`, `copy_changes`, `approval_status` |
| Terminal | `terminals`, `terminal_read`, `terminal_run` |
| Show to the user | `show`, `show_table`, `open_record` |
| Dashboards | `dashboards`, `dashboard_get`, `dashboard_run`, `dashboard_save`, `dashboard_patch_widget`, `dashboard_delete` |
| Saved views | `views`, `view_run`, `view_save` |
| Plugins | `plugins`, `plugin_run`, `plugin_logs`, `plugin_events`, `plugin_save`, `plugin_restore`, `plugin_delete` |
| Themes | `themes`, `theme_apply`, `theme_save`, `theme_delete` |

Tools that call Odoo take `env`, an environment name from `envs` (`compare` takes `env_a` and
`env_b`, `copy_changes` takes `env_from` and `env_to`), and accept an optional Odoo `context`. `search_read`, `read`, `read_group`, `history`,
`view`, `compare` and `call` can save large results to a local file with `to_file` instead of
returning them inline.

## Troubleshooting

| Message or symptom | Fix |
| --- | --- |
| `Odx unavailable: …` | Start or unlock Odx and ask the agent to repeat the request. The connection resumes by itself and requests wait 30 seconds for it; no need to reconnect the MCP server. |
| The agent sees no Odx tools | It was opened before Odx was running and unlocked. They appear when Odx is ready; if the agent does not refresh its tools, reconnect the MCP server (for example `/mcp` in Claude Code). |
| `the user closed the connection from Odx` | The connection was closed in **MCP → Local**. Reconnect the MCP server in the agent. |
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
