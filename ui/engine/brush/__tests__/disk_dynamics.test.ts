import { describe, it, expect } from "vitest";
import { diskOptionChanges, type DiskOptionValues } from "@/engine/brush/disk_dynamics";
import { changeSlot, createQuickSettingQueue } from "@/engine/brush/disk_quick_settings";
import type { StudioQuickChange } from "@/engine/brush/studio_client";

const linear = [
  { x: 0, y: 0 },
  { x: 1, y: 1 },
];

function values(overrides: Partial<DiskOptionValues> = {}): DiskOptionValues {
  return {
    checkable: true,
    checked: true,
    useCurve: true,
    strength: 1,
    curveMode: 0,
    sensors: [{ id: "pressure", checked: true, curvePoints: linear }],
    ...overrides,
  };
}

describe("diskOptionChanges", () => {
  it("sends nothing when nothing changed", () => {
    expect(diskOptionChanges("Size", values(), values())).toEqual([]);
  });

  it("sends only the fields that changed", () => {
    const changes = diskOptionChanges("Size", values(), values({ strength: 0.5 }));
    expect(changes).toEqual([{ field: "optionStrength", kind: "Size", value: 0.5 }]);
  });

  it("does not send a checkbox change for an option without one", () => {
    const changes = diskOptionChanges("Opacity", values({ checkable: false }), values({ checkable: false, checked: false }));
    expect(changes).toEqual([]);
  });

  it("keeps corner flags and writes a linear curve as no points", () => {
    const corner = [
      { x: 0, y: 0, isCorner: true },
      { x: 0.5, y: 0.2, isCorner: false },
      { x: 1, y: 1, isCorner: true },
    ];
    const changes = diskOptionChanges(
      "Rotation",
      values(),
      values({ sensors: [{ id: "drawingangle", checked: true, curvePoints: corner }, { id: "pressure", checked: true, curvePoints: linear }] })
    );
    expect(changes).toEqual([
      {
        field: "optionSensors",
        kind: "Rotation",
        sensors: [
          {
            id: "drawingangle",
            points: [
              { input: 0, output: 0, isCorner: true },
              { input: 0.5, output: 0.2, isCorner: false },
              { input: 1, output: 1, isCorner: true },
            ],
          },
          { id: "pressure", points: [] },
        ],
      },
    ]);
  });

  it("sends only the scatter axis that changed", () => {
    const before = values({ axes: { x: true, y: false } });
    const after = values({ axes: { x: true, y: true } });
    expect(diskOptionChanges("Scatter", before, after)).toEqual([{ field: "scatterAxis", axis: "y", value: true }]);
  });

  it("drops an unchecked sensor from the list", () => {
    const after = values({ sensors: [{ id: "pressure", checked: false, curvePoints: linear }] });
    expect(diskOptionChanges("Size", values(), after)).toEqual([{ field: "optionSensors", kind: "Size", sensors: [] }]);
  });
});

describe("changeSlot", () => {
  it("gives each option and scatter axis its own slot", () => {
    const size: StudioQuickChange = { field: "optionStrength", kind: "Size", value: 1 };
    const ratio: StudioQuickChange = { field: "optionStrength", kind: "Ratio", value: 1 };
    const axisX: StudioQuickChange = { field: "scatterAxis", axis: "x", value: true };
    const axisY: StudioQuickChange = { field: "scatterAxis", axis: "y", value: true };
    expect(changeSlot(size)).not.toBe(changeSlot(ratio));
    expect(changeSlot(axisX)).not.toBe(changeSlot(axisY));
    expect(changeSlot({ field: "size", value: 3 })).toBe("size");
  });
});

describe("createQuickSettingQueue", () => {
  it("keeps only the newest unsent value of one option, and reports busy until sent", async () => {
    const sent: StudioQuickChange[] = [];
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => (release = resolve));
    const queue = createQuickSettingQueue(async (_presetId, change) => {
      sent.push(change);
      if (sent.length === 1) await gate;
    });
    queue.enqueue("a.kpp", { field: "size", value: 1 });
    queue.enqueue("a.kpp", { field: "optionSensors", kind: "Size", sensors: [] });
    queue.enqueue("a.kpp", { field: "optionSensors", kind: "Size", sensors: [{ id: "pressure", points: [] }] });
    expect(queue.isBusy()).toBe(true);
    release();
    await queue.settled();
    expect(queue.isBusy()).toBe(false);
    expect(sent).toEqual([
      { field: "size", value: 1 },
      { field: "optionSensors", kind: "Size", sensors: [{ id: "pressure", points: [] }] },
    ]);
  });
});
