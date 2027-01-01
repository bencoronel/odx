import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { lazyComponent } from "./lazyComponent";
import { PageLoadBoundary } from "./PageLoadBoundary";

vi.mock("./log", () => ({ logError: vi.fn() }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); });
const Hello = ({ name }: { name: string }) => <p>Hello {name}</p>;

it("shows the fallback until the chunk loads, and nothing but the component once prefetched", async () => {
  const Lazy = lazyComponent(async () => ({ default: Hello }));
  render(<Lazy name="Ana" fallback={<i>wait</i>} />);
  expect(screen.getByText("wait")).toBeTruthy();
  expect(await screen.findByText("Hello Ana")).toBeTruthy();
  cleanup();
  render(<Lazy name="Eva" fallback={<i>wait</i>} />);
  expect(screen.getByText("Hello Eva")).toBeTruthy();
});

it("offers a reload when the chunk fails", async () => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  const Lazy = lazyComponent<{ name: string }>(() => Promise.reject(new Error("gone")));
  render(<PageLoadBoundary><Lazy name="Ana" /></PageLoadBoundary>);
  expect(await screen.findByRole("alert")).toBeTruthy();
});
