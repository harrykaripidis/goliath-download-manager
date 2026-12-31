import { useMemo, useState, type RefObject } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  ArrowUpDown,
  Download,
  Inbox,
  Pause,
  Play,
  Plus,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { useI18n } from "../i18n";
import { hostFromUrl } from "../lib/format";
import type { AppView, DownloadCommand, DownloadFilter, DownloadItem, DownloadSort } from "../lib/types";
import { CategoryTile } from "../components/CategoryIcon";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { DownloadRow } from "../components/DownloadRow";
import { EmptyState } from "../components/EmptyState";

const SORT_OPTIONS: DownloadSort[] = ["newest", "oldest", "nameAsc", "nameDesc", "largest", "progress"];

function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  return /mac|iphone|ipad|ipod/i.test(nav.userAgentData?.platform || nav.platform || nav.userAgent || "");
}

export interface DownloadsViewProps {
  filter: DownloadFilter;
  downloads: DownloadItem[];
  selectedId: string | null;
  searchRef: RefObject<HTMLInputElement | null>;
  onSelect: (id: string) => void;
  onCommand: (cmd: DownloadCommand, item: DownloadItem) => void;
  onNewDownload: () => void;
  onPauseAll: () => void;
  onResumeAll: () => void;
  onClearCompleted: () => Promise<void>;
  onNavigate: (view: AppView) => void;
}

const CATEGORY_FILTERS: DownloadFilter[] = ["compressed", "programs", "documents", "videos", "audio", "images", "other"];

export function DownloadsView({
  filter,
  downloads,
  selectedId,
  searchRef,
  onSelect,
  onCommand,
  onNewDownload,
  onPauseAll,
  onResumeAll,
  onClearCompleted,
  onNavigate,
}: DownloadsViewProps) {
  const { t, lang } = useI18n();
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<DownloadSort>("newest");
  const [confirmClear, setConfirmClear] = useState(false);
  const [clearing, setClearing] = useState(false);

  const locale = lang === "el" ? "el-GR" : "en-US";
  const modKey = isMacPlatform() ? "⌘" : "Ctrl";

  const isCategory = (CATEGORY_FILTERS as string[]).includes(filter);
  const title =
    filter === "all"
      ? t("nav.all")
      : filter === "active"
        ? t("nav.active")
        : filter === "completed"
          ? t("nav.completed")
          : t(`categories.${filter}`);

  const baseList = useMemo(() => {
    return downloads.filter((d) => {
      if (filter === "active") return d.status === "downloading" || d.status === "queued";
      if (filter === "completed") return d.status === "completed";
      if (filter === "all") return true;
      return d.category === filter;
    });
  }, [downloads, filter]);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    const matched = baseList.filter((d) => {
      if (!q) return true;
      const haystack = [
        d.filename,
        d.url,
        hostFromUrl(d.finalUrl ?? d.url),
        t(`categories.${d.category}`),
        t(`status.${d.status}`),
      ]
        .join(" ")
        .toLowerCase();
      return haystack.includes(q);
    });
    const sorted = [...matched];
    sorted.sort((a, b) => {
      switch (sort) {
        case "oldest":
          return a.createdAt - b.createdAt;
        case "nameAsc":
          return a.filename.localeCompare(b.filename, locale, { sensitivity: "base" }) || b.createdAt - a.createdAt;
        case "nameDesc":
          return b.filename.localeCompare(a.filename, locale, { sensitivity: "base" }) || b.createdAt - a.createdAt;
        case "largest":
          return (b.totalSize || 0) - (a.totalSize || 0) || b.createdAt - a.createdAt;
        case "progress":
          return b.progress - a.progress || b.createdAt - a.createdAt;
        case "newest":
        default:
          return b.createdAt - a.createdAt;
      }
    });
    return sorted;
  }, [baseList, query, sort, locale, t]);

  const activeCount = useMemo(
    () => baseList.filter((d) => d.status === "downloading" || d.status === "queued").length,
    [baseList],
  );
  const hasActiveAnywhere = useMemo(
    () => downloads.some((d) => d.status === "downloading" || d.status === "queued"),
    [downloads],
  );
  const hasPaused = useMemo(() => downloads.some((d) => d.status === "paused"), [downloads]);
  const completedTotal = useMemo(() => downloads.filter((d) => d.status === "completed").length, [downloads]);

  const subtitle = [
    t("downloads.subtitle.count", { count: visible.length }),
    activeCount > 0 ? t("downloads.subtitle.active", { count: activeCount }) : null,
  ]
    .filter(Boolean)
    .join(" · ");

  const clearQuery = () => {
    setQuery("");
    searchRef.current?.focus();
  };

  const handleConfirmClear = async () => {
    setClearing(true);
    try {
      await onClearCompleted();
      setConfirmClear(false);
    } finally {
      setClearing(false);
    }
  };

  const renderEmpty = () => {
    if (baseList.length === 0) {
      if (filter === "active") {
        return (
          <EmptyState icon={Pause} title={t("downloads.empty.activeTitle")} body={t("downloads.empty.activeBody")} tone="cyan">
            <button type="button" className="btn btn-primary" onClick={onNewDownload}>
              <Plus size={16} />
              {t("downloads.empty.cta")}
            </button>
          </EmptyState>
        );
      }
      if (filter === "completed") {
        return <EmptyState icon={Inbox} title={t("downloads.empty.completedTitle")} body={t("downloads.empty.completedBody")} tone="violet" />;
      }
      if (isCategory) {
        return (
          <EmptyState
            icon={Download}
            title={t("downloads.empty.categoryTitle", { category: title })}
            body={t("downloads.empty.categoryBody")}
            tone="blue"
          >
            <button type="button" className="btn btn-primary" onClick={onNewDownload}>
              <Plus size={16} />
              {t("downloads.empty.cta")}
            </button>
            <button
              type="button"
              className="btn btn-secondary"
              onClick={() => onNavigate({ kind: "downloads", filter: "all" })}
            >
              {t("downloads.empty.viewAll")}
            </button>
          </EmptyState>
        );
      }
      return (
        <EmptyState icon={Download} title={t("downloads.empty.allTitle")} body={t("downloads.empty.allBody")} tone="blue">
          <button type="button" className="btn btn-primary" onClick={onNewDownload}>
            <Plus size={16} />
            {t("downloads.empty.cta")}
          </button>
        </EmptyState>
      );
    }
    return (
      <EmptyState
        icon={Search}
        title={t("downloads.empty.searchTitle", { query: query.trim() })}
        body={t("downloads.empty.searchBody")}
        tone="violet"
      >
        <button type="button" className="btn btn-secondary" onClick={clearQuery}>
          <X size={15} />
          {t("downloads.empty.clearSearch")}
        </button>
      </EmptyState>
    );
  };

  return (
    <div className="view downloads-view">
      <header className="view-head">
        <div className="view-head-text">
          <div className="view-title-row">
            {isCategory ? <CategoryTile category={filter as Exclude<DownloadFilter, "all" | "active" | "completed">} size="sm" /> : null}
            <h1 className="view-title">{title}</h1>
          </div>
          <p className="view-sub">{subtitle}</p>
        </div>
      </header>

      <div className="view-toolbar">
        <div className="search-box">
          <Search size={16} className="search-icon" aria-hidden="true" />
          <input
            ref={searchRef}
            type="search"
            className="search-input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("downloads.searchPlaceholder")}
            aria-label={t("downloads.searchAria")}
            spellCheck={false}
            autoComplete="off"
            onKeyDown={(e) => {
              if (e.key === "Escape" && query) {
                e.stopPropagation();
                setQuery("");
              }
            }}
          />
          {query ? (
            <button
              type="button"
              className="search-clear"
              aria-label={t("downloads.clearSearch")}
              title={t("downloads.clearSearch")}
              onClick={clearQuery}
            >
              <X size={14} />
            </button>
          ) : (
            <kbd className="search-kbd">
              {modKey} F
            </kbd>
          )}
        </div>

        <div className="select-wrap sort-wrap">
          <ArrowUpDown size={15} className="select-leading" aria-hidden="true" />
          <select
            className="select select-with-leading"
            value={sort}
            onChange={(e) => setSort(e.target.value as DownloadSort)}
            aria-label={t("downloads.sortAria")}
          >
            {SORT_OPTIONS.map((option) => (
              <option key={option} value={option}>
                {t(`downloads.sort.${option}`)}
              </option>
            ))}
          </select>
        </div>

        <div className="toolbar-spacer" />

        <button
          type="button"
          className="btn btn-secondary btn-toolbar"
          onClick={onPauseAll}
          disabled={!hasActiveAnywhere}
          title={t("downloads.pauseAll")}
        >
          <Pause size={15} aria-hidden="true" />
          <span className="btn-toolbar-label">{t("downloads.pauseAll")}</span>
        </button>
        <button
          type="button"
          className="btn btn-secondary btn-toolbar"
          onClick={onResumeAll}
          disabled={!hasPaused}
          title={t("downloads.resumeAll")}
        >
          <Play size={15} aria-hidden="true" />
          <span className="btn-toolbar-label">{t("downloads.resumeAll")}</span>
        </button>
        {filter === "completed" && completedTotal > 0 ? (
          <button
            type="button"
            className="btn btn-ghost-danger btn-toolbar"
            onClick={() => setConfirmClear(true)}
            title={t("downloads.clearCompleted")}
          >
            <Trash2 size={15} aria-hidden="true" />
            <span className="btn-toolbar-label">{t("downloads.clearCompleted")}</span>
          </button>
        ) : null}
        <button
          type="button"
          className="btn btn-primary toolbar-add"
          onClick={onNewDownload}
          title={t("nav.newDownload")}
          aria-label={t("nav.newDownload")}
        >
          <Plus size={16} aria-hidden="true" />
          <span>{t("downloads.add")}</span>
        </button>
      </div>

      {visible.length === 0 ? (
        <div className="view-empty">{renderEmpty()}</div>
      ) : (
        <motion.ul className="dl-list" aria-label={title}>
          <AnimatePresence initial={false}>
            {visible.map((item) => (
              <DownloadRow
                key={item.id}
                item={item}
                selected={selectedId === item.id}
                onSelect={onSelect}
                onCommand={onCommand}
              />
            ))}
          </AnimatePresence>
        </motion.ul>
      )}

      <AnimatePresence>
        {confirmClear ? (
          <ConfirmDialog
            title={t("confirm.clearCompletedTitle")}
            body={t("confirm.clearCompletedBody", { count: completedTotal })}
            confirmLabel={t("confirm.clearCompletedConfirm")}
            cancelLabel={t("common.cancel")}
            tone="danger"
            icon={Trash2}
            busy={clearing}
            onCancel={() => setConfirmClear(false)}
            onConfirm={() => void handleConfirmClear()}
          />
        ) : null}
      </AnimatePresence>
    </div>
  );
}
