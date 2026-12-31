import { describe, it, expect } from "vitest";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

// The native hit test for floating UI (ui_blocking_rects.h) is plain C so it can run here without AppKit.
const macosDir = resolve(__dirname, "../../../../rust/app/src/macos");

describe("native UI hit test (ui_blocking_rects.h)", () => {
  it("passes the C check: edges, resize, zero/negative size, multiple rects", () => {
    const outDir = mkdtempSync(join(tmpdir(), "ui-rects-"));
    const binary = join(outDir, "ui_blocking_rects_test");
    execFileSync("cc", ["-Wall", "-Wextra", "-Werror", "-o", binary, join(macosDir, "tests/ui_blocking_rects_test.c")]);
    const output = execFileSync(binary, { encoding: "utf8" });
    expect(output).toContain("all checks passed");
  });

  it("native overlay uses the shared hit test and the same rect cap as the web side", () => {
    const nativeSource = readFileSync(join(macosDir, "native_overlay.m"), "utf8");
    expect(nativeSource).toContain('#import "ui_blocking_rects.h"');
    expect(nativeSource).toContain("ui_web_rects_contain_point(");
    expect(nativeSource).toContain("#define MAX_UI_BLOCKING_RECTS 1024");
  });
});
