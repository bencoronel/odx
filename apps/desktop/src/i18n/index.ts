import { createInstance } from "i18next";
import { initReactI18next } from "react-i18next";
import type en from "./locales/en.json";

export const languages = ["en", "es"] as const;
export type Language = typeof languages[number];
export const languageStorageKey = "odx.language";
// One chunk per locale; only the active one is downloaded.
const loaders: Record<Language, () => Promise<{ default: typeof en }>> = {
  en: () => import("./locales/en.json"),
  es: () => import("./locales/es.json"),
};

declare module "i18next" {
  interface CustomTypeOptions {
    defaultNS: "translation";
    resources: { translation: typeof en };
    returnNull: false;
  }
}

/** A stored choice wins; without one, the first supported system language (`es-ES` -> `es`), else English. */
export function resolveLanguage(stored: string | null, system: readonly string[] = []): Language {
  return [stored, ...system.map((tag) => tag.split("-")[0].toLowerCase())].find((tag): tag is Language => languages.includes(tag as Language)) ?? "en";
}

function initialLanguage(): Language {
  let stored: string | null = null;
  try { stored = localStorage.getItem(languageStorageKey); } catch { /* Storage can be unavailable. */ }
  return resolveLanguage(stored, typeof navigator === "undefined" ? [] : navigator.languages ?? []);
}

export const i18n = createInstance();

async function loadLanguage(language: Language) {
  if (!i18n.hasResourceBundle(language, "translation")) i18n.addResourceBundle(language, "translation", (await loaders[language]()).default);
}

// Startup awaits this before the first render, so translations are ready without Suspense.
export const i18nReady: Promise<unknown> = (async () => {
  const lng = initialLanguage();
  // No fallback language: en/es key parity is enforced by tests, so the active language is complete and a fallback would force loading a second file.
  await i18n.use(initReactI18next).init({
    resources: { [lng]: { translation: (await loaders[lng]()).default } },
    lng,
    supportedLngs: [...languages],
    fallbackLng: false,
    defaultNS: "translation",
    returnNull: false,
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
})();

export function currentLanguage(): Language {
  return i18n.resolvedLanguage === "es" ? "es" : "en";
}

function updateDocumentLanguage() {
  if (typeof document !== "undefined") document.documentElement.lang = currentLanguage();
}
i18n.on("languageChanged", updateDocumentLanguage);
updateDocumentLanguage();

export async function setLanguage(language: Language): Promise<void> {
  await loadLanguage(language); // Load before switching so the UI never shows raw keys.
  await i18n.changeLanguage(language);
  try { localStorage.setItem(languageStorageKey, language); } catch { /* Keep working without persistence. */ }
}
