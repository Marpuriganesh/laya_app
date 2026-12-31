import { describe, expect, it } from "vitest";
import { createLatestRunner } from "@/engine/brush/latest_render";

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

describe("createLatestRunner", () => {
  it("runs a single request right away", async () => {
    const seen: number[] = [];
    const runner = createLatestRunner(async (job: number) => {
      seen.push(job);
    });
    runner.request(1);
    await new Promise((done) => setTimeout(done, 0));
    expect(seen).toEqual([1]);
  });

  it("never runs two renders at once and keeps only the newest waiting job", async () => {
    const seen: number[] = [];
    let inFlight = 0;
    let maxInFlight = 0;
    const gate = deferred();
    const runner = createLatestRunner(async (job: number) => {
      inFlight++;
      maxInFlight = Math.max(maxInFlight, inFlight);
      if (job === 1) await gate.promise;
      seen.push(job);
      inFlight--;
    });
    runner.request(1);
    runner.request(2);
    runner.request(3);
    runner.request(4);
    gate.resolve();
    await new Promise((done) => setTimeout(done, 0));
    expect(seen).toEqual([1, 4]);
    expect(maxInFlight).toBe(1);
  });

  it("keeps running after a failed render", async () => {
    const seen: string[] = [];
    const runner = createLatestRunner(async (job: string) => {
      if (job === "bad") throw new Error("render failed");
      seen.push(job);
    });
    runner.request("bad");
    await new Promise((done) => setTimeout(done, 0));
    runner.request("good");
    await new Promise((done) => setTimeout(done, 0));
    expect(seen).toEqual(["good"]);
  });
});
