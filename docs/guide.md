# Odx guide

The details behind the [README](../README.md): what each part does, its limits and how to fix common
problems.

- [Environments and vault](#environments-and-vault)
- [Control writes](#control-writes)
- [Rules](#rules)
- [Uploads](#uploads)
- [Use the Terminal](#use-the-terminal)
- [Troubleshooting](#troubleshooting)

## Environments and vault

- **Environments:** any number of Odoo environments (URL, database, login, password or API key),
  grouped by server, with tags, filters, cloning and a connection check that explains failures (DNS,
  TLS, timeout…). Each one can add Odoo context (`lang`, `allowed_company_ids`…), HTTP headers and a
  named HTTP, HTTPS or SOCKS5 (`socks5h://`) proxy on top of the global ones.
- **Protocols:** XML-RPC, classic JSON-RPC and JSON-2 (Odoo 19+), detected automatically.
- **Encrypted vault:** opened with your password, which you can change. Locks on demand, when the
  computer sleeps and when the screen locks; locking revokes pending requests. A forgotten password can
  only be solved by resetting the vault. An encrypted copy is saved every day, the last seven are kept, and any
  of them can be restored from the lock screen. One more is saved before a new version changes the vault's format.
- **Notes per environment:** what an agent should know before using it ("ask before touching invoices");
  agents read them with the environment list.
- **Settings:** global context and headers, concurrency limits, request timeout, approval validity and
  activity retention.

## Control writes

Each environment has a [write mode](../README.md#decide-what-agents-may-write), set in **Environments**.

A request waiting for approval shows the records and values it will change. Approve or reject it in
**Approvals**, alone or in a batch; a rejection can carry a reason for the agent, and an unanswered
request expires. Changing an environment's mode or locking the vault revokes pending requests.

A relational delete inside `write` or `call` (an x2many command that deletes records) counts as a
delete: it needs approval and each request may contain only one.

`copy_changes` makes chosen records of one environment match another. Each record that differs is a
request you approve or reject, whatever the write mode or rules. It matches records by XML ID or a key
field and never creates or deletes them.

## Rules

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

## Uploads

Agents can send Odoo local files with `upload` only from the folders you add in **Settings › Security ›
Files agents can upload**; there are none at first. Subfolders count, hidden files do not. An upload is a write
like any other: the request shows the file's path and size, and Odx sends it only if it has not changed since.

## Use the Terminal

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

## Troubleshooting

| Message or symptom | Fix |
| --- | --- |
| `Odx unavailable: …` | Start or unlock Odx and ask the agent to repeat the request. The connection resumes by itself and requests wait 30 seconds for it; no need to reconnect the MCP server. |
| The agent sees no Odx tools | It was opened before Odx was running and unlocked. They appear when Odx is ready; if the agent does not refresh its tools, reconnect the MCP server (for example `/mcp` in Claude Code). |
| `the user closed the connection from Odx` | The connection was closed in **MCP**. Reconnect the MCP server in the agent. |
| The agent cannot reach Odx at all | Start Odx. For Codex and other clients with a reduced environment, pass `XDG_RUNTIME_DIR` as shown in [Connect an agent](../README.md#connect-an-agent). |
| `update the MCP connector together with the app` | The agent starts a different Odx version than the open app, e.g. an old copy. Restart Odx after updating, or re-add the agent in **MCP**. |
| "Runs Odx from another path" | The AppImage moved or was renamed. Click to update the registration. |
| A write never reaches Odoo | Check the environment's write mode and **Approvals**. |
| JSON-2 rejects positional arguments | With JSON-2, leave `args` empty and pass named `kwargs`, with records in `kwargs.ids`. |

> [!TIP]
> **Activity** shows every call with its arguments, outcome and timing. It is the fastest way to see
> what an agent actually did.

If Odx itself fails, **Settings → General → Export log** saves its errors to a file you can attach to an
issue. It has no credentials or Odoo data.
