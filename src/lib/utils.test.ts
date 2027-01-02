import { describe, expect, it } from "vitest";
import { SPOTLIGHT_PRESETS } from "./spotlight";
import {
  cn,
  formatBytes,
  formatClipDate,
  formatDuration,
  formatTimePrecise,
  formatUptime,
  getShortPath,
} from "./utils";

describe("timeline, duration, and formatting helpers", () => {
  it("formats durations and centisecond timestamps without negative drift", () => {
    expect(formatDuration(-5)).toBe("0:00");
    expect(formatDuration(0)).toBe("0:00");
    expect(formatDuration(65.9)).toBe("1:05");
    expect(formatDuration(3601)).toBe("60:01");

    expect(formatTimePrecise(-1)).toBe("00:00.00");
    expect(formatTimePrecise(12.4)).toBe("00:12.40");
    expect(formatTimePrecise(125.05)).toBe("02:05.05");
  });

  it("formats uptime, byte sizes, short paths, dates, and class lists", () => {
    expect(formatUptime(100, 90)).toBe("00:00:00");
    expect(formatUptime(100, 3825)).toBe("01:02:05");

    expect(formatBytes(0)).toBe("0 MB");
    expect(formatBytes(512 * 1024)).toBe("512 KB");
    expect(formatBytes(1536 * 1024)).toBe("1.5 MB");

    expect(getShortPath("C:\\Clipper")).toBe("C:\\Clipper");
    expect(getShortPath("E:\\Media\\Clipper\\clips\\match.mp4")).toBe("…\\clips\\match.mp4");
    expect(formatClipDate(0, "en")).toBe("—");
    expect(formatClipDate(1767225600, "en").length).toBeGreaterThan(3);

    expect(cn("a", false, null, undefined, "b")).toBe("a b");
  });

  it("keeps Spotlight preset values monotonic from soft to strong", () => {
    expect(SPOTLIGHT_PRESETS.soft.blurPx).toBeLessThan(SPOTLIGHT_PRESETS.balanced.blurPx);
    expect(SPOTLIGHT_PRESETS.balanced.blurPx).toBeLessThan(SPOTLIGHT_PRESETS.strong.blurPx);
    expect(SPOTLIGHT_PRESETS.soft.brightness).toBeGreaterThan(
      SPOTLIGHT_PRESETS.balanced.brightness,
    );
    expect(SPOTLIGHT_PRESETS.balanced.brightness).toBeGreaterThan(
      SPOTLIGHT_PRESETS.strong.brightness,
    );
  });
});
