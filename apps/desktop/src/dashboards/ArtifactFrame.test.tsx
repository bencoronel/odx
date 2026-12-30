import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ArtifactFrame, artifactExportHtml } from "./ArtifactFrame";
import { changeZoom } from "../zoom";

vi.mock("../zoom", async (original) => ({ ...await original<typeof import("../zoom")>(), changeZoom: vi.fn() }));

afterEach(cleanup);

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

describe("ArtifactFrame", () => {
  it("uses the passed title on the iframe and falls back to Odx Artifact", () => {
    const { rerender } = render(<ArtifactFrame html="<p>hi</p>" datasets={{}} height={200} environments={[]} title="Sales Breakdown" />);
    expect(screen.getByTestId("dashboard-artifact-frame").getAttribute("title")).toBe("Sales Breakdown");

    rerender(<ArtifactFrame html="<p>hi</p>" datasets={{}} height={200} environments={[]} />);
    expect(screen.getByTestId("dashboard-artifact-frame").getAttribute("title")).toBe("Odx Artifact");
  });

  it("stays unseen until each document is ready, so an empty frame never flashes white", async () => {
    const load = vi.fn().mockResolvedValueOnce("doc:1").mockResolvedValueOnce("doc:2");
    const view = (html: string) => <ArtifactFrame html={html} datasets={{}} height={200} environments={[]} loadDocument={load} />;
    const frame = () => screen.getByTestId("dashboard-artifact-frame") as HTMLIFrameElement;
    const hidden = () => frame().classList.contains("opacity-0");
    const ready = () => act(() => { window.dispatchEvent(new MessageEvent("message", { source: frame().contentWindow, data: { type: "odx:ready" } })); });
    const { rerender } = render(view("<p>1</p>"));
    expect(hidden()).toBe(true);
    await waitFor(() => expect(frame().getAttribute("src")).toBe("doc:1"));
    expect(hidden()).toBe(true);
    ready();
    expect(hidden()).toBe(false);
    rerender(view("<p>2</p>"));
    await waitFor(() => expect(frame().getAttribute("src")).toBe("doc:2"));
    expect(hidden()).toBe(true);
    ready();
    expect(hidden()).toBe(false);
  });

  it("passes the scale keys on only while the user is in the page", () => {
    render(<ArtifactFrame html="<p>hi</p>" datasets={{}} height={200} environments={[]} />);
    const frame = screen.getByTestId("dashboard-artifact-frame") as HTMLIFrameElement;
    const press = (key: string) => window.dispatchEvent(new MessageEvent("message", { source: frame.contentWindow, data: { type: "odx:zoom", key } }));
    press("+");
    expect(changeZoom).not.toHaveBeenCalled();
    frame.focus();
    press("x");
    press("+");
    expect(vi.mocked(changeZoom).mock.calls).toEqual([["+"]]);
  });
});
