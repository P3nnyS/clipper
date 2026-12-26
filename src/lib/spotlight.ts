import type { SpotlightStrength } from "../types/app";

export interface SpotlightPresetParams {
  /** Full-resolution reference Gaussian blur sigma at 1080p height. */
  blurPx: number;
  /** Multiplicative brightness factor (matches CSS `brightness()` and FFmpeg `lutyuv`). */
  brightness: number;
  /** Multiplicative saturation factor (matches CSS `saturate()` and FFmpeg `lutyuv`). */
  saturation: number;
}

/**
 * Single shared Spotlight parameter table matching Rust `clipper::SpotlightStrength::filter_params`.
 */
export const SPOTLIGHT_PRESETS: Record<SpotlightStrength, SpotlightPresetParams> = {
  soft: { blurPx: 5, brightness: 0.86, saturation: 0.88 },
  balanced: { blurPx: 9, brightness: 0.72, saturation: 0.72 },
  strong: { blurPx: 15, brightness: 0.56, saturation: 0.55 },
};
