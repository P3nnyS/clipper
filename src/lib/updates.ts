export const ALLOWED_RELEASE_URL_PREFIX = "https://github.com/P3nnyS/clipper/releases/";

export interface ParsedSemver {
  major: number;
  minor: number;
  patch: number;
  isPrerelease: boolean;
}

export function parseSemver(raw: string): ParsedSemver | null {
  const trimmed = raw.trim();
  const withoutPrefix =
    trimmed.startsWith("v") || trimmed.startsWith("V") ? trimmed.slice(1) : trimmed;
  if (!withoutPrefix) {
    return null;
  }

  const withoutBuild = withoutPrefix.split("+")[0] ?? withoutPrefix;
  const dashIdx = withoutBuild.indexOf("-");
  const core = dashIdx === -1 ? withoutBuild : withoutBuild.slice(0, dashIdx);
  const pre = dashIdx === -1 ? "" : withoutBuild.slice(dashIdx + 1);
  if (dashIdx !== -1 && !pre) {
    return null;
  }

  const parts = core.split(".");
  if (parts.length !== 3) {
    return null;
  }
  const nums: number[] = [];
  for (const part of parts) {
    if (!part || !/^\d+$/.test(part)) {
      return null;
    }
    const parsed = Number(part);
    if (!Number.isSafeInteger(parsed)) {
      return null;
    }
    nums.push(parsed);
  }

  return {
    major: nums[0],
    minor: nums[1],
    patch: nums[2],
    isPrerelease: dashIdx !== -1,
  };
}

export function isNewerVersion(current: string, latest: string): boolean {
  const cur = parseSemver(current);
  const lat = parseSemver(latest);
  if (!cur || !lat || lat.isPrerelease) {
    return false;
  }
  if (lat.major !== cur.major) return lat.major > cur.major;
  if (lat.minor !== cur.minor) return lat.minor > cur.minor;
  if (lat.patch !== cur.patch) return lat.patch > cur.patch;
  return cur.isPrerelease;
}

export function isAllowedReleaseUrl(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed || /[\s\\]/.test(trimmed)) {
    return false;
  }
  for (let i = 0; i < trimmed.length; i += 1) {
    if (trimmed.charCodeAt(i) < 0x20 || trimmed.charCodeAt(i) === 0x7f) {
      return false;
    }
  }
  return trimmed.startsWith(ALLOWED_RELEASE_URL_PREFIX);
}

/** Appends cache-bust query parameter when `mediaVersions[filePath]` is set (e.g. after overwrite). */
export function appendMediaVersion(
  assetUrl: string,
  filePath: string,
  mediaVersions: Record<string, number>,
): string {
  const version = mediaVersions[filePath];
  if (!assetUrl || !version) {
    return assetUrl;
  }
  const separator = assetUrl.includes("?") ? "&" : "?";
  return `${assetUrl}${separator}v=${version}`;
}
