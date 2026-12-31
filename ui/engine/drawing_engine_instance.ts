/**
 * Global Drawing Engine Instance
 * Central singleton instance linking the React UI to the decoupled drawing engine core.
 */

import { DrawingAppEngine } from "./drawing_app_engine";
import { DEFAULT_ARTWORK_HEIGHT, DEFAULT_ARTWORK_WIDTH } from "@/types/document";

export const globalDrawingEngine = new DrawingAppEngine(DEFAULT_ARTWORK_WIDTH, DEFAULT_ARTWORK_HEIGHT);
