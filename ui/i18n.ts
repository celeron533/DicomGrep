import { en, type MessageKey } from "./locales/en";
import { zhCN } from "./locales/zh-CN";

export type LanguagePreference = "system" | "en" | "zh-CN";
export type Locale = "en" | "zh-CN";

export function resolveLocale(preference: LanguagePreference, systemLanguage: string): Locale {
  if (preference !== "system") return preference;
  const language = systemLanguage.toLowerCase();
  return language === "zh" || language.startsWith("zh-cn") || language.startsWith("zh-hans") || language.startsWith("zh-sg")
    ? "zh-CN" : "en";
}

export function translate(locale: Locale, key: MessageKey, values: Record<string, string | number> = {}): string {
  const messages: Record<MessageKey, string> = locale === "zh-CN" ? zhCN : en;
  return messages[key].replace(/\{(\w+)\}/g, (placeholder, name: string) => String(values[name] ?? placeholder));
}
