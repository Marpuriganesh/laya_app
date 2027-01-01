// @vitest-environment jsdom
import { describe, it, expect, afterEach, vi } from "vitest";
import { render, screen, fireEvent, cleanup } from "@testing-library/react";
import { LayerNameField } from "../LayerNameField";

afterEach(cleanup);

function renderField(onRename = vi.fn()) {
  render(<LayerNameField name="Sketch" onRename={onRename} />);
  fireEvent.doubleClick(screen.getByText("Sketch"));
  return onRename;
}

describe("LayerNameField", () => {
  it("renames on Enter with the trimmed draft", () => {
    const onRename = renderField();
    const input = screen.getByLabelText("Layer name");
    fireEvent.change(input, { target: { value: "  Ink  " } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onRename).toHaveBeenCalledTimes(1);
    expect(onRename).toHaveBeenCalledWith("Ink");
  });

  it("cancels on Escape without renaming", () => {
    const onRename = renderField();
    const input = screen.getByLabelText("Layer name");
    fireEvent.change(input, { target: { value: "Ink" } });
    fireEvent.keyDown(input, { key: "Escape" });
    expect(onRename).not.toHaveBeenCalled();
    expect(screen.getByText("Sketch")).toBeTruthy();
  });

  it("ignores an empty or unchanged name", () => {
    const onRename = renderField();
    const input = screen.getByLabelText("Layer name");
    fireEvent.change(input, { target: { value: "   " } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onRename).not.toHaveBeenCalled();
  });

  it("does not open editing for read-only names", () => {
    render(<LayerNameField name="Background" editable={false} onRename={vi.fn()} />);
    fireEvent.doubleClick(screen.getByText("Background"));
    expect(screen.queryByLabelText("Layer name")).toBeNull();
  });
});
