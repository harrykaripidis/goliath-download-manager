import {
  useEffect,
  useRef,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";
import {
  Check,
  Clipboard,
  FileCog,
  FolderDown,
  FolderTree,
  Gauge,
  ListFilter,
  Palette,
  Plus,
  Power,
  RotateCcw,
  Trash2,
  TriangleAlert,
  Zap,
  type LucideIcon,
} from "lucide-react";
import { useI18n, type TranslationKey } from "../i18n";
import { CATEGORIES } from "../lib/categories";
import { clamp, formatBandwidth, formatSpeed } from "../lib/format";
import type {
  AccentColor,
  AppInfo,
  Category,
  CategoryRule,
  Language,
  Settings,
  SettingsPatch,
  Theme,
} from "../lib/types";
import { CategoryTile } from "../components/CategoryIcon";
import { Switch, Segmented } from "../components/Switch";

// Values are kilobits per second (matching settings.globalSpeedLimitKbps and the
// backend's `kbps * 1024 / 8` bytes/sec conversion).
const SPEED_PRESETS = [1024, 2048, 5120, 10240, 20480, 51200];

const ACCENT_OPTIONS: Array<{ value: AccentColor; labelKey: TranslationKey; swatch: string }> = [
  { value: "blue", labelKey: "settings.accentColor.blue", swatch: "#4f7cff" },
  { value: "cyan", labelKey: "settings.accentColor.cyan", swatch: "#0891b2" },
  { value: "violet", labelKey: "settings.accentColor.violet", swatch: "#7c3aed" },
  { value: "emerald", labelKey: "settings.accentColor.emerald", swatch: "#059669" },
  { value: "amber", labelKey: "settings.accentColor.amber", swatch: "#d97706" },
  { value: "rose", labelKey: "settings.accentColor.rose", swatch: "#e11d48" },
  {
    value: "monochrome",
    labelKey: "settings.accentColor.monochrome",
    swatch: "linear-gradient(135deg, #94a3b8 0 50%, #334155 50% 100%)",
  },
];

const FALLBACK_MANIFEST_URL =
  "https://github.com/harrykaripidis/goliath-download-manager/releases/latest/download/latest.json";

function newRuleId(): string {
  try {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") return crypto.randomUUID();
  } catch {
    /* ignore */
  }
  return `rule-${Date.now()}-${Math.floor(Math.random() * 1_000_000)}`;
}

export interface SettingsViewProps {
  settings: Settings;
  appInfo: AppInfo | null;
  onSave: (patch: SettingsPatch) => Promise<void>;
  onPickFolder: () => Promise<void>;
}

function SettingsCard({
  icon: Icon,
  title,
  aside,
  children,
}: {
  icon: LucideIcon;
  title: string;
  aside?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="card settings-card">
      <header className="settings-card-head">
        <span className="section-icon" aria-hidden="true">
          <Icon size={18} />
        </span>
        <h2>{title}</h2>
        {aside ? <span className="settings-card-aside">{aside}</span> : null}
      </header>
      <div className="settings-card-body">{children}</div>
    </section>
  );
}

function SettingRow({
  label,
  hint,
  htmlFor,
  control,
  disabled = false,
}: {
  label: string;
  hint?: string;
  htmlFor?: string;
  control: ReactNode;
  disabled?: boolean;
}) {
  return (
    <div className={`setting-row${disabled ? " is-disabled" : ""}`}>
      <div className="setting-text">
        {htmlFor ? (
          <label className="setting-label" htmlFor={htmlFor}>
            {label}
          </label>
        ) : (
          <span className="setting-label">{label}</span>
        )}
        {hint ? <p className="setting-hint">{hint}</p> : null}
      </div>
      <div className="setting-control">{control}</div>
    </div>
  );
}

function CommitInput({
  id,
  value,
  onCommit,
  placeholder,
  disabled = false,
  mono = false,
  validate,
  invalidHint,
  ariaLabel,
}: {
  id?: string;
  value: string;
  onCommit: (next: string) => void;
  placeholder?: string;
  disabled?: boolean;
  mono?: boolean;
  validate?: (next: string) => boolean;
  invalidHint?: string;
  ariaLabel?: string;
}) {
  const [draft, setDraft] = useState(value);
  const [invalid, setInvalid] = useState(false);

  useEffect(() => {
    setDraft(value);
    setInvalid(false);
  }, [value]);

  const tryCommit = () => {
    const next = draft.trim();
    if (next === value.trim()) {
      setDraft(value);
      setInvalid(false);
      return;
    }
    if (validate && !validate(next)) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    onCommit(next);
  };

  return (
    <>
      <input
        id={id}
        type="text"
        className={`input${mono ? " is-mono" : ""}${invalid ? " is-invalid" : ""}`}
        value={draft}
        placeholder={placeholder}
        disabled={disabled}
        aria-label={ariaLabel}
        aria-invalid={invalid || undefined}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => {
          setDraft(e.target.value);
          if (invalid) setInvalid(false);
        }}
        onBlur={tryCommit}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            tryCommit();
            (e.target as HTMLInputElement).blur();
          } else if (e.key === "Escape") {
            e.stopPropagation();
            setDraft(value);
            setInvalid(false);
            (e.target as HTMLInputElement).blur();
          }
        }}
      />
      {invalid && invalidHint ? <p className="field-hint is-error">{invalidHint}</p> : null}
    </>
  );
}

function StepperInput({
  value,
  min,
  max,
  step,
  decimals = 0,
  unit,
  onCommit,
  ariaLabel,
  id,
}: {
  value: number;
  min: number;
  max: number;
  step: number;
  decimals?: number;
  unit?: string;
  onCommit: (next: number) => void;
  ariaLabel: string;
  id?: string;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState(String(value));

  useEffect(() => {
    setDraft(String(value));
  }, [value]);

  const round = (n: number) => {
    const factor = 10 ** Math.max(0, decimals);
    return Math.round(n * factor) / factor;
  };

  const parsedDraft = (): number | null => {
    const normalized = draft.replace(",", ".").trim();
    if (normalized === "") return null;
    const n = Number(normalized);
    return Number.isFinite(n) ? n : null;
  };

  const applyValue = (raw: number, syncDraft: boolean) => {
    const next = round(clamp(raw, min, max));
    if (syncDraft) setDraft(String(next));
    if (next !== value) onCommit(next);
  };

  const stepBy = (direction: 1 | -1) => {
    const base = parsedDraft() ?? value;
    const next = round(clamp(base + direction * step, min, max));
    setDraft(String(next));
    if (next !== value) onCommit(next);
  };

  return (
    <div className="stepper">
      <button
        type="button"
        className="stepper-btn"
        aria-label={`${t("common.decrease")} ${ariaLabel}`}
        title={t("common.decrease")}
        onClick={() => stepBy(-1)}
        disabled={value <= min}
      >
        −
      </button>
      <div className="stepper-field">
        <input
          id={id}
          type="number"
          className="stepper-input"
          inputMode="decimal"
          value={draft}
          min={min}
          max={max}
          step={step}
          aria-label={ariaLabel}
          onChange={(e) => {
            const raw = e.target.value;
            setDraft(raw);
            const n = Number(raw.replace(",", "."));
            if (raw.trim() !== "" && Number.isFinite(n) && n >= min && n <= max) {
              const next = round(n);
              if (next !== value) onCommit(next);
            }
          }}
          onBlur={() => {
            const n = parsedDraft();
            if (n == null) {
              setDraft(String(value));
              return;
            }
            applyValue(n, true);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              (e.target as HTMLInputElement).blur();
            } else if (e.key === "Escape") {
              e.stopPropagation();
              setDraft(String(value));
              (e.target as HTMLInputElement).blur();
            }
          }}
        />
        {unit ? <span className="stepper-unit">{unit}</span> : null}
      </div>
      <button
        type="button"
        className="stepper-btn"
        aria-label={`${t("common.increase")} ${ariaLabel}`}
        title={t("common.increase")}
        onClick={() => stepBy(1)}
        disabled={value >= max}
      >
        +
      </button>
    </div>
  );
}

export function SettingsView({ settings, appInfo, onSave, onPickFolder }: SettingsViewProps) {
  const { t } = useI18n();
  const [saveState, setSaveState] = useState<"idle" | "saving" | "saved">("idle");
  const savedTimer = useRef<number | null>(null);
  const lastLimit = useRef(2048);
  const [newPattern, setNewPattern] = useState("");
  const [newCategory, setNewCategory] = useState<Category>("other");
  const [ruleError, setRuleError] = useState<string | null>(null);
  const [picking, setPicking] = useState(false);

  useEffect(() => {
    return () => {
      if (savedTimer.current != null) window.clearTimeout(savedTimer.current);
    };
  }, []);

  if (settings.globalSpeedLimitKbps > 0) lastLimit.current = settings.globalSpeedLimitKbps;

  const commit = async (patch: SettingsPatch) => {
    setSaveState("saving");
    if (savedTimer.current != null) window.clearTimeout(savedTimer.current);
    try {
      await onSave(patch);
      setSaveState("saved");
      savedTimer.current = window.setTimeout(() => setSaveState("idle"), 2200);
    } catch {
      setSaveState("idle");
    }
  };

  const handlePickFolder = async () => {
    if (picking) return;
    setPicking(true);
    try {
      await onPickFolder();
    } finally {
      setPicking(false);
    }
  };

  const rules = settings.customRules;
  const defaultManifest = appInfo?.updateManifestUrl || FALLBACK_MANIFEST_URL;
  const limitKbps = settings.globalSpeedLimitKbps;
  const unlimited = limitKbps === 0;

  const addRule = (e: FormEvent) => {
    e.preventDefault();
    const pattern = newPattern.trim();
    if (!pattern) {
      setRuleError(t("settings.rules.patternRequired"));
      return;
    }
    const rule: CategoryRule = { id: newRuleId(), pattern, category: newCategory, enabled: true };
    setNewPattern("");
    setRuleError(null);
    void commit({ customRules: [...rules, rule] });
  };

  const updateRule = (id: string, patch: Partial<CategoryRule>) => {
    void commit({ customRules: rules.map((r) => (r.id === id ? { ...r, ...patch } : r)) });
  };

  const deleteRule = (id: string) => {
    void commit({ customRules: rules.filter((r) => r.id !== id) });
  };

  return (
    <div className="view settings-view">
      <header className="view-head">
        <div className="view-head-text">
          <h1 className="view-title">{t("settings.title")}</h1>
          <p className="view-sub">{t("settings.subtitle")}</p>
        </div>
        <div className="view-head-actions">
          <span
            className={`save-chip${saveState === "saving" ? " is-saving" : saveState === "saved" ? " is-saved" : ""}`}
            aria-live="polite"
          >
            {saveState === "saved" ? <Check size={14} aria-hidden="true" /> : null}
            {saveState === "saving"
              ? t("settings.saving")
              : saveState === "saved"
                ? t("settings.saved")
                : ""}
          </span>
        </div>
      </header>

      <div className="settings-stack">
        {/* Appearance */}
        <SettingsCard icon={Palette} title={t("settings.section.appearance")}>
          <SettingRow
            label={t("settings.language.label")}
            hint={t("settings.language.hint")}
            control={
              <Segmented<Language>
                value={settings.language}
                onChange={(value) => void commit({ language: value })}
                ariaLabel={t("titlebar.languageAria")}
                options={[
                  { value: "en", label: t("settings.language.en") },
                  { value: "el", label: t("settings.language.el") },
                ]}
              />
            }
          />
          <SettingRow
            label={t("settings.themeStyle.label")}
            hint={t("settings.themeStyle.hint")}
            control={
              <Segmented<"default" | "minimalistic">
                value={settings.minimalistic ? "minimalistic" : "default"}
                onChange={(value) => void commit({ minimalistic: value === "minimalistic" })}
                ariaLabel={t("settings.themeStyle.label")}
                options={[
                  { value: "default", label: t("settings.themeStyle.default") },
                  { value: "minimalistic", label: t("settings.themeStyle.minimalistic") },
                ]}
              />
            }
          />
          <SettingRow
            label={t("settings.theme.label")}
            hint={t("settings.theme.hint")}
            control={
              <Segmented<Theme>
                value={settings.theme}
                onChange={(value) => void commit({ theme: value })}
                ariaLabel={t("settings.theme.label")}
                options={[
                  { value: "dark", label: t("settings.theme.dark") },
                  { value: "light", label: t("settings.theme.light") },
                ]}
              />
            }
          />
          <SettingRow
            label={t("settings.accentColor.label")}
            hint={t("settings.accentColor.hint")}
            control={
              <div
                className="accent-picker"
                role="group"
                aria-label={t("settings.accentColor.label")}
              >
                {ACCENT_OPTIONS.map((opt) => {
                  const active = settings.accentColor === opt.value;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      className={`accent-option${active ? " is-active" : ""}`}
                      aria-pressed={active}
                      aria-label={t(opt.labelKey)}
                      title={t(opt.labelKey)}
                      onClick={() => {
                        if (!active) void commit({ accentColor: opt.value });
                      }}
                    >
                      <span
                        className="accent-swatch"
                        style={{ background: opt.swatch }}
                        aria-hidden="true"
                      />
                      <span>{t(opt.labelKey)}</span>
                    </button>
                  );
                })}
              </div>
            }
          />
        </SettingsCard>

        {/* Downloads */}
        <SettingsCard icon={FolderDown} title={t("settings.section.downloads")}>
          <SettingRow
            label={t("settings.downloadDir.label")}
            hint={t("settings.downloadDir.hint")}
            htmlFor="setting-download-dir"
            control={
              <div className="input-group">
                <CommitInput
                  id="setting-download-dir"
                  value={settings.downloadDir}
                  onCommit={(next) => {
                    if (next) void commit({ downloadDir: next });
                  }}
                  placeholder={t("settings.downloadDir.placeholder")}
                  mono
                  validate={(v) => v.length > 0}
                />
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={() => void handlePickFolder()}
                  disabled={picking}
                >
                  {t("settings.downloadDir.browse")}
                </button>
              </div>
            }
          />
          <SettingRow
            label={t("settings.organize.label")}
            hint={t("settings.organize.hint")}
            control={
              <Switch
                checked={settings.organizeByCategory}
                onChange={(v) => void commit({ organizeByCategory: v })}
                label={t("settings.organize.label")}
              />
            }
          />
        </SettingsCard>

        {/* Category folders */}
        <SettingsCard icon={FolderTree} title={t("settings.section.folders")}>
          <p className="settings-intro">{t("settings.folders.hint")}</p>
          <div className="folder-grid">
            {CATEGORIES.map((category) => {
              const label = t("settings.folders.label", { category: t(`categories.${category}`) });
              const inputId = `folder-${category}`;
              return (
                <div key={category} className="folder-field">
                  <label className="folder-label" htmlFor={inputId}>
                    <CategoryTile category={category} size="xs" />
                    <span>{t(`categories.${category}`)}</span>
                  </label>
                  <CommitInput
                    id={inputId}
                    value={settings.categoryFolders[category] ?? ""}
                    ariaLabel={label}
                    onCommit={(next) => void commit({ categoryFolders: { ...settings.categoryFolders, [category]: next } })}
                    mono
                  />
                </div>
              );
            })}
          </div>
        </SettingsCard>

        {/* Queue & performance */}
        <SettingsCard icon={Gauge} title={t("settings.section.queue")}>
          <SettingRow
            label={t("settings.maxConcurrent.label")}
            hint={t("settings.maxConcurrent.hint")}
            htmlFor="setting-max-concurrent"
            control={
              <StepperInput
                id="setting-max-concurrent"
                value={settings.maxConcurrentDownloads}
                min={1}
                max={8}
                step={1}
                ariaLabel={t("settings.maxConcurrent.label")}
                onCommit={(next) => void commit({ maxConcurrentDownloads: next })}
              />
            }
          />
          <SettingRow
            label={t("settings.connections.label")}
            hint={t("settings.connections.hint")}
            htmlFor="setting-connections"
            control={
              <StepperInput
                id="setting-connections"
                value={settings.connectionsPerDownload}
                min={1}
                max={32}
                step={1}
                ariaLabel={t("settings.connections.label")}
                onCommit={(next) => void commit({ connectionsPerDownload: next })}
              />
            }
          />
          <SettingRow
            label={t("settings.minSegment.label")}
            hint={t("settings.minSegment.hint")}
            htmlFor="setting-min-segment"
            control={
              <StepperInput
                id="setting-min-segment"
                value={settings.minSegmentSizeMb}
                min={0.25}
                max={64}
                step={0.25}
                decimals={2}
                unit={t("settings.minSegment.unit")}
                ariaLabel={t("settings.minSegment.label")}
                onCommit={(next) => void commit({ minSegmentSizeMb: next })}
              />
            }
          />
        </SettingsCard>

        {/* Bandwidth */}
        <SettingsCard icon={Zap} title={t("settings.section.bandwidth")}>
          <SettingRow
            label={t("settings.speedLimit.label")}
            hint={t("settings.speedLimit.hint")}
            control={
              <div className="switch-with-label">
                <span className="switch-side-label">{t("settings.speedLimit.unlimited")}</span>
                <Switch
                  checked={unlimited}
                  onChange={(checked) => {
                    if (checked) void commit({ globalSpeedLimitKbps: 0 });
                    else void commit({ globalSpeedLimitKbps: lastLimit.current || 2048 });
                  }}
                  label={t("settings.speedLimit.unlimited")}
                />
              </div>
            }
          />
          {!unlimited ? (
            <div className="speed-limit-panel">
              <div className="speed-presets" role="group" aria-label={t("settings.speedLimit.presets")}>
                {SPEED_PRESETS.map((preset) => {
                  const active = limitKbps === preset;
                  return (
                    <button
                      key={preset}
                      type="button"
                      className={`preset-chip${active ? " is-active" : ""}`}
                      aria-pressed={active}
                      title={t("settings.speedLimit.effective", {
                        speed: formatSpeed((preset * 1024) / 8),
                      })}
                      onClick={() => void commit({ globalSpeedLimitKbps: preset })}
                    >
                      {formatBandwidth(preset)}
                    </button>
                  );
                })}
              </div>
              <div className="speed-custom">
                <label className="speed-custom-label" htmlFor="setting-speed-limit">
                  {t("settings.speedLimit.custom")}
                </label>
                <StepperInput
                  id="setting-speed-limit"
                  value={limitKbps}
                  min={64}
                  max={1_048_576}
                  step={64}
                  unit={t("units.kbps")}
                  ariaLabel={t("settings.speedLimit.inputLabel")}
                  onCommit={(next) => void commit({ globalSpeedLimitKbps: Math.max(64, Math.round(next)) })}
                />
              </div>
              <p className="setting-hint speed-effective">
                {t("settings.speedLimit.effective", { speed: formatSpeed((limitKbps * 1024) / 8) })}
              </p>
            </div>
          ) : null}
        </SettingsCard>

        {/* Integrations */}
        <SettingsCard icon={Clipboard} title={t("settings.section.integrations")}>
          <SettingRow
            label={t("settings.clipboardMonitor.label")}
            hint={t("settings.clipboardMonitor.hint")}
            control={
              <Switch
                checked={settings.clipboardMonitorEnabled}
                onChange={(v) =>
                  void commit(
                    v
                      ? { clipboardMonitorEnabled: true }
                      : { clipboardMonitorEnabled: false, clipboardAutoDownload: false },
                  )
                }
                label={t("settings.clipboardMonitor.label")}
              />
            }
          />
          <SettingRow
            label={t("settings.clipboardAuto.label")}
            hint={t("settings.clipboardAuto.hint")}
            disabled={!settings.clipboardMonitorEnabled}
            control={
              <Switch
                checked={settings.clipboardAutoDownload}
                onChange={(v) => void commit({ clipboardAutoDownload: v })}
                label={t("settings.clipboardAuto.label")}
                disabled={!settings.clipboardMonitorEnabled}
              />
            }
          />
          <SettingRow
            label={t("settings.browserCapture.label")}
            hint={t("settings.browserCapture.hint")}
            control={
              <Switch
                checked={settings.browserCaptureEnabled}
                onChange={(v) => void commit({ browserCaptureEnabled: v })}
                label={t("settings.browserCapture.label")}
              />
            }
          />
          <SettingRow
            label={t("settings.browserAutoStart.label")}
            hint={t("settings.browserAutoStart.hint")}
            disabled={!settings.browserCaptureEnabled}
            control={
              <Switch
                checked={settings.browserCaptureAutoStart}
                onChange={(v) => void commit({ browserCaptureAutoStart: v })}
                label={t("settings.browserAutoStart.label")}
                disabled={!settings.browserCaptureEnabled}
              />
            }
          />
        </SettingsCard>

        {/* Startup & window */}
        <SettingsCard icon={Power} title={t("settings.section.startup")}>
          <SettingRow
            label={t("settings.launchAtStartup.label")}
            hint={t("settings.launchAtStartup.hint")}
            control={
              <Switch
                checked={settings.launchAtStartup}
                onChange={(v) => void commit({ launchAtStartup: v })}
                label={t("settings.launchAtStartup.label")}
              />
            }
          />
          <SettingRow
            label={t("settings.closeToTray.label")}
            hint={t("settings.closeToTray.hint")}
            control={
              <Switch
                checked={settings.closeToTray}
                onChange={(v) => void commit({ closeToTray: v })}
                label={t("settings.closeToTray.label")}
              />
            }
          />
          <SettingRow
            label={t("settings.startMinimized.label")}
            hint={t("settings.startMinimized.hint")}
            control={
              <Switch
                checked={settings.startMinimized}
                onChange={(v) => void commit({ startMinimized: v })}
                label={t("settings.startMinimized.label")}
              />
            }
          />
          <SettingRow
            label={t("settings.autoResume.label")}
            hint={t("settings.autoResume.hint")}
            control={
              <Switch
                checked={settings.autoResumeOnStartup}
                onChange={(v) => void commit({ autoResumeOnStartup: v })}
                label={t("settings.autoResume.label")}
              />
            }
          />
          <SettingRow
            label={t("settings.autoCheckUpdates.label")}
            hint={t("settings.autoCheckUpdates.hint")}
            control={
              <Switch
                checked={settings.autoCheckUpdates}
                onChange={(v) => void commit({ autoCheckUpdates: v })}
                label={t("settings.autoCheckUpdates.label")}
              />
            }
          />
        </SettingsCard>

        {/* Custom rules */}
        <SettingsCard
          icon={ListFilter}
          title={t("settings.section.rules")}
          aside={<span className="soft-chip">{t("settings.rules.count", { count: rules.length })}</span>}
        >
          <p className="settings-intro">{t("settings.rules.hint")}</p>

          <form className="rule-add" onSubmit={addRule}>
            <div className="rule-add-fields">
              <input
                type="text"
                className="input is-mono"
                value={newPattern}
                onChange={(e) => {
                  setNewPattern(e.target.value);
                  if (ruleError) setRuleError(null);
                }}
                placeholder={t("settings.rules.patternPlaceholder")}
                aria-label={t("settings.rules.newPatternAria")}
                spellCheck={false}
                autoComplete="off"
              />
              <div className="select-wrap">
                <select
                  className="select"
                  value={newCategory}
                  onChange={(e) => setNewCategory(e.target.value as Category)}
                  aria-label={t("settings.rules.newCategoryAria")}
                >
                  {CATEGORIES.map((c) => (
                    <option key={c} value={c}>
                      {t(`categories.${c}`)}
                    </option>
                  ))}
                </select>
              </div>
              <button type="submit" className="btn btn-primary">
                <Plus size={16} aria-hidden="true" />
                {t("settings.rules.add")}
              </button>
            </div>
            {ruleError ? (
              <p className="field-hint is-error" role="alert">
                <TriangleAlert size={13} aria-hidden="true" />
                {ruleError}
              </p>
            ) : null}
          </form>

          {rules.length === 0 ? (
            <div className="rules-empty">
              <ListFilter size={18} aria-hidden="true" />
              <span>{t("settings.rules.empty")}</span>
            </div>
          ) : (
            <ul className="rule-list">
              {rules.map((rule, index) => (
                <li key={rule.id} className={`rule-row${rule.enabled ? "" : " is-off"}`}>
                  <span className="rule-order" aria-hidden="true">
                    {index + 1}
                  </span>
                  <Switch
                    checked={rule.enabled}
                    onChange={(v) => updateRule(rule.id, { enabled: v })}
                    label={t("settings.rules.enabledAria", { pattern: rule.pattern })}
                  />
                  <code className="rule-pattern" title={rule.pattern}>
                    {rule.pattern}
                  </code>
                  <div className="select-wrap rule-cat">
                    <select
                      className="select select-sm"
                      value={rule.category}
                      aria-label={t("settings.rules.categoryLabel")}
                      onChange={(e) => updateRule(rule.id, { category: e.target.value as Category })}
                    >
                      {CATEGORIES.map((c) => (
                        <option key={c} value={c}>
                          {t(`categories.${c}`)}
                        </option>
                      ))}
                    </select>
                  </div>
                  <button
                    type="button"
                    className="icon-btn icon-btn-danger"
                    aria-label={t("settings.rules.delete")}
                    title={t("settings.rules.delete")}
                    onClick={() => deleteRule(rule.id)}
                  >
                    <Trash2 size={16} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          <p className="settings-footnote">{t("settings.rules.syntax")}</p>
        </SettingsCard>

        {/* Advanced */}
        <SettingsCard icon={FileCog} title={t("settings.section.advanced")}>
          <SettingRow
            label={t("settings.manifestUrl.label")}
            hint={t("settings.manifestUrl.hint")}
            htmlFor="setting-manifest-url"
            control={
              <div className="manifest-field">
                <div className="input-group">
                  <CommitInput
                    id="setting-manifest-url"
                    value={settings.updateManifestUrl}
                    placeholder={t("settings.manifestUrl.placeholder")}
                    mono
                    validate={(v) => v === "" || /^https:\/\/\S+$/i.test(v)}
                    invalidHint={t("settings.manifestUrl.invalid")}
                    onCommit={(next) => void commit({ updateManifestUrl: next })}
                  />
                  <button
                    type="button"
                    className="btn btn-secondary"
                    onClick={() => void commit({ updateManifestUrl: "" })}
                    disabled={settings.updateManifestUrl === ""}
                    title={t("settings.manifestUrl.reset")}
                  >
                    <RotateCcw size={15} aria-hidden="true" />
                    {t("common.reset")}
                  </button>
                </div>
                <p className="settings-footnote">
                  {t("settings.manifestUrl.defaultIs", { url: defaultManifest })}
                </p>
              </div>
            }
          />
        </SettingsCard>
      </div>
    </div>
  );
}
