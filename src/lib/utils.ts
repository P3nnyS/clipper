export function cn(...classes: Array<string | false | null | undefined>): string {
  return classes.filter(Boolean).join(" ");
}

export function formatUptime(startedAtUnixSecs: number, nowUnixSecs: number): string {
  const diff = Math.max(0, Math.floor(nowUnixSecs - startedAtUnixSecs));
  const hours = Math.floor(diff / 3600);
  const minutes = Math.floor((diff % 3600) / 60);
  const seconds = diff % 60;

  const hh = String(hours).padStart(2, "0");
  const mm = String(minutes).padStart(2, "0");
  const ss = String(seconds).padStart(2, "0");
  return `${hh}:${mm}:${ss}`;
}

export function formatDuration(totalSecs: number): string {
  const safe = Math.max(0, totalSecs);
  const mins = Math.floor(safe / 60);
  const secs = Math.floor(safe % 60);
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

export function formatTimePrecise(totalSecs: number): string {
  const safe = Math.max(0, totalSecs);
  const totalCentis = Math.floor(safe * 100 + 1e-6);
  const mins = Math.floor(totalCentis / 6000);
  const secs = Math.floor((totalCentis % 6000) / 100);
  const centis = totalCentis % 100;
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}.${String(centis).padStart(2, "0")}`;
}

export function formatClipDate(unixSecs: number, lang = "en"): string {
  if (!unixSecs) {
    return "—";
  }
  const date = new Date(unixSecs * 1000);
  try {
    return new Intl.DateTimeFormat(lang, {
      day: "2-digit",
      month: "short",
      hour: "2-digit",
      minute: "2-digit",
    }).format(date);
  } catch {
    return new Intl.DateTimeFormat("en", {
      day: "2-digit",
      month: "short",
      hour: "2-digit",
      minute: "2-digit",
    }).format(date);
  }
}

export function getShortPath(fullPath: string): string {
  const segments = fullPath.split(/[\\/]+/).filter(Boolean);
  if (segments.length <= 2) {
    return fullPath;
  }
  return `…\\${segments.slice(-2).join("\\")}`;
}

export function formatBytes(bytes: number): string {
  if (bytes <= 0) {
    return "0 MB";
  }
  const kb = bytes / 1024;
  if (kb < 1024) {
    return `${kb.toFixed(0)} KB`;
  }
  const mb = kb / 1024;
  return `${mb.toFixed(1)} MB`;
}
