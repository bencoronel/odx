import { expect, it } from "vitest";
import { scopeCss } from "./scopedCss";

const S = "[data-odx-widget]";

it("keeps widget css inside the cards", () => {
  const out = scopeCss(`
    :scope { border: 2px solid gold }
    body .approve, [data-part=header] { color: red }
    .a:not(:scope) .b { color: blue }
    :scope ~ section { display: none }
    @import "x.css";
    @font-face { font-family: X; src: url(data:font/woff2;base64,AA) }
    @media (min-width: 10px) { :scope::before { content: "*" } }
  `, S, "p-");
  expect(out).toMatch(/^\[data-odx-widget\] \{ border: 2px solid gold;/);
  expect(out).toMatch(/\[data-odx-widget\] body \.approve, \[data-odx-widget\] \[data-part="?header"?\] \{ color: red; \}/);
  expect(out).not.toContain("blue");
  expect(out).not.toContain("display");
  expect(out).not.toContain("@import");
  expect(out).not.toContain("font-face");
  expect(out).toMatch(/@media[^{]*\{ \[data-odx-widget\]::before/);
});

it("renames keyframes so a sheet cannot replace the app's", () => {
  const out = scopeCss("@keyframes snow { from { opacity: 0 } to { opacity: 1 } } :scope { animation: snow 3s infinite }", S, "p-");
  expect(out).toContain("@keyframes p-snow");
  expect(out).toMatch(/animation[^;]*p-snow/);
  expect(out).not.toMatch(/[^-]snow 3s/);
  // Nested in @media too: a global "spin" would replace the app's spinner.
  const nested = scopeCss("@media all { @keyframes spin { to { opacity: 0 } } } :scope { animation: spin 1s }", S, "p-");
  expect(nested).toContain("@keyframes p-spin");
  expect(nested).not.toMatch(/@keyframes spin/);
  expect(nested).toMatch(/animation[^;]*p-spin/);
});
