// @vitest-environment jsdom
import { describe, it, expect, afterEach, vi } from "vitest";
import { render, screen, fireEvent, cleanup } from "@testing-library/react";
import { PillSlider } from "../PillSlider";

afterEach(cleanup);

describe("PillSlider", () => {
  it("shows label and value inside the pill", () => {
    render(<PillSlider label="Opacity" value={0.8} valueLabel="80%" onChange={vi.fn()} />);
    expect(screen.getByText("Opacity")).toBeTruthy();
    expect(screen.getByText("80%")).toBeTruthy();
  });

  it("reports keyboard changes through the native range input", () => {
    const onChange = vi.fn();
    render(<PillSlider label="Opacity" value={0.5} valueLabel="50%" onChange={onChange} />);
    fireEvent.change(screen.getByLabelText("Opacity"), { target: { value: "0.7" } });
    expect(onChange).toHaveBeenCalledWith(0.7);
  });

  it("shows the value bubble while dragging", () => {
    render(<PillSlider label="Opacity" value={0.5} valueLabel="50%" onChange={vi.fn()} />);
    const input = screen.getByLabelText("Opacity");
    expect(screen.getAllByText("50%")).toHaveLength(1);
    fireEvent.pointerDown(input);
    expect(screen.getAllByText("50%")).toHaveLength(2);
    fireEvent.pointerUp(input);
    expect(screen.getAllByText("50%")).toHaveLength(1);
  });

  it("disables the native input", () => {
    render(<PillSlider label="Opacity" value={0.5} valueLabel="50%" onChange={vi.fn()} disabled />);
    expect((screen.getByLabelText("Opacity") as HTMLInputElement).disabled).toBe(true);
  });
});
