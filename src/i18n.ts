import { createContext, createElement, useCallback, useContext, useLayoutEffect, useMemo, type ReactNode } from "react";

import en from "./locales/en.json";
import es from "./locales/es.json";
import ptBR from "./locales/pt-BR.json";
import de from "./locales/de.json";
import ko from "./locales/ko.json";
import ar from "./locales/ar.json";
import fr from "./locales/fr.json";
import id from "./locales/id.json";
import pl from "./locales/pl.json";
import tl from "./locales/tl.json";
import th from "./locales/th.json";
import tr from "./locales/tr.json";
import zhCN from "./locales/zh-CN.json";
import zhTW from "./locales/zh-TW.json";
import it from "./locales/it.json";
import ru from "./locales/ru.json";
import ja from "./locales/ja.json";
import nl from "./locales/nl.json";
import vi from "./locales/vi.json";
import ro from "./locales/ro.json";
import el from "./locales/el.json";
import bg from "./locales/bg.json";

export const DEFAULT_LANGUAGE = "en" as const;

export interface LanguageOption {
  code: string;
  endonym: string;
  rtl?: boolean;
}

export const SUPPORTED_LANGUAGES: readonly LanguageOption[] = [
  { code: "en", endonym: "English (US)" },
  { code: "es", endonym: "Español" },
  { code: "pt-BR", endonym: "Português (Brasil)" },
  { code: "de", endonym: "Deutsch" },
  { code: "ko", endonym: "한국어" },
  { code: "ar", endonym: "العربية", rtl: true },
  { code: "fr", endonym: "Français" },
  { code: "id", endonym: "Bahasa Indonesia" },
  { code: "pl", endonym: "Polski" },
  { code: "tl", endonym: "Tagalog" },
  { code: "th", endonym: "ไทย" },
  { code: "tr", endonym: "Türkçe" },
  { code: "zh-CN", endonym: "简体中文" },
  { code: "zh-TW", endonym: "繁體中文" },
  { code: "it", endonym: "Italiano" },
  { code: "ru", endonym: "Русский" },
  { code: "ja", endonym: "日本語" },
  { code: "nl", endonym: "Nederlands" },
  { code: "vi", endonym: "Tiếng Việt" },
  { code: "ro", endonym: "Română" },
  { code: "el", endonym: "Ελληνικά" },
  { code: "bg", endonym: "Български" },
] as const;

export type TranslationKey = keyof typeof en;
export type TranslationDict = Partial<Record<TranslationKey, string>>;

const LOCALES: Record<string, TranslationDict> = {
  en,
  es,
  "pt-BR": ptBR,
  de,
  ko,
  ar,
  fr,
  id,
  pl,
  tl,
  th,
  tr,
  "zh-CN": zhCN,
  "zh-TW": zhTW,
  it,
  ru,
  ja,
  nl,
  vi,
  ro,
  el,
  bg,
};

export function normalizeLanguage(code?: string | null): string {
  if (!code) {
    return DEFAULT_LANGUAGE;
  }
  return Object.prototype.hasOwnProperty.call(LOCALES, code) ? code : DEFAULT_LANGUAGE;
}

export function isRtlLanguage(code: string): boolean {
  return normalizeLanguage(code) === "ar";
}

export function applyDocumentLocale(code: string): void {
  if (typeof document === "undefined") {
    return;
  }
  const normalized = normalizeLanguage(code);
  document.documentElement.lang = normalized;
  document.documentElement.dir = isRtlLanguage(normalized) ? "rtl" : "ltr";
}

export function translate(
  lang: string,
  key: TranslationKey,
  vars?: Record<string, string | number>,
): string {
  const normalized = normalizeLanguage(lang);
  const dict = LOCALES[normalized] ?? en;
  let template = dict[key] ?? en[key] ?? key;
  if (vars) {
    for (const [varName, value] of Object.entries(vars)) {
      template = template.replaceAll(`{${varName}}`, String(value));
    }
  }
  return template;
}

export function formatPercent(percentInt: number, lang: string): string {
  const normalized = normalizeLanguage(lang);
  try {
    return new Intl.NumberFormat(normalized, {
      style: "percent",
      maximumFractionDigits: 0,
    }).format(percentInt / 100);
  } catch {
    return `${percentInt}%`;
  }
}

export interface I18nContextValue {
  lang: string;
  isRtl: boolean;
  t: (key: TranslationKey, vars?: Record<string, string | number>) => string;
  fmtPct: (percentInt: number) => string;
}

const I18nContext = createContext<I18nContextValue>({
  lang: DEFAULT_LANGUAGE,
  isRtl: false,
  t: (key, vars) => translate(DEFAULT_LANGUAGE, key, vars),
  fmtPct: (pct) => formatPercent(pct, DEFAULT_LANGUAGE),
});

interface I18nProviderProps {
  language: string;
  children: ReactNode;
}

export function I18nProvider({ language, children }: I18nProviderProps) {
  const lang = normalizeLanguage(language);

  useLayoutEffect(() => {
    applyDocumentLocale(lang);
  }, [lang]);

  const t = useCallback(
    (key: TranslationKey, vars?: Record<string, string | number>) => translate(lang, key, vars),
    [lang],
  );

  const fmtPct = useCallback((percentInt: number) => formatPercent(percentInt, lang), [lang]);

  const value = useMemo<I18nContextValue>(
    () => ({ lang, isRtl: isRtlLanguage(lang), t, fmtPct }),
    [lang, t, fmtPct],
  );

  return createElement(I18nContext.Provider, { value }, children);
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext);
}
