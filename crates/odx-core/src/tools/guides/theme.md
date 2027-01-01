# theme_save

Formats the schema of this tool leaves out. Its other arguments are documented there.

## tokens

CSS values by token name (themes.tokens), e.g. {"bg": "#10141c", "surface": "#161b26", "text": "#e8ecf4", "accent": "#ff7a59", "font-sans": "\"IBM Plex Sans\", system-ui", "radius-md": "10px"}. Plain values only: no ; { } < > \ @ ! or url(). Fonts must be installed (Inter and JetBrains Mono ship with Odx). The *-soft tokens are translucent tints of their color. Translucent bg, bg-chrome and surface colors (#10141ccc) let the background show through. Dashboard cards read widget-bg (a color or a gradient), widget-header, widget-border, widget-radius, widget-shadow and widget-title, which default to surface, surface-2, border, radius-md, a faint shadow and text; icon-stroke is the icons' line width (default 1.75). chart-1..chart-8 are the chart series colors (by default hues around accent); code-number colors numbers in the terminal and JSON views; sidebar-bg, titlebar-bg and statusbar-bg default to bg-chrome. Artifacts and plugins get the color, font, radius and widget tokens as CSS variables.

## icons

Icons the theme draws its own way: icon name to SVG path data (only M L H V C S Q T A Z commands and numbers) on a 24x24 grid, drawn as a 1.75 stroke (token icon-stroke changes the width) with round caps, no fill. Up to 100. Names: server, check, clients, activity, settings, lock, unlock, sun, moon, refresh, undo, arrow, shield, plus, search, x, clock, database, user, globe, key, plug, alert, eye, eyeOff, pencil, message, infinity, code, trash, copy, terminal, chevron, external, table, rows, caretUp, caretDown, filter, monitor, pin, spinner, calendar, tick.

## widget_css

CSS for every dashboard widget card while this theme is on. Each rule is scoped to the cards: a plain selector matches inside a card, and :scope (or a leading &) is the card itself, e.g. ":scope { border: 2px solid var(--accent) } :scope::before { content: ''; position: absolute; inset: 0 0 auto auto; width: 48px; height: 48px; background: url(data:image/svg+xml;base64,...) } [data-part=header] { background: linear-gradient(90deg, #7a1020, #b3122e) }". Hooks: [data-part=header], [data-part=title] and [data-part=body] inside a card; :scope[data-kind=kpi|table|chart|markdown|pivot|text|artifact] by kind; the host CSS variables (--accent, --widget-bg...). Kept: style rules, @media, @supports and @keyframes (renamed per sheet; animation names follow). Dropped: nested rules, other at-rules, selectors with :scope or & anywhere but at the start, and + or ~ right after it. url() only with data:image/ pictures; no backslashes or <. Cards are clipped to the dashboard area, so nothing paints outside it. Artifact iframes are not reached: they get the tokens as CSS variables instead. Up to 1500000 characters; empty removes it.

## zone_css

CSS for a window area while this theme is on: {sidebar?, titlebar?, statusbar?}, each with the rules of widget_css but scoped to that area (:scope is the area itself, e.g. {"sidebar": ":scope { background: linear-gradient(#7a1020, #3b0710) } a[aria-current] { color: #fff7e6 }"}). Up to 262144 characters each; an empty value removes it. For plain colors the sidebar-bg, titlebar-bg and statusbar-bg tokens are enough.
