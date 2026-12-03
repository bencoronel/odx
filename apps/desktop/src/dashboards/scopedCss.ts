/** Widget CSS (a theme's widget_css or a widget's css) rewritten so it reaches only dashboard cards. The core has
 * already refused imports, escapes and non-data url(); here each selector is put under `scope`, which is where the
 * guarantee lives: the browser parses the text, and only style rules, @media, @supports and @keyframes come back out. */
const START = /^(?::scope|&)/;
// :scope or & anywhere else could point outside the card (`body:not(&) x`); + or ~ after it reaches its siblings.
const UNSAFE = /:scope|&/;
const SIBLING = /^\s*[+~]/;

/** Splits a selector list on its top-level commas. */
function selectors(text: string): string[] {
  const out: string[] = [];
  let depth = 0, quote = "", start = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quote) { if (c === quote) quote = ""; continue; }
    if (c === "\"" || c === "'") quote = c;
    else if (c === "(" || c === "[") depth++;
    else if (c === ")" || c === "]") depth--;
    else if (c === "," && depth === 0) { out.push(text.slice(start, i)); start = i + 1; }
  }
  out.push(text.slice(start));
  return out.map((s) => s.trim()).filter(Boolean);
}

function scopeSelector(selector: string, scope: string): string | null {
  const own = START.exec(selector);
  const rest = own ? selector.slice(own[0].length) : selector;
  if (UNSAFE.test(rest) || (own && SIBLING.test(rest))) return null;
  return own ? `${scope}${rest}` : `${scope} ${rest}`;
}

function declarations(style: CSSStyleDeclaration, names: Map<string, string>): string {
  // The engine's own serialization: a value cannot close the block. Only animation names change, to the renamed keyframes.
  return style.cssText.replace(/(animation(?:-name)?\s*:)([^;]*)/g, (_, prop: string, value: string) =>
    prop + value.replace(/-?[_a-zA-Z][\w-]*/g, (word) => names.get(word) ?? word));
}

// CSSRule.type rather than instanceof: the kinds are fixed numbers in every engine (and in jsdom, whose classes differ).
const STYLE = 1, MEDIA = 4, KEYFRAMES = 7, SUPPORTS = 12;

function rules(list: CSSRuleList, scope: string, names: Map<string, string>, prefix: string): string[] {
  const out: string[] = [];
  for (const rule of Array.from(list)) {
    if (rule.type === STYLE) {
      const style = rule as CSSStyleRule;
      const kept = selectors(style.selectorText).map((s) => scopeSelector(s, scope)).filter((s): s is string => s !== null);
      if (kept.length) out.push(`${kept.join(", ")} { ${declarations(style.style, names)} }`);
    } else if (rule.type === MEDIA) {
      const media = rule as CSSMediaRule;
      out.push(`@media ${media.media.mediaText} { ${rules(media.cssRules, scope, names, prefix).join(" ")} }`);
    } else if (rule.type === SUPPORTS) {
      const supports = rule as CSSSupportsRule;
      out.push(`@supports ${supports.conditionText} { ${rules(supports.cssRules, scope, names, prefix).join(" ")} }`);
    } else if (rule.type === KEYFRAMES) {
      const frames = rule as CSSKeyframesRule;
      // Always renamed, also when nested in @media or @supports: an app animation keeps its own name.
      out.push(`@keyframes ${names.get(frames.name) ?? `${prefix}${frames.name}`} { ${Array.from(frames.cssRules).map((k) => k.cssText).join(" ")} }`);
    }
  }
  return out;
}

/** `css` with every rule under `scope` (a selector for the card or cards), and its keyframes renamed with `prefix`
 * so two sheets never share an animation, nor override one of the app's. */
export function scopeCss(css: string, scope: string, prefix: string): string {
  if (!css.trim()) return "";
  // Parsed by the window's own engine under media "not all", so it never applies while it is read.
  const style = document.createElement("style");
  style.media = "not all";
  style.textContent = css;
  document.head.append(style);
  try {
    const sheet = style.sheet;
    if (!sheet) return "";
    const names = new Map<string, string>();
    const collect = (list: CSSRuleList) => {
      for (const rule of Array.from(list)) {
        if (rule.type === KEYFRAMES) names.set((rule as CSSKeyframesRule).name, `${prefix}${(rule as CSSKeyframesRule).name}`);
        else if (rule.type === MEDIA || rule.type === SUPPORTS) collect((rule as CSSGroupingRule).cssRules);
      }
    };
    collect(sheet.cssRules);
    return rules(sheet.cssRules, scope, names, prefix).join("\n");
  } finally {
    style.remove();
  }
}
