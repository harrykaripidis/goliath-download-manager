import { useEffect, useState } from "react";
import { motion } from "motion/react";
import { Circle, Moon, Sun } from "lucide-react";
import { useI18n } from "../i18n";
import { formatSpeed } from "../lib/format";
import { windowControls } from "../lib/api";
import type { Language, Theme } from "../lib/types";
import { BrandMark, BrandWord } from "./Brand";

function MinimizeGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M2 6h8" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" />
    </svg>
  );
}

function MaximizeGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
      <rect x="2" y="2" width="8" height="8" rx="1.2" fill="none" stroke="currentColor" strokeWidth="1.3" />
    </svg>
  );
}

function RestoreGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true" fill="none">
      <rect x="2" y="4" width="6" height="6" rx="1" stroke="currentColor" strokeWidth="1.3" />
      <path
        d="M4 4V2.8c0-.44.36-.8.8-.8h4.4c.44 0 .8.36.8.8v4.4c0 .44-.36.8-.8.8H8"
        stroke="currentColor"
        strokeWidth="1.3"
      />
    </svg>
  );
}

function CloseGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M2.5 2.5l7 7M9.5 2.5l-7 7" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" />
    </svg>
  );
}

const LANG_OPTIONS: Array<{ value: Language; code: string }> = [
  { value: "en", code: "EN" },
  { value: "el", code: "ΕΛ" },
];

export interface TitlebarProps {
  totalSpeed: number;
  language: Language;
  theme: Theme;
  onLanguage: (language: Language) => void;
  onToggleTheme: () => void;
}

export function Titlebar({ totalSpeed, language, theme, onLanguage, onToggleTheme }: TitlebarProps) {
  const { t } = useI18n();
  const [maximized, setMaximized] = useState(false);
  const speedActive = totalSpeed > 0;

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void windowControls
      .onResized((isMax) => {
        if (!disposed) setMaximized(isMax);
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      });
    void windowControls
      .isMaximized()
      .then((isMax) => {
        if (!disposed) setMaximized(isMax);
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const next = theme === "dark" ? "light" : theme === "light" ? "minimalistic" : "dark";
  const themeLabel =
    next === "light"
      ? t("titlebar.themeToLight")
      : next === "minimalistic"
        ? t("titlebar.themeToMinimalistic")
        : t("titlebar.themeToDark");

  return (
    <header
      className="titlebar"
      data-tauri-drag-region
      onDoubleClick={(e) => {
        if ((e.target as HTMLElement).closest("button")) return;
        void windowControls.toggleMaximize();
      }}
    >
      <div className="titlebar-brand" data-tauri-drag-region>
        <span className="titlebar-logo-wrap" data-tauri-drag-region>
          <BrandMark size={26} className="titlebar-logo" />
        </span>
        <BrandWord className="titlebar-word" dragRegion />
        <span className="titlebar-sub" data-tauri-drag-region>
          {t("app.subtitle")}
        </span>
      </div>

      <div className="titlebar-spacer" data-tauri-drag-region />

      <div className="titlebar-actions">
        <div
          className={`speed-pill${speedActive ? " is-active" : ""}`}
          title={speedActive ? t("titlebar.speedLive") : t("titlebar.speedIdle")}
          aria-label={speedActive ? `${t("titlebar.speedLive")}: ${formatSpeed(totalSpeed)}` : t("titlebar.speedIdle")}
        >
          <span className="speed-pulse" aria-hidden="true" />
          <span className="speed-value">{speedActive ? formatSpeed(totalSpeed) : t("titlebar.speedIdle")}</span>
        </div>

        <div className="lang-switch" role="group" aria-label={t("titlebar.languageAria")}>
          {LANG_OPTIONS.map((opt) => {
            const active = opt.value === language;
            return (
              <button
                key={opt.value}
                type="button"
                className={`lang-btn${active ? " is-active" : ""}`}
                aria-pressed={active}
                title={t(opt.value === "en" ? "settings.language.en" : "settings.language.el")}
                onClick={() => {
                  if (!active) onLanguage(opt.value);
                }}
              >
                {active ? (
                  <motion.span
                    layoutId="lang-active-pill"
                    className="lang-active-pill"
                    transition={{ type: "spring", stiffness: 520, damping: 36 }}
                  />
                ) : null}
                <span className="lang-btn-label">{opt.code}</span>
              </button>
            );
          })}
        </div>

        <button
          type="button"
          className="title-btn"
          onClick={onToggleTheme}
          aria-label={themeLabel}
          title={themeLabel}
        >
          <motion.span
            key={theme}
            className="title-btn-icon"
            initial={{ rotate: -70, opacity: 0, scale: 0.6 }}
            animate={{ rotate: 0, opacity: 1, scale: 1 }}
            transition={{ type: "spring", stiffness: 380, damping: 22 }}
          >
            {theme === "dark" ? (
              <Sun size={17} />
            ) : theme === "light" ? (
              <Moon size={17} />
            ) : (
              <Circle size={17} />
            )}
          </motion.span>
        </button>

        <span className="titlebar-divider" aria-hidden="true" />

        <div className="window-controls">
          <button
            type="button"
            className="win-btn"
            aria-label={t("titlebar.minimize")}
            title={t("titlebar.minimize")}
            onClick={() => void windowControls.minimize()}
          >
            <MinimizeGlyph />
          </button>
          <button
            type="button"
            className="win-btn"
            aria-label={maximized ? t("titlebar.restore") : t("titlebar.maximize")}
            title={maximized ? t("titlebar.restore") : t("titlebar.maximize")}
            onClick={() => void windowControls.toggleMaximize()}
          >
            {maximized ? <RestoreGlyph /> : <MaximizeGlyph />}
          </button>
          <button
            type="button"
            className="win-btn win-btn-close"
            aria-label={t("titlebar.close")}
            title={t("titlebar.close")}
            onClick={() => void windowControls.close()}
          >
            <CloseGlyph />
          </button>
        </div>
      </div>
    </header>
  );
}
