<div align="center">

<img src="apps/desktop/src-tauri/icons/icon.png" alt="Odx logo" width="112" />

# Odx

**Let AI agents work in Odoo without giving them your passwords or the last word.**

**English** • [Español](README.es.md)

[![Release](https://img.shields.io/github/v/release/bencoronel/odx?include_prereleases&label=release)](https://github.com/bencoronel/odx/releases)
[![Platform](https://img.shields.io/badge/platform-Linux%20x86--64-blue)](#install)
[![License](https://img.shields.io/badge/license-AGPL--3.0--or--later-green)](LICENSE)

[Install](#install) • [Connect an agent](#connect-an-agent) • [What you can do](#what-you-can-do) • [Tools](#mcp-tools) • [Guide](docs/guide.md) • [Plugins](docs/plugins.md) • [Roadmap](#roadmap)

<img src="docs/images/approvals.png" alt="Approvals page: an agent asks to change a customer in production, with the current and new value of each field" width="900" />

</div>

Odx is a desktop app that sits between AI agents, such as Claude Code and Codex, and your Odoo
environments. Agents get a set of Odoo tools over MCP. You keep the credentials, decide what they may
write, and see every call they make.

```mermaid
flowchart LR
    agent["AI agent"] -- "MCP (stdio)" --> odx["Odx desktop app"]
    odx -- "XML-RPC / JSON-RPC / JSON-2" --> odoo["Odoo"]
    odx --- vault[("Encrypted vault")]
    odx --- you(["You: write modes, approvals"])
```

> [!NOTE]
> Odx is a personal tool I am building to make my own work with Odoo more comfortable, and it is shared as
> is. It is still young: a new version may bring breaking changes.

## Install

Odx runs on Linux x86-64 with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later).
Download a package and its `.sha256` file from [Releases](https://github.com/bencoronel/odx/releases),
then run the commands for yours in the download folder.

AppImage, which updates itself:

```bash
sha256sum -c odx-linux-x86_64.AppImage.sha256
chmod +x odx-linux-x86_64.AppImage
./odx-linux-x86_64.AppImage
```

Debian and Ubuntu:

```bash
sha256sum -c odx-linux-amd64.deb.sha256
sudo apt install ./odx-linux-amd64.deb
```

Fedora and RHEL:

```bash
sha256sum -c odx-linux-x86_64.rpm.sha256
sudo dnf install ./odx-linux-x86_64.rpm
```

With the `.deb` and `.rpm`, Odx tells you about each new version and shows the command to install it.

On first launch, create the vault password. Then add an Odoo environment in **Environments**.

## Connect an agent

Odx must be running and unlocked while an agent works; if it locks or restarts, the agent's connection
resumes by itself afterwards. Open **MCP** in Odx:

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

Then ask in plain language, and the agent picks the tools:

> - List the Odoo environments you can use.
> - In staging, find the 10 companies with the most open invoices and show their totals.
> - Compare the product.template records between staging and production by XML ID.
> - Set the phone of res.partner 42 in staging to +34 600 000 000.

## What you can do

### Decide what agents may write

Each environment has a write mode, and notes that agents read before working in it ("ask before touching
invoices").

| Mode | Create, write, call | Delete |
| --- | --- | --- |
| Read-only | Rejected | Rejected |
| Approval | Each one waits for you | Needs approval |
| Temporary | Sent directly until the timer expires, then read-only | Needs approval |
| Permanent | Sent directly until you change the mode | Needs approval |

<img src="docs/images/environments.png" alt="Environments page: production, staging and development environments with their write mode and notes for agents" width="900" />

A waiting request shows the records and the values it will change. Approve it, correct its values first,
or reject it with a reason the agent can read. You get a desktop notification, and the white dot of the
tray icon turns red while something waits for you.

[Rules](docs/guide.md#rules) go further: approve known writes automatically, or block models and fields,
even for reading.

### See everything they did

**Activity** records every call with its client, environment, arguments, outcome and timing. You can undo a
`write` from its entry, after seeing what will change back.

<img src="docs/images/activity.png" alt="Activity page: a list of calls with their outcome, and the arguments of the selected one" width="900" />

### Work side by side in the Terminal

An Odoo command shell with one environment per tab. You and your agents share it: they can read a tab and
run commands in it, and writes ask for your confirmation there. See the
[commands](docs/guide.md#use-the-terminal).

<img src="docs/images/terminal.png" alt="Terminal page: a customer search, a count and a grouped total run by an agent" width="900" />

### Build dashboards

Ask your agent for a dashboard, or build it yourself: figures, charts, tables and pivots read live from one
or several environments, with filters and scheduled alerts.

<img src="docs/images/dashboard.png" alt="Dashboard with sales figures, sales by month, sales by salesperson and the largest orders" width="900" />

### And also

- **Encrypted vault:** opened with your password. It locks when the computer sleeps or the screen locks, and
  keeps the last seven daily backups.
- **Plugins:** pages, tools, sign-in flows, rule packs and health checks that your agent can write for you.
  They stay off until you review them. See the [plugin reference](docs/plugins.md).
- **Themes:** light, dark, or one made by your agent.
- **Any connection:** XML-RPC, JSON-RPC and JSON-2 (Odoo 19+), with your own headers, context and proxy.
- **English and Spanish**, with a command palette on Ctrl+K.

## MCP tools

| Group | Tools |
| --- | --- |
| Environments | `envs`, `whoami` |
| Read | `search_read`, `read`, `search_count`, `name_search`, `read_group`, `ref`, `wait` |
| Inspect | `fields`, `models`, `view`, `access`, `history`, `compare`, `onchange` |
| Files | `download` (binary fields such as attachments, saved to a local file), `upload` (a local file as an attachment or into a binary field), `export_csv` |
| Write | `create`, `write`, `unlink`, `call`, `batch_write`, `copy_changes`, `approval_status` |
| Terminal | `terminals`, `terminal_run` |
| Show to the user | `show`, `show_table`, `open_record` |
| Dashboards | `dashboards`, `dashboard_run`, `dashboard_save`, `dashboard_patch_widget`, `dashboard_delete` |
| Saved views | `views`, `view_run`, `view_save` |
| Plugins | `plugins`, `plugin_run`, `plugin_logs`, `plugin_events`, `plugin_save`, `plugin_restore`, `plugin_delete` |
| Themes | `themes`, `theme_apply`, `theme_save`, `theme_delete` |
| Authoring help | `guide` (formats for plugins, dashboards and themes) |

**51 MCP tools:** those that call Odoo take `env`, an environment name from `envs` (`compare` takes
`env_a` and `env_b`, `copy_changes` takes `env_from` and `env_to`), and accept an optional Odoo
`context`. `search_read`, `read`, `read_group`, `history`, `view`, `compare` and `call` can save large
results to a local file with `to_file` instead of returning them inline.

## Help

- **Something does not work:** see [Troubleshooting](docs/guide.md#troubleshooting). **Activity** is the
  fastest way to see what an agent actually did.
- **Found a bug:** open an [issue](https://github.com/bencoronel/odx/issues) and attach the file from
  **Settings → General → Export log**. It has no credentials or Odoo data.

## Roadmap

Odx runs on one computer, for one person, today. The plan is to let a team share it. None of this is
available yet, and there are no dates:

- **Server mode:** run Odx on a server, so agents and people connect to it remotely over MCP instead of each
  one keeping their own copy and credentials.
- **Users and permissions:** each user with their own access: which environments they reach, what they may
  read or write, and who approves. Every call is recorded under their name.
- **API gateway:** an HTTP API with tokens, so scripts and other programs reach Odoo through Odx with the
  same permissions, rules, approvals and activity log. A first version, for the same computer only, exists in
  the code, but the app does not start it.
- **Per-agent profiles:** different access for each agent. Today all local agents share one profile.
- **Odoo reports:** generate and download PDF reports such as invoices or delivery slips.

Ideas are welcome in the [issues](https://github.com/bencoronel/odx/issues).
