/**
 * Brush Stroke Preview
 * Renders an authentic Procreate-style S-curve brush preview thumbnail.
 * Reflects the brush preset's exact diameter, softness/hardness, opacity,
 * tip geometry, and pressure/scattering dynamics along a natural hand-painted S-curve trajectory.
 */

import { useRef, useEffect, type FC } from "react";
import type { BrushPreset, PredefinedBrushTip } from "@/types/brush";
import { useTheme } from "@/ui/theme/ThemeProvider";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { isDiskPresetId } from "@/engine/drawing_app_engine";
import { studioClient } from "@/engine/brush/studio_client";
import { createLatestRunner } from "@/engine/brush/latest_render";

export interface BrushStrokePreviewProps {
  preset: BrushPreset;
  width?: number;
  height?: number;
  className?: string;
}

export const BrushStrokePreview: FC<BrushStrokePreviewProps> = ({
  preset,
  width = 170,
  height = 36,
  className = "",
}) => {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const { resolvedTheme } = useTheme();
  const brushSettingsRevision = useDocumentStore((s) => s.brushSettingsRevision);
  const activePresetId = useDocumentStore((s) => s.activePresetId);

  // Disk presets are painted by Rust from the edited settings (see the effect below); this TS path is for other brushes.
  const isDisk = isDiskPresetId(preset.presetId);

  // A disk preset's strip comes from Rust, so unsaved Studio edits show here at once.
  useEffect(() => {
    if (!isDisk) return;
    const presetId = preset.presetId;
    const paintStrip = async () => {
      const canvas = canvasRef.current;
      if (!canvas) return;
      const dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
      canvas.width = Math.round(width * dpr);
      canvas.height = Math.round(height * dpr);
      const pixels = await studioClient.stripPreview(presetId, canvas.width, canvas.height);
      const ctx = canvas.getContext("2d");
      if (!ctx || pixels.length !== canvas.width * canvas.height * 4) return;
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      ctx.putImageData(new ImageData(pixels, canvas.width, canvas.height), 0, 0);
    };
    const runner = createLatestRunner<null>(paintStrip);
    runner.request(null);
    const unlisten = studioClient.onBrushChanged((snapshot) => {
      if (snapshot.presetId === presetId) runner.request(null);
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [isDisk, preset.presetId, width, height, brushSettingsRevision]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || isDisk) return;

    const dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
    canvas.width = Math.round(width * dpr);
    canvas.height = Math.round(height * dpr);

    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    ctx.save();
    ctx.scale(dpr, dpr);
    ctx.clearRect(0, 0, width, height);

    // If this preset is the active brush, pull live tweaked parameters from drawing engine
    const isLiveActive = preset.presetId === activePresetId;
    const activeBrush = isLiveActive ? globalDrawingEngine.getActiveBrush?.() ?? preset : preset;

    // Extract parameters from preset
    const params = activeBrush.engineParameters;
    let baseSize = 16;
    let softness = 0.45;
    let baseOpacity = 1.0;
    let spacingFraction = 0.08;
    let sizeByPressure = false;
    let opacityByPressure = false;
    let scatterAmp = 0;
    let hasScatter = false;
    let aspectRatio = 1.0;
    let angleRadians = 0;

    if (params && params.engineId === "pixelbrush") {
      baseSize = typeof params.baseSizePx === "number" ? params.baseSizePx : 16;
      softness = typeof params.softness === "number" ? params.softness : 0.45;
      baseOpacity = typeof params.baseOpacity === "number" ? params.baseOpacity : 1.0;
      spacingFraction = typeof params.spacingFraction === "number" ? params.spacingFraction : 0.08;
      sizeByPressure = params.sizeDynamics?.isEnabled ?? false;
      opacityByPressure = params.opacityDynamics?.isEnabled ?? false;
      scatterAmp = typeof params.scatterAmplitude === "number" ? params.scatterAmplitude : 0;
      hasScatter = (params.scatterDynamics && params.scatterDynamics.isEnabled) || scatterAmp > 0.01;

      if (params.brushTip && params.brushTip.tipType === "generated") {
        aspectRatio = typeof params.brushTip.aspectRatio === "number" ? params.brushTip.aspectRatio : 1.0;
        angleRadians = typeof params.brushTip.angleRadians === "number" ? params.brushTip.angleRadians : 0;
      }
    }

    // Scale brush size to comfortably fit inside preview strip
    const previewScale = Math.min(1.0, 22 / Math.max(1, baseSize));
    const effectiveDiameter = Math.max(2.5, Math.min(22, baseSize * previewScale));

    // Pure white in dark mode, pure black in light mode
    const strokeRgb: [number, number, number] = resolvedTheme === "dark" ? [255, 255, 255] : [0, 0, 0];

    // Generate smooth parametric S-curve stroke points with pressure ramp
    const totalDabs = Math.max(40, Math.min(180, Math.round(width / Math.max(1.5, effectiveDiameter * spacingFraction))));
    const dabs: { x: number; y: number; radius: number; alpha: number }[] = [];

    for (let i = 0; i <= totalDabs; i++) {
      const t = i / totalDabs;
      let x = width * (0.08 + 0.84 * t);
      let y = height * 0.5 - Math.sin(2 * Math.PI * t) * (height * 0.22);

      // Stylus pressure curve: starts thin, swells in center, tapers gracefully at tail
      const pressure = Math.pow(Math.sin(Math.PI * t), 0.85) * 0.85 + 0.15;
      const radius = sizeByPressure ? Math.max(0.75, (effectiveDiameter * pressure) * 0.5) : effectiveDiameter * 0.5;
      const alpha = opacityByPressure ? baseOpacity * pressure : baseOpacity;

      // Apply scattering / jitter displacement if active
      if (hasScatter) {
        const maxScatter = Math.max(scatterAmp * effectiveDiameter * 1.5, effectiveDiameter * 0.75);
        const seed = Math.sin(i * 12.9898 + t * 78.233) * 43758.5453;
        const angle = (seed - Math.floor(seed)) * Math.PI * 2;
        const dist = Math.abs(Math.sin(i * 39.34 + t * 11.73)) * maxScatter;
        x += Math.cos(angle) * dist;
        y += Math.sin(angle) * dist;
      }

      dabs.push({ x, y, radius, alpha });
    }

    // Check if predefined raster tip mask is active
    let tipCanvas: HTMLCanvasElement | null = null;
    let tipWidth = 0;
    let tipHeight = 0;
    const isPredefinedTip =
      params &&
      params.engineId === "pixelbrush" &&
      params.brushTip &&
      params.brushTip.tipType === "predefined";

    if (isPredefinedTip) {
      const tip = params.brushTip as PredefinedBrushTip;
      if (tip.imageData && tip.width > 0 && tip.height > 0) {
        tipWidth = tip.width;
        tipHeight = tip.height;
        tipCanvas = document.createElement("canvas");
        tipCanvas.width = tipWidth;
        tipCanvas.height = tipHeight;
        const tctx = tipCanvas.getContext("2d");
        if (tctx) {
          const imgData = tctx.createImageData(tipWidth, tipHeight);
          const len = tipWidth * tipHeight;
          const isRgba = tip.imageData.length === len * 4;
          for (let j = 0; j < len; j++) {
            const alpha = isRgba ? tip.imageData[j * 4 + 3] : tip.imageData[j];
            imgData.data[j * 4 + 0] = strokeRgb[0];
            imgData.data[j * 4 + 1] = strokeRgb[1];
            imgData.data[j * 4 + 2] = strokeRgb[2];
            imgData.data[j * 4 + 3] = alpha;
          }
          tctx.putImageData(imgData, 0, 0);
        }
      }
    }

    if (tipCanvas && tipWidth > 0 && tipHeight > 0) {
      // Draw predefined tip stamps along the trajectory
      for (const dab of dabs) {
        const r = dab.radius;
        if (r <= 0) continue;
        ctx.save();
        ctx.translate(dab.x, dab.y);
        if (angleRadians !== 0) ctx.rotate(angleRadians);
        ctx.globalAlpha = Math.min(1.0, dab.alpha);
        ctx.drawImage(tipCanvas, -r, -r, r * 2, r * 2);
        ctx.restore();
      }
    } else {
      // Draw standard dabs with soft radial gradients matching brush softness and aspect ratio
      for (const dab of dabs) {
        const r = dab.radius;
        if (r <= 0) continue;

        ctx.save();
        ctx.translate(dab.x, dab.y);
        if (angleRadians !== 0) ctx.rotate(angleRadians);
        if (aspectRatio < 0.99) ctx.scale(1.0, aspectRatio);

        if (softness <= 0.05) {
          // Hard-edge dab
          ctx.fillStyle = `rgba(${strokeRgb[0]}, ${strokeRgb[1]}, ${strokeRgb[2]}, ${dab.alpha})`;
          ctx.beginPath();
          ctx.arc(0, 0, r, 0, Math.PI * 2);
          ctx.fill();
        } else {
          // Soft-edge dab with radial falloff
          const innerRadius = Math.max(0, r * (1.0 - softness));
          const gradient = ctx.createRadialGradient(0, 0, innerRadius, 0, 0, r);
          gradient.addColorStop(0, `rgba(${strokeRgb[0]}, ${strokeRgb[1]}, ${strokeRgb[2]}, ${dab.alpha})`);
          gradient.addColorStop(1, `rgba(${strokeRgb[0]}, ${strokeRgb[1]}, ${strokeRgb[2]}, 0)`);

          ctx.fillStyle = gradient;
          ctx.beginPath();
          ctx.arc(0, 0, r, 0, Math.PI * 2);
          ctx.fill();
        }

        ctx.restore();
      }
    }

    // If paper grain texture is active, modulate the preview's alpha mask with texture luminance
    const grainTexture = params && params.engineId === "pixelbrush" ? params.grainTexture : null;
    if (grainTexture && grainTexture.bytes && grainTexture.width > 0 && grainTexture.height > 0) {
      const strength = grainTexture.strength ?? 1.0;
      if (strength > 0.01) {
        const frame = ctx.getImageData(0, 0, width, height);
        const data = frame.data;
        const patW = grainTexture.width;
        const patH = grainTexture.height;
        const scale = Math.max(0.1, grainTexture.scale ?? 1.0);
        const mode = grainTexture.mode ?? "multiply";
        const patBytes = grainTexture.bytes;

        for (let py = 0; py < height; py++) {
          const ty = Math.floor(py / scale) % patH;
          const safeTy = ((ty % patH) + patH) % patH;
          const rowOffset = safeTy * patW;

          for (let px = 0; px < width; px++) {
            const pixelIdx = (py * width + px) * 4;
            const currentAlpha = data[pixelIdx + 3];
            if (currentAlpha > 0) {
              const tx = Math.floor(px / scale) % patW;
              const safeTx = ((tx % patW) + patW) % patW;
              const lum = patBytes[rowOffset + safeTx];

              let modAlpha = currentAlpha;
              if (mode === "multiply") {
                const lumFactor = lum / 255.0;
                modAlpha = Math.round(currentAlpha * (1.0 - strength * (1.0 - lumFactor)));
              } else if (mode === "subtract") {
                const sub = (255 - lum) * strength;
                modAlpha = Math.max(0, Math.round(currentAlpha - sub));
              } else {
                const lumFactor = lum / 255.0;
                modAlpha = Math.round(currentAlpha * (1.0 - strength * (1.0 - lumFactor)));
              }
              data[pixelIdx + 3] = Math.max(0, Math.min(255, modAlpha));
            }
          }
        }
        ctx.putImageData(frame, 0, 0);
      }
    }

    ctx.restore();
  }, [preset, width, height, resolvedTheme, brushSettingsRevision, activePresetId, isDisk]);

  return (
    <canvas
      ref={canvasRef}
      style={{ width: `${width}px`, height: `${height}px` }}
      className={`rounded pointer-events-none select-none ${className}`}
    />
  );
};
