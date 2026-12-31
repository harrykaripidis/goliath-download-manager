import { describe, expect, it } from "vitest";
import { en, el, interpolate, isPluralEntry, selectPlural, translate, type TranslationEntry } from "./index";

const enKeys = Object.keys(en).sort();
const elKeys = Object.keys(el).sort();

function placeholders(template: string): string[] {
  return Array.from(template.matchAll(/\{(\w+)\}/g))
    .map((m) => m[1])
    .sort();
}

function allForms(entry: TranslationEntry): string[] {
  if (typeof entry === "string") return [entry];
  return [entry.one, entry.other, ...(entry.zero ? [entry.zero] : [])];
}

describe("i18n dictionaries", () => {
  it("has identical key sets in English and Greek", () => {
    expect(elKeys).toEqual(enKeys);
    expect(enKeys.length).toBeGreaterThan(200);
  });

  it("has no empty values", () => {
    for (const [key, entry] of Object.entries(en) as Array<[string, TranslationEntry]>) {
      for (const form of allForms(entry)) {
        expect(form.trim().length, `en.${key} is empty`).toBeGreaterThan(0);
      }
    }
    for (const [key, entry] of Object.entries(el) as Array<[string, TranslationEntry]>) {
      for (const form of allForms(entry)) {
        expect(form.trim().length, `el.${key} is empty`).toBeGreaterThan(0);
      }
    }
  });

  it("uses the same plural shape for each key", () => {
    for (const key of enKeys as Array<keyof typeof en>) {
      const a = en[key] as TranslationEntry;
      const b = el[key] as TranslationEntry;
      expect(isPluralEntry(a), `plural mismatch for ${String(key)}`).toBe(isPluralEntry(b));
    }
  });

  it("keeps the same interpolation placeholders in both languages", () => {
    for (const key of enKeys as Array<keyof typeof en>) {
      const enEntry = en[key] as TranslationEntry;
      const elEntry = el[key] as TranslationEntry;
      if (isPluralEntry(enEntry) && isPluralEntry(elEntry)) {
        expect(placeholders(elEntry.one), `el.${String(key)}.one placeholders`).toEqual(placeholders(enEntry.one));
        expect(placeholders(elEntry.other), `el.${String(key)}.other placeholders`).toEqual(placeholders(enEntry.other));
      } else {
        expect(placeholders(elEntry as string), `el.${String(key)} placeholders`).toEqual(
          placeholders(enEntry as string),
        );
      }
    }
  });

  it("keeps the brand name untranslated in Greek", () => {
    expect(el["nav.newDownload"]).toContain("Νέα");
    expect(el["about.description"]).toContain("Goliath");
    expect(el["grabber.title"]).not.toEqual(en["grabber.title"]);
  });
});

describe("translate helpers", () => {
  it("interpolates named parameters", () => {
    expect(interpolate("Hello {name}, you have {count} items", { name: "Ada", count: 3 })).toBe(
      "Hello Ada, you have 3 items",
    );
    expect(interpolate("Missing {value} stays", {})).toBe("Missing {value} stays");
  });

  it("selects English plural forms", () => {
    const key = "downloads.subtitle.count" as const;
    expect(translate("en", key, { count: 1 })).toBe("1 download");
    expect(translate("en", key, { count: 0 })).toBe("0 downloads");
    expect(translate("en", key, { count: 5 })).toBe("5 downloads");
  });

  it("selects Greek plural forms", () => {
    expect(translate("el", "grabber.waiting", { count: 1 })).toBe("1 σύνδεσμος σε αναμονή");
    expect(translate("el", "grabber.waiting", { count: 4 })).toBe("4 σύνδεσμοι σε αναμονή");
    expect(translate("el", "downloads.subtitle.active", { count: 1 })).toBe("1 ενεργή");
    expect(translate("el", "downloads.subtitle.active", { count: 3 })).toBe("3 ενεργές");
  });

  it("uses zero form when provided", () => {
    expect(selectPlural({ zero: "none", one: "one", other: "many" }, "en", 0)).toBe("none");
    expect(selectPlural({ one: "one", other: "many" }, "en", 2)).toBe("many");
  });

  it("returns the key itself for unknown entries", () => {
    // @ts-expect-error deliberately unknown key
    expect(translate("en", "does.not.exist")).toBe("does.not.exist");
  });

  it("falls back to English when Greek is missing a key at runtime", () => {
    const elRecord = el as Record<string, TranslationEntry>;
    const original = elRecord["common.cancel"];
    delete elRecord["common.cancel"];
    try {
      expect(translate("el", "common.cancel")).toBe("Cancel");
    } finally {
      elRecord["common.cancel"] = original;
    }
  });
});
