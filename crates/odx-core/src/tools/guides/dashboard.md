# dashboard_save

Formats the schema of this tool leaves out. Its other arguments are documented there.

## widgets

Ordered list of DashboardWidget objects: {id, title, description?, col_span (1..12), col_start? (1..12, keeping col_start + col_span <= 13), row_start? (1..500, explicit 2D grid row), height? (120..1600 px; omit for auto-fit), hide_header? (true hides the card's title bar outside edit mode), refresh_minutes? (0..60: omit to inherit dashboard auto-refresh, 0 to disable, 1..60 for per-widget interval in minutes), css? (the card's own CSS, up to 256 KB, with the rules of widget_css in guide("theme") but scoped to this card only; it wins over the theme's), environment_ids: [environment names or ids from envs], page? (a pages id), action?, spec}.
action is what clicking a row, bar or pivot row does: {kind:'set_param', param, field? (table row field; a many2one gives its id), page?} | {kind:'open_page', page} | {kind:'open_record'}.
A dashboard has no environment of its own: each widget reads the environments it lists, and with several it compares them (kpi shows one value per environment, table rows carry _environment, chart draws one series per environment, or one bar per environment when groupby is empty).
spec.kind: kpi {model, domain, aggregate: {kind:'count'}|{kind:'sum'|'avg', field}, format: number|currency|percent, suffix?, warn_above?, err_above?, compare_param? (a month or date_range param: also shows the change against the period before: the month before, or a range's same number of whole months or days before it), lower_is_better? (a drop is good: deltas colour the other way), target? (a number, or an expression over value, previous and count such as 'previous * 1.1'; the run returns target and progress = value/target), sparkline? {field (a date field), granularity?: day|week|month|quarter|year (default day)}: the run returns the last 30 groups oldest first};
table {model, domain, fields, order?, limit<=500, totals? (true adds a totals row: the sum of each stored integer/float/monetary field over every matching record, not just the page; runs also return column labels and types), columns?: [{name, label?, expr, format?: text|number|percent|currency|progress, tone? (expression giving 'ok'|'warn'|'danger')}] computed per row with a safe expression language: fields by name (field.id for a many2one id), + - * / % == != < <= > >= && || !, if(c,a,b), round(x,n?), pct(a,b), min, max, abs, coalesce, concat, days_since(date), days_until(date), today(), len};
chart {chart_type: bar|horizontal_bar|stacked_bar|line|area|stacked_area|donut|funnel, series_groupby? (second groupby: one series per value, stacked with stacked_bar and stacked_area), model, domain, groupby ('field', 'date_field:month', or '' for one bar per environment), measure (as aggregate), limit<=100, order?};
markdown {content, section? (true: a frameless full-width section header)} (reads no environment);
pivot {model, domain, rows (groupby), columns? (groupby; with several environments and no columns, the environments are the columns), measure (as aggregate), limit<=100 rows};
text {template, datasets (as artifact datasets)}: rendered text with a copy button, e.g. a status update; template syntax {{dataset}} (a count), {{#each dataset}}{{name}} {{user_id}}{{/each}}, {{#if dataset}}…{{else}}…{{/if}}, {{param:id}}, {{= expression}};
artifact {html, height (120..1200, initial; the frame then fits its content), datasets: [{name, kind: search_read|read_group|search_count, model, domain, fields, groupby, order?, limit<=500, environment? (one of the widget's environment_ids; the first by default)}], allowed_models?: [model names odx.query may read besides the datasets' models], plugin? (id of a turned-on plugin placed in widgets, from plugins: its html runs instead of html, which may then be empty, so many dashboards share one copy)}.
Domains accept date placeholders such as {{today}} and {{days_ago:N}}.
Artifact contract: html is body markup with inline <style>/<script> (max 512 KB) run in a sandboxed iframe whose CSP is default-src 'none': no network, no external scripts, fonts or CDNs, images only as data: URIs; draw charts with inline SVG or canvas.
Bridge: window.odx.onData(cb) calls cb({datasets, environments}) now and on every refresh (environments: [{id, name}] of the widget, also in window.odx.environments), where datasets[name] is {rows, total_count} for search_read, the group rows for read_group and a number for search_count;
window.odx.query({kind, model, domain, fields?, groupby?, order?, limit<=500, offset?, environment? (name or id of one of the widget's environments; the first by default)}) returns a Promise of the same shape, read-only, for chained or paged reads (allowed models only, at most 8 at once);
window.odx.copy(text) copies to the clipboard;
window.odx.openUrl(url) and plain <a href='https://...'> links open the system browser;
window.odx.openRecord(model, id) opens a record in Odoo;
window.odx.openModal({title?, html, width?: 'sm'|'md'|'lg'|'xl'|'full'|number (320..1400 px, default 'md'), height?: 'auto'|'full'|number (180..1200 px, default 'auto' fits content up to 85dvh)}) opens a sandboxed modal dialog above the dashboard with the same theme, datasets and bridge (window.odx.closeModal() closes it, and window.odx.postToParent(data) sends data back to the opener's window.odx.onModalMessage(cb));
window.odx.storage.get() / window.odx.storage.set(value) persist per-widget UI preferences (up to 64 KB);
window.odx.saveFile(name, content) exports a text/CSV/JSON/HTML file to Downloads;
window.odx.openTerminal(environment, command) opens a command in Odx Terminal for one of the widget's environments;
window.odx.setParam(id, value, label?) updates a dashboard filter parameter and window.odx.openPage(pageId) switches dashboard pages (active values are in window.odx.params and onData's payload.params);
window.odx.toast(text, tone?: 'ok'|'info'|'warn'|'danger') shows a brief toast pill on the card;
window.odx.refresh() reloads the widget datasets;
window.odx.onTheme(cb) gets {theme: 'light'|'dark'};
window.odx.resize(px) fixes the height (120..1600) and stops auto-fit.
Do not use localStorage or embed data snapshots: read live with datasets or odx.query (use odx.storage for UI preferences).
Unstyled buttons (class primary, danger or ghost for the variants), inputs, selects, textareas, checkboxes, radios, links and tables already take Odx's look; any CSS of the html wins over it.
Style only with the host CSS variables so every theme works: --bg --surface --surface-2 --hover --border --border-strong --text --text-2 --text-3 --accent --accent-fg --accent-text --accent-soft --ok --warn --danger --info (and their -soft tints) --chart-1..--chart-8 --font-sans --font-mono --radius-sm --radius-md --radius-lg and the card's --widget-bg --widget-border --widget-radius --widget-title.
Avoid 100vh or height:100%, which defeat auto-fit; the user can open the artifact full screen.

## params

Optional global filters shown in a filter bar: [{id, label, kind: month | date (a day, YYYY-MM-DD, no filter until picked) | date_range {default_preset?} (a span of days: {{param:id.from}}, .to (last day, inclusive), .next (the day after, for <); no filter until picked unless default_preset is one of today, this_week, this_month, this_quarter, ytd, last_7_days, last_30_days, previous_month, previous_quarter, previous_year) | select {options: [{value, label}], multiple?} | record {model, environment_id (name or id from envs), domain?, multiple?} | text}] (at most 15). Domains, dataset domains and text templates use {{param:id}}; month params also expose {{param:id.start}}, .end, .next, .prev, .year, .month and .mm (YYYY-MM-DD dates; a month defaults to the current one). A condition whose param has no value is dropped, also under | and !. Omit to keep the saved params.
