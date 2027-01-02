import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  DEFAULT_LANGUAGE,
  SUPPORTED_LANGUAGES,
  formatPercent,
  isRtlLanguage,
  normalizeLanguage,
  translate,
  type TranslationKey,
} from "./i18n";

const LOCALES_DIR = path.resolve(process.cwd(), "src/locales");

function extractPlaceholders(template: string): string[] {
  const matches = template.match(/\{[a-zA-Z0-9_]+\}/g) ?? [];
  return [...new Set(matches)].sort();
}

describe("i18n locale parity (22 languages)", () => {
  const en = JSON.parse(
    readFileSync(path.join(LOCALES_DIR, "en.json"), "utf8"),
  ) as Record<string, string>;
  const enKeys = Object.keys(en).sort();

  it("ships JSON files for every supported language code", () => {
    const files = readdirSync(LOCALES_DIR)
      .filter((f) => f.endsWith(".json"))
      .map((f) => f.replace(/\.json$/, ""))
      .sort();
    const expected = SUPPORTED_LANGUAGES.map((l) => l.code).sort();
    expect(files).toEqual(expected);
    expect(files.length).toBe(22);
  });

  it("matches en.json keys, non-empty values, and {placeholders} across all 22 locales", () => {
    for (const lang of SUPPORTED_LANGUAGES) {
      const dict = JSON.parse(
        readFileSync(path.join(LOCALES_DIR, `${lang.code}.json`), "utf8"),
      ) as Record<string, string>;
      expect(Object.keys(dict).sort(), `keys mismatch for ${lang.code}`).toEqual(enKeys);

      for (const key of enKeys) {
        const val = dict[key];
        expect(typeof val, `${lang.code}:${key} should be string`).toBe("string");
        expect(val.trim().length, `${lang.code}:${key} should be non-empty`).toBeGreaterThan(0);
        expect(
          extractPlaceholders(val),
          `placeholders mismatch for ${lang.code}:${key}`,
        ).toEqual(extractPlaceholders(en[key]));
      }
    }
  });

  it("normalizes unknown languages to en and detects RTL for Arabic", () => {
    expect(normalizeLanguage("tr")).toBe("tr");
    expect(normalizeLanguage("pt-BR")).toBe("pt-BR");
    expect(normalizeLanguage("xx-ZZ")).toBe(DEFAULT_LANGUAGE);
    expect(normalizeLanguage(undefined)).toBe(DEFAULT_LANGUAGE);
    expect(isRtlLanguage("ar")).toBe(true);
    expect(isRtlLanguage("en")).toBe(false);
    expect(isRtlLanguage("tr")).toBe(false);
  });

  it("interpolates variables and formats localized percentages", () => {
    expect(
      translate("en", "updates.upToDate" as TranslationKey, { version: "v1.0.0" }),
    ).toBe("Up to date (v1.0.0)");
    expect(
      translate("tr", "updates.available" as TranslationKey, { version: "v1.0.0" }),
    ).toBe("Güncelleme mevcut: v1.0.0");
    expect(formatPercent(25, "en")).toContain("25");
    expect(formatPercent(130, "tr")).toContain("130");
  });
});
