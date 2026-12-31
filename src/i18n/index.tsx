import { createContext, useContext, useMemo, type ReactNode } from "react";
import { en, type EnDictionary, type PluralForms, type TranslationEntry } from "./en";
import { el } from "./el";
import type { Language } from "../lib/types";

export type { EnDictionary, PluralForms, TranslationEntry };
export { en, el };

export type TranslationKey = keyof EnDictionary;
export type TranslateParams = Record<string, string | number | undefined | null>;
export type TranslateFn = (key: TranslationKey, params?: TranslateParams) => string;

export const LANGUAGES: Language[] = ["en", "el"];

export const DICTIONARIES: Record<Language, Record<TranslationKey, TranslationEntry>> = {
  en,
  el,
};

const PLURAL_LOCALE: Record<Language, string> = { en: "en", el: "el" };
const pluralRulesCache = new Map<string, Intl.PluralRules>();

function pluralRulesFor(lang: Language): Intl.PluralRules | null {
  const locale = PLURAL_LOCALE[lang] ?? "en";
  if (typeof Intl === "undefined" || typeof Intl.PluralRules !== "function") return null;
  let rules = pluralRulesCache.get(locale);
  if (!rules) {
    rules = new Intl.PluralRules(locale);
    pluralRulesCache.set(locale, rules);
  }
  return rules;
}

export function isPluralEntry(entry: TranslationEntry): entry is PluralForms {
  return typeof entry === "object" && entry !== null;
}

/** Replace {name} placeholders; unknown placeholders are left untouched. */
export function interpolate(template: string, params?: TranslateParams): string {
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) => {
    const value = params[name];
    if (value === undefined || value === null) return match;
    return String(value);
  });
}

/** Pick the plural form for a count using Intl.PluralRules (en + el both use one/other). */
export function selectPlural(entry: PluralForms, lang: Language, count: number): string {
  // An explicit zero form wins for count 0, even in languages whose CLDR rules
  // fold zero into "other" (English and Greek both do).
  if (count === 0 && entry.zero) return entry.zero;
  const category = pluralRulesFor(lang)?.select(count) ?? (count === 1 ? "one" : "other");
  if (category === "one") return entry.one;
  if (category === "zero" && entry.zero) return entry.zero;
  return entry.other;
}

/** Framework-free translation function (used by the provider, tests and helpers). */
export function translate(lang: Language, key: TranslationKey, params?: TranslateParams): string {
  const dictionary = DICTIONARIES[lang] ?? DICTIONARIES.en;
  const entry: TranslationEntry | undefined = dictionary[key] ?? DICTIONARIES.en[key];
  if (entry === undefined) return String(key);
  if (isPluralEntry(entry)) {
    const raw = params?.count;
    const count = typeof raw === "number" ? raw : Number(raw ?? 0);
    return interpolate(selectPlural(entry, lang, Number.isFinite(count) ? count : 0), params);
  }
  return interpolate(entry, params);
}

export interface I18nContextValue {
  lang: Language;
  t: TranslateFn;
}

const fallbackValue: I18nContextValue = {
  lang: "en",
  t: (key, params) => translate("en", key, params),
};

const I18nContext = createContext<I18nContextValue>(fallbackValue);

export function I18nProvider({
  language,
  children,
}: {
  language: Language;
  children: ReactNode;
}) {
  const value = useMemo<I18nContextValue>(
    () => ({
      lang: language,
      t: (key, params) => translate(language, key, params),
    }),
    [language],
  );
  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext);
}
