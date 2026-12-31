import { useMemo, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  ArrowDownToLine,
  Clipboard,
  Globe,
  Inbox,
  Info,
  LoaderCircle,
  MousePointerClick,
  Search,
  Trash2,
  X,
  Zap,
  type LucideIcon,
} from "lucide-react";
import { useI18n } from "../i18n";
import { CATEGORIES, guessFilenameFromUrl, suggestCategory } from "../lib/categories";
import { formatBytes, formatRelativeTime, hostFromUrl } from "../lib/format";
import { normalizeUrl } from "../lib/urls";
import type { Category, GrabbedLink, Settings } from "../lib/types";
import { CategoryTile } from "../components/CategoryIcon";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { EmptyState } from "../components/EmptyState";
import { Segmented } from "../components/Switch";

type SourceFilter = "all" | "clipboard" | "browser";

const SOURCE_ICON: Record<GrabbedLink["source"], LucideIcon> = {
  clipboard: Clipboard,
  browser: Globe,
  "context-menu": MousePointerClick,
  manual: MousePointerClick,
};

function sourceLabelKey(source: GrabbedLink["source"]) {
  switch (source) {
    case "clipboard":
      return "source.clipboard" as const;
    case "browser":
      return "source.browser" as const;
    case "context-menu":
      return "source.contextMenu" as const;
    default:
      return "source.manual" as const;
  }
}

export interface LinkGrabberViewProps {
  links: GrabbedLink[];
  settings: Settings;
  onReadClipboard: () => Promise<void>;
  onDownload: (link: GrabbedLink, category: Category | null) => Promise<void>;
  onDismiss: (id: string) => Promise<void>;
  onClearAll: () => Promise<void>;
  onGoToSettings: () => void;
}

export function LinkGrabberView({
  links,
  settings,
  onReadClipboard,
  onDownload,
  onDismiss,
  onClearAll,
  onGoToSettings,
}: LinkGrabberViewProps) {
  const { t, lang } = useI18n();
  const locale = lang === "el" ? "el-GR" : "en-US";
  const [query, setQuery] = useState("");
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>("all");
  const [reading, setReading] = useState(false);
  const [choices, setChoices] = useState<Record<string, Category | "">>({});
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [dismissingId, setDismissingId] = useState<string | null>(null);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [clearingAll, setClearingAll] = useState(false);

  const banner = !settings.clipboardMonitorEnabled
    ? { tone: "warning", text: t("grabber.bannerOff"), icon: Info, showSettings: true }
    : settings.clipboardAutoDownload
      ? { tone: "accent", text: t("grabber.bannerAuto"), icon: Zap, showSettings: true }
      : { tone: "info", text: t("grabber.bannerOn"), icon: Clipboard, showSettings: false };

  const BannerIcon = banner.icon;

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return links.filter((link) => {
      if (sourceFilter === "clipboard" && link.source !== "clipboard") return false;
      if (sourceFilter === "browser" && !(link.source === "browser" || link.source === "context-menu")) return false;
      if (!q) return true;
      return `${link.filename ?? ""} ${link.url} ${link.pageUrl ?? ""}`.toLowerCase().includes(q);
    });
  }, [links, sourceFilter, query]);

  const handleRead = async () => {
    if (reading) return;
    setReading(true);
    try {
      await onReadClipboard();
    } finally {
      setReading(false);
    }
  };

  const handleDownload = async (link: GrabbedLink) => {
    if (downloadingId) return;
    setDownloadingId(link.id);
    try {
      const choice = choices[link.id];
      await onDownload(link, choice ? choice : null);
    } finally {
      setDownloadingId(null);
    }
  };

  const handleDismiss = async (link: GrabbedLink) => {
    if (dismissingId) return;
    setDismissingId(link.id);
    try {
      await onDismiss(link.id);
    } finally {
      setDismissingId(null);
    }
  };

  const handleClearAll = async () => {
    setClearingAll(true);
    try {
      await onClearAll();
      setConfirmOpen(false);
    } finally {
      setClearingAll(false);
    }
  };

  const filtersActive = sourceFilter !== "all" || query.trim().length > 0;

  return (
    <div className="view grabber-view">
      <header className="view-head">
        <div className="view-head-text">
          <h1 className="view-title">{t("grabber.title")}</h1>
          <p className="view-sub">{t("grabber.subtitle")}</p>
        </div>
        <div className="view-head-actions">
          <button type="button" className="btn btn-primary" onClick={() => void handleRead()} disabled={reading}>
            {reading ? (
              <LoaderCircle size={16} className="spin" aria-hidden="true" />
            ) : (
              <Clipboard size={16} aria-hidden="true" />
            )}
            {t("grabber.readClipboard")}
          </button>
          <button
            type="button"
            className="btn btn-ghost-danger"
            onClick={() => setConfirmOpen(true)}
            disabled={links.length === 0}
          >
            <Trash2 size={15} aria-hidden="true" />
            {t("grabber.clearAll")}
          </button>
        </div>
      </header>

      <div className={`info-banner tone-${banner.tone}`}>
        <span className="info-banner-icon" aria-hidden="true">
          <BannerIcon size={17} />
        </span>
        <p>{banner.text}</p>
        {banner.showSettings ? (
          <button type="button" className="btn btn-ghost btn-sm info-banner-action" onClick={onGoToSettings}>
            {t("grabber.openSettings")}
          </button>
        ) : null}
      </div>

      <div className="view-toolbar grabber-toolbar">
        <div className="search-box">
          <Search size={16} className="search-icon" aria-hidden="true" />
          <input
            type="search"
            className="search-input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("grabber.searchPlaceholder")}
            aria-label={t("grabber.searchPlaceholder")}
            spellCheck={false}
          />
          {query ? (
            <button
              type="button"
              className="search-clear"
              aria-label={t("common.clear")}
              title={t("common.clear")}
              onClick={() => setQuery("")}
            >
              <X size={14} />
            </button>
          ) : null}
        </div>
        <Segmented<SourceFilter>
          value={sourceFilter}
          onChange={setSourceFilter}
          ariaLabel={t("grabber.title")}
          options={[
            { value: "all", label: t("grabber.filterAll") },
            { value: "clipboard", label: t("grabber.filterClipboard") },
            { value: "browser", label: t("grabber.filterBrowser") },
          ]}
        />
        <div className="toolbar-spacer" />
        <span className="count-pill">
          <Inbox size={14} aria-hidden="true" />
          {t("grabber.waiting", { count: links.length })}
        </span>
      </div>

      {links.length === 0 ? (
        <div className="view-empty">
          <EmptyState icon={Inbox} title={t("grabber.emptyTitle")} body={t("grabber.emptyBody")} tone="cyan">
            <button type="button" className="btn btn-primary" onClick={() => void handleRead()} disabled={reading}>
              {reading ? (
                <LoaderCircle size={16} className="spin" aria-hidden="true" />
              ) : (
                <Clipboard size={16} aria-hidden="true" />
              )}
              {t("grabber.emptyCta")}
            </button>
          </EmptyState>
        </div>
      ) : visible.length === 0 ? (
        <div className="view-empty">
          <EmptyState icon={Search} title={t("grabber.emptyFilterTitle")} body={t("grabber.emptyFilterBody")} tone="violet">
            {filtersActive ? (
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => {
                  setQuery("");
                  setSourceFilter("all");
                }}
              >
                {t("common.clear")}
              </button>
            ) : null}
          </EmptyState>
        </div>
      ) : (
        <motion.ul className="grabber-list" aria-label={t("grabber.title")}>
          <AnimatePresence initial={false}>
            {visible.map((link) => {
              const normalized = normalizeUrl(link.url) ?? link.url;
              const guessed = suggestCategory({
                url: normalized,
                filename: link.filename,
                mimeType: link.mimeType,
                rules: settings.customRules,
              });
              const name = link.filename ?? guessFilenameFromUrl(normalized) ?? hostFromUrl(normalized);
              const domain = hostFromUrl(normalized);
              const SourceIcon = SOURCE_ICON[link.source];
              const choice = choices[link.id] ?? "";
              const pageHost = link.pageUrl ? hostFromUrl(link.pageUrl) : "";
              const busyDownload = downloadingId === link.id;
              const busyDismiss = dismissingId === link.id;
              return (
                <motion.li
                  key={link.id}
                  layout="position"
                  className="grab-card"
                  initial={{ opacity: 0, y: 10, scale: 0.985 }}
                  animate={{ opacity: 1, y: 0, scale: 1 }}
                  exit={{ opacity: 0, x: -16, scale: 0.97, transition: { duration: 0.16 } }}
                  transition={{ type: "spring", stiffness: 420, damping: 34 }}
                >
                  <CategoryTile category={guessed} size="md" />
                  <div className="grab-body">
                    <div className="grab-title-row">
                      <span className="grab-name" title={name}>
                        {name}
                      </span>
                      {link.size != null ? (
                        <span className="soft-chip">{formatBytes(link.size)}</span>
                      ) : (
                        <span className="soft-chip is-muted">{t("grabber.unknownSize")}</span>
                      )}
                    </div>
                    <span className="grab-url" title={link.url}>
                      {link.url}
                    </span>
                    <div className="grab-meta">
                      <span className={`src-chip src-${link.source}`} title={pageHost ? t("grabber.page", { host: pageHost }) : undefined}>
                        <SourceIcon size={12} aria-hidden="true" />
                        {t(sourceLabelKey(link.source))}
                      </span>
                      <span className="grab-domain">{domain}</span>
                      <span className="dl-dot" aria-hidden="true" />
                      <span>{formatRelativeTime(link.createdAt, locale)}</span>
                    </div>
                  </div>
                  <div className="grab-actions">
                    <div className="select-wrap grab-cat">
                      <select
                        className="select select-sm"
                        value={choice}
                        aria-label={t("grabber.categoryAria", { name })}
                        onChange={(e) => setChoices((prev) => ({ ...prev, [link.id]: e.target.value as Category | "" }))}
                        disabled={busyDownload}
                      >
                        <option value="">{t("add.categoryAuto")}</option>
                        {CATEGORIES.map((c) => (
                          <option key={c} value={c}>
                            {t(`categories.${c}`)}
                          </option>
                        ))}
                      </select>
                    </div>
                    <button
                      type="button"
                      className="btn btn-primary btn-sm"
                      onClick={() => void handleDownload(link)}
                      disabled={busyDownload || busyDismiss || downloadingId != null}
                    >
                      {busyDownload ? (
                        <LoaderCircle size={15} className="spin" aria-hidden="true" />
                      ) : (
                        <ArrowDownToLine size={15} aria-hidden="true" />
                      )}
                      {t("grabber.download")}
                    </button>
                    <button
                      type="button"
                      className="icon-btn icon-btn-danger"
                      aria-label={t("grabber.dismiss")}
                      title={t("grabber.dismiss")}
                      onClick={() => void handleDismiss(link)}
                      disabled={busyDownload || busyDismiss || downloadingId != null}
                    >
                      {busyDismiss ? <LoaderCircle size={16} className="spin" /> : <X size={17} />}
                    </button>
                  </div>
                </motion.li>
              );
            })}
          </AnimatePresence>
        </motion.ul>
      )}

      <AnimatePresence>
        {confirmOpen ? (
          <ConfirmDialog
            title={t("grabber.clearTitle")}
            body={t("grabber.clearBody", { count: links.length })}
            confirmLabel={t("grabber.clearConfirm")}
            cancelLabel={t("common.cancel")}
            tone="danger"
            icon={Trash2}
            busy={clearingAll}
            onCancel={() => setConfirmOpen(false)}
            onConfirm={() => void handleClearAll()}
          />
        ) : null}
      </AnimatePresence>
    </div>
  );
}
