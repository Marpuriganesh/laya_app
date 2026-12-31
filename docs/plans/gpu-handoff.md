# GPU handoff (31 Dec 2026)

State: main has StreamLine range + drawing-angle fix + layer tiles (not pushed). feat/gpu-proto has GPU prototype, stage 0-2, render thread, timing; unmerged. Plain `pnpm tauri dev` = normal app; `SKETCH_GPU=1` = GPU path (SKETCH_TIMING=1, SKETCH_PRESENT=fifo|immediate).

Ganesh's verdict: painting on GPU and pan/zoom earlier felt good; smoothing with GPU presentation feels off (fifo ~20ms, immediate ~12ms input_to_present), normal CoreGraphics path feels natural.

Readback design (GPU paints, CG displays) rejected: barely faster (2d2de9b bench: SK2-06 500px 2.2 vs CPU 2.5ms; 100px worse).

Agreed direction: fully GPU like Procreate. Next step (Ganesh said "yeap"): short strict experiment, ONE GPU surface draws background, paper, canvas, cursor, tail in the same frame, paced to display with newest input, CPU copy updated only after pen lift; Ganesh compares by feel with normal app. If it fails, find which part adds delay (webview on top is a suspect, unproven) before building more.

Later: migrate all painting to GPU, delete CPU pixel painting, undo (tiles), Krita gaps (mirroring, gih, masked brush, airbrush; option counts are upper bounds).

Open: ribbing known issue (docs/known-issues.md); pan/zoom slower than release felt; drawing tablet never tested; GPU only for single layer on white, SK2-04/06; CPU full-path paint benchmark for dab-log change still open.

Rules: cheap subagents do edits; don't merge/push without OK; verify on screen before asking him to test (screen recording permission missing for screencapture); app auto-relaunches under tauri dev while workers edit, ask him to close it.
