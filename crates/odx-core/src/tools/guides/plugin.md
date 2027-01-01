# plugin_save

Formats the schema of this tool leaves out. Its other arguments are documented there.

## Overview

Create or update an Odx plugin. A plugin with a page, tools, actions or bridge-driven contributions is a full page in the Odx sidebar written as one self-contained HTML document (inline style and script) that runs in the artifact sandbox, without network. A declarative-only plugin (no placements, tools, actions or bridge-driven health checks or environment sources) needs no page or html: it only declares credential_flows, rule_packs, declarative health_checks, declarative environment_sources or static MCP resources/prompts that Odx runs itself, and its placements stay empty. Its bridge window.odx can query and read fields (odoo:read, its models only), write one call or a batch of up to 100 (odoo:write; the user confirms each write or batch, write modes and rules apply) and keep a JSON value (storage), emit the events it declares (odx.emit), plus copy, saveFile, notify, badge, openRecord, openUrl and openTerminal. It can also add a panel to approvals, an item to the status bar (running hidden), buttons under tables of its models, Terminal table views (table_views with the table_view placement: a toggle that replaces the default table with its html, receiving the already-redacted rows, columns and ids in odx.context), Ctrl+K commands, and tools that are Terminal commands and plugin_run tools for agents. With mcp_context it can declare static MCP resources and prompt templates (resources/prompts) that agents list and read without running plugin code. Read plugin_logs to see its errors and console output; plugin_restore puts back an earlier version. environments limits the environments it may use. Saved turned off: the user reviews its permissions and turns it on; any later change to what it runs or may reach turns it off again, and is refused while the user has one of its rule packs on. A plugin with odoo:write needs the odoo:write-request capability. Makes no Odoo calls.

## html

One self-contained HTML document or fragment, up to 1500000 bytes: inline <style> and <script>, no network, no external files. Required unless the plugin is declarative-only (no placements, tools, actions or bridge-driven health checks/environment sources), in which case it may be omitted or empty.
It fills the page; unstyled buttons (class primary, danger or ghost), inputs, selects, textareas, checkboxes, radios, links and tables already look like Odx, and any CSS of the page wins over that;
CSS variables --bg, --surface, --surface-2, --hover, --border, --text, --text-2, --text-3, --accent, --accent-fg, --accent-soft, --ok, --warn, --danger, --info, --chart-1..8, --font-sans, --font-mono, --radius-sm/md/lg and --widget-* follow the theme (body is transparent).
Bridge window.odx: onData(cb) gives {environments: [{id, name}], context} (context: what opened it, else null: {environment: {id, name}} from an environment's button or tab, {action, environment, model, ids} from a table action, {action} from a Ctrl+K command, {surface: "table_view", environment, model, rows, columns, ids} from a Terminal table view (rows already redacted); also window.odx.context);
query({environment, model, kind: "search_read"|"read_group"|"search_count", domain, fields, groupby, order, limit, offset}) resolves the rows (search_read: {rows, total_count});
write({environment, model, method, args, kwargs}) resolves the result once the user confirms;
fetch({url, method?, headers?, body?}) (net only; https to its hosts, no redirects; header values may hold {{secret:NAME}}, which Odx fills with a secret the user stored for the plugin) resolves {status, ok, content_type, body (text, up to 4 MB), truncated};
writeBatch([calls as in write]) runs 1 to 100 writes after one confirmation, in order, stopping at the first failure (the error says how many were applied), and resolves their results;
fields({environment, model}) (odoo:read, its models) resolves [{name, label, type, relation?, stored, required?, selection?: [[value, label]]}];
storage.get() and storage.set(value);
copy(text);
saveFile(name, text) saves a .csv, .json, .html, .txt or .md file to the user's Downloads folder and resolves its path;
notify(message) shows a desktop notification titled with the plugin's name that opens its page (one every 10 s);
badge(count) shows a count on its sidebar entry (null or 0 clears it);
openRecord(model, id, environment);
openUrl(url);
openTerminal(environment, command);
onTheme(cb);
call({environment, model, method, args?, kwargs?}) (odoo:read, its models) calls a read method (read, search, search_read, search_count, read_group, name_search, fields_get, get_views, get_external_id, check_access_rights) and resolves its result, e.g. read([id], ['datas']) of an ir.attachment for a file's base64;
saveFile(name, base64, {base64: true}) saves bytes (.pdf, .png, .jpg, .xlsx, .docx, .zip, .xml and the text types);
on(event, cb) is told of app changes: 'approvals' gives [{id, environment: {id, name}, model, method}] of pending approvals of its models in its environments (or {count} without models), 'environments' gives [{id, name, stage, write_mode}] in its scope, each when it changes and once at start;
onTool(cb) answers its tools;
status(text, tone?) shows an item in the status bar (tone ok, warn, danger, info or neutral; null clears it) that opens its page.
environment is an environment id or name.
Uncaught errors show on the page; they, console output and refused calls are kept for plugin_logs.

## permissions

odoo:read: query its models;
odoo:write: ask for writes on its models (the user confirms each);
storage: keep up to 256 KiB of JSON;
net: call its hosts over HTTPS (odx.fetch);
credentials, rules, environment_sources, mcp_context, context_rules: needed to declare credential_flows, rule_packs, environment_sources, resources/prompts and context_rules.
The user reviews them before turning the plugin on, and changing these or any list below (except actions) turns it off again.
odoo:read with net gets a strong warning, so ask for net only when needed.

## placements

Where it shows (default ["page"] unless the plugin is declarative-only, which keeps placements empty):
approval: a panel in the detail of each pending approval of one of its models (every model when it lists none), with odx.context = {approval: {id, model, method, ids (or null), args, kwargs, client}, environment: {id, name}}, e.g. to check a write's impact before approving;
status: runs hidden while Odx is unlocked, with odx.context = {background: true}, to keep an item in the status bar (odx.status) and its badge current, e.g. by polling an API;
page: its own page in the sidebar and Ctrl+K;
environment: a button on each environment's detail that opens its page with odx.context.environment = {id, name};
environment_tab: a tab of its own on each environment's detail, with the same context;
widget: Artifact dashboard widgets can name it with spec.plugin and run its html instead of their own (the widget's datasets, allowed_models and onData({datasets, environments}) apply there, not the plugin's permissions);
table_view: a toggle under Terminal tables of the models in table_views, rendering its html in place of the default table with odx.context = {surface: "table_view", environment (id), model, rows, columns, ids} (rows already redacted); needs odoo:read, table_views and html.

## actions

Entry points. With model: a button under tables of that model (Terminal tables, dashboard table widgets and table windows); it opens the plugin page with odx.context = {action: id, environment: {id, name}, model, ids} (the selected rows' ids, or all shown). Without model: a Ctrl+K command opening the page with odx.context = {action: id}.

## credential_flows.steps

Run in order; the last capture is applied. Browser: {kind: "browser", url: "{env.url}/login", match_url: "https://app.example.com/cb*", capture: {from: "query"|"fragment"|"cookie", name: "code"}, save_as: "code"} (also finish_url, cancel_navigation, expires_in_param). HTTP, to its hosts: {kind: "http", method: "POST", url: "https://api.example.com/token", headers: {}, body: "code={{capture:code}}&key={{secret:NAME}}", capture: {from: "json", pointer: "/session_token"}} (or {from: "header", name}; also save_as, expires_in_pointer).

## tools

What the plugin does without its page, run hidden: each is a Terminal command (typing 'name rest of line' gives input {args: 'rest of line', environment: {id, name}} and prints the answer: text, a list of objects as a table, or JSON) and, through plugin_run, a tool for MCP agents (input as the agent sends it). The html answers with window.odx.onTool(function (name, input) { return value or a Promise }).

## rule_packs.rules

{action: "block", name: "Hide salaries", model_selector: {kind: "exact", value: "hr.contract"}, operations: ["read"], method: "all", kind: "fields", field_selectors: [{kind: "regex", pattern: "wage"}]}; approve: {action: "approve", model: "res.partner", method: "write", kind: "fields", fields: ["phone"], context: {}, max_records: 10}. kind: method, fields or values; an approve rule needs the call's exact context.

## health_checks

search_count or read_group (sum of field) on its models, with warn_above and/or error_above; or bridge: the page calls odx.reportHealthCheck({environment, check_id, status: "ok"|"warn"|"error", label?, detail?}).

## environment_sources

Lists of environments the user reviews and imports (no secrets; read-only when created): HTTP from its hosts, or bridge: the visible page calls odx.submitEnvironmentSource(source_id, [{external_key, name, url, database, login, project?, stage?, tags?, headers?, credential_flow_id?}]).
