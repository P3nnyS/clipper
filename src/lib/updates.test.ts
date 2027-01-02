import { describe, expect, it } from "vitest";
import { BROWSER_PREVIEW_SNAPSHOT } from "./ipc";
import {
  ALLOWED_RELEASE_URL_PREFIX,
  appendMediaVersion,
  isAllowedReleaseUrl,
  isNewerVersion,
  parseSemver,
} from "./updates";

describe("updates, semver, mediaVersions, and default settings helpers", () => {
  it("parses valid semantic versions and compares stable upgrades safely", () => {
    expect(parseSemver("v1.2.3")).toEqual({
      major: 1,
      minor: 2,
      patch: 3,
      isPrerelease: false,
    });
    expect(parseSemver("1.0.0-beta.1+exp")).toEqual({
      major: 1,
      minor: 0,
      patch: 0,
      isPrerelease: true,
    });
    expect(parseSemver("1.2")).toBeNull();
    expect(parseSemver("1.2.3.4")).toBeNull();
    expect(parseSemver("invalid")).toBeNull();

    expect(isNewerVersion("0.4.0", "1.0.0")).toBe(true);
    expect(isNewerVersion("v0.4.0", "v0.4.1")).toBe(true);
    expect(isNewerVersion("1.0.0-rc.1", "1.0.0")).toBe(true);
    expect(isNewerVersion("0.4.0", "0.4.0")).toBe(false);
    expect(isNewerVersion("1.0.0", "0.4.0")).toBe(false);
    expect(isNewerVersion("0.4.0", "1.0.0-beta.1")).toBe(false);
  });

  it("enforces the strict official GitHub Releases URL prefix", () => {
    expect(isAllowedReleaseUrl(`${ALLOWED_RELEASE_URL_PREFIX}tag/v1.0.0`)).toBe(true);
    expect(isAllowedReleaseUrl("http://github.com/P3nnyS/clipper/releases/tag/v1.0.0")).toBe(
      false,
    );
    expect(isAllowedReleaseUrl("https://evil.example/Clipper.exe")).toBe(false);
    expect(isAllowedReleaseUrl("https://github.com/P3nnyS/clipper/releases/tag/v1.0.0\n")).toBe(
      false,
    );
    expect(isAllowedReleaseUrl("https://github.com/P3nnyS/clipper/releases/tag\\v1.0.0")).toBe(
      false,
    );
  });

  it("appends cache-busting query params for overwritten media paths", () => {
    const path = "E:\\Clipper\\clips\\match.mp4";
    expect(appendMediaVersion("asset://localhost/match.mp4", path, {})).toBe(
      "asset://localhost/match.mp4",
    );
    expect(appendMediaVersion("asset://localhost/match.mp4", path, { [path]: 12345 })).toBe(
      "asset://localhost/match.mp4?v=12345",
    );
    expect(
      appendMediaVersion("asset://localhost/match.mp4?t=1", path, { [path]: 999 }),
    ).toBe("asset://localhost/match.mp4?t=1&v=999");
  });

  it("keeps privacy-first opt-in defaults disabled in preview snapshot", () => {
    expect(BROWSER_PREVIEW_SNAPSHOT.settings.checkUpdatesOnStartup).toBe(false);
    expect(BROWSER_PREVIEW_SNAPSHOT.settings.cloudBackup.enabled).toBe(false);
    expect(BROWSER_PREVIEW_SNAPSHOT.settings.cloudBackup.includeGifs).toBe(true);
    expect(BROWSER_PREVIEW_SNAPSHOT.settings.perAppAudioEnabled).toBe(false);
    expect(BROWSER_PREVIEW_SNAPSHOT.settings.videoCodec).toBe("h264");
    expect(BROWSER_PREVIEW_SNAPSHOT.settings.language).toBe("en");
  });
});
