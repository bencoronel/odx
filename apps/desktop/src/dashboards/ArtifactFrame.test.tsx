import { describe, expect, it } from "vitest";
import { artifactExportHtml } from "./ArtifactFrame";

describe("artifactExportHtml", () => {
  it("embeds data inertly and keeps the no-network CSP", () => {
    const html = artifactExportHtml({
      title: "Sales <Q1>",
      html: "<div id=app></div>",
      datasets: { orders: { rows: [{ name: "</script><script>alert(1)</script>" }], total_count: 1 } },
      environments: [{ id: "e1", name: "PRE" }],
      theme: "light",
    });
    expect(html).toContain("default-src 'none'");
    expect(html).toContain("<title>Sales &lt;Q1&gt;</title>");
    expect(html).toContain('data-theme="light"');
    const block = html.split('<script type="application/json" id="odx-data">')[1].split("</script>")[0];
    expect(block).not.toContain("<");
    expect(JSON.parse(block)).toEqual({
      datasets: { orders: { rows: [{ name: "</script><script>alert(1)</script>" }], total_count: 1 } },
      environments: [{ id: "e1", name: "PRE" }],
    });
  });

  it("ships a bootstrap that parses as JavaScript", () => {
    const html = artifactExportHtml({ title: "t", html: "", datasets: {}, environments: [], theme: "dark" });
    const bootstrap = html.split("<script>")[1].split("</script>")[0];
    expect(() => new Function(bootstrap)).not.toThrow();
    expect(bootstrap).toContain("odx:query");
  });
});
