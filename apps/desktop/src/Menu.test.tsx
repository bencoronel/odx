import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, expect, it } from "vitest";
import { FloatingMenu } from "./Menu";
afterEach(cleanup);

function Choices() {
  const [open, setOpen] = useState(false);
  return <><button onClick={() => setOpen(true)}>Group by</button>
    {open && <FloatingMenu at={{ left: 0, top: 0 }} label="Group by" close={() => setOpen(false)}>
      {["Project", "Server"].map((name) => <button key={name} role="menuitemradio" aria-checked={name === "Server"} onClick={() => setOpen(false)}>{name}</button>)}
    </FloatingMenu>}</>;
}

it("moves through radio items with the arrows and gives the focus back on close", () => {
  render(<Choices />);
  const button = screen.getByRole("button", { name: "Group by" });
  button.focus();
  fireEvent.click(button);
  expect(document.activeElement?.textContent).toBe("Project");
  fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
  expect(document.activeElement?.textContent).toBe("Server");
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(button);
});
