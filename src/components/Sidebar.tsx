import { useMemo, type ReactNode } from "react";
import { motion } from "motion/react";
import {
  Activity,
  CircleCheck,
  Inbox,
  Info,
  LayoutList,
  Plus,
  Puzzle,
  SlidersHorizontal,
} from "lucide-react";
import { useI18n } from "../i18n";
import { CATEGORIES } from "../lib/categories";
import type { AppView, Category, DownloadItem } from "../lib/types";
import { CategoryTile } from "./CategoryIcon";

function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const platform = nav.userAgentData?.platform || nav.platform || nav.userAgent || "";
  return /mac|iphone|ipad|ipod/i.test(platform);
}

interface NavItemProps {
  active: boolean;
  label: string;
  icon: ReactNode;
  badge?: number | string | null;
  dot?: boolean;
  onClick: () => void;
}

function NavItem({ active, label, icon, badge, dot, onClick }: NavItemProps) {
  return (
    <button
      type="button"
      className={`nav-item${active ? " is-active" : ""}`}
      onClick={onClick}
      aria-current={active ? "page" : undefined}
      title={label}
    >
      {active ? (
        <motion.span
          layoutId="nav-active-pill"
          className="nav-indicator"
          transition={{ type: "spring", stiffness: 500, damping: 38 }}
        />
      ) : null}
      <span className="nav-icon">{icon}</span>
      <span className="nav-label">{label}</span>
      {badge != null ? <span className="nav-badge">{badge}</span> : null}
      {dot ? (
        <span className="nav-dot" aria-hidden="true">
          <span className="nav-dot-ping" />
        </span>
      ) : null}
    </button>
  );
}

export interface SidebarProps {
  view: AppView;
  downloads: DownloadItem[];
  grabbedCount: number;
  hasUpdate: boolean;
  version: string | null;
  onNavigate: (view: AppView) => void;
  onNewDownload: () => void;
}

export function Sidebar({
  view,
  downloads,
  grabbedCount,
  hasUpdate,
  version,
  onNavigate,
  onNewDownload,
}: SidebarProps) {
  const { t } = useI18n();

  const counts = useMemo(() => {
    const byCategory: Record<Category, number> = {
      compressed: 0,
      programs: 0,
      documents: 0,
      videos: 0,
      audio: 0,
      images: 0,
      other: 0,
    };
    let active = 0;
    let completed = 0;
    for (const d of downloads) {
      byCategory[d.category] += 1;
      if (d.status === "downloading" || d.status === "queued") active += 1;
      if (d.status === "completed") completed += 1;
    }
    return { byCategory, active, completed, all: downloads.length };
  }, [downloads]);

  const downloadsActive = (filter: string) => view.kind === "downloads" && view.filter === filter;
  const shortcut = isMacPlatform() ? "⌘N" : "Ctrl N";
  const grabberBadge = grabbedCount > 99 ? "99+" : grabbedCount > 0 ? grabbedCount : null;

  return (
    <aside className="sidebar">
      <button
        type="button"
        className="new-download"
        onClick={onNewDownload}
        title={t("nav.newDownloadHint")}
      >
        <span className="new-download-shine" aria-hidden="true" />
        <span className="new-download-icon" aria-hidden="true">
          <Plus size={18} strokeWidth={2.7} />
        </span>
        <span className="new-download-label">{t("nav.newDownload")}</span>
        <kbd className="new-download-kbd">{shortcut}</kbd>
      </button>

      <nav className="sidebar-nav" aria-label={t("nav.workspace")}>
        <div className="nav-section">
          <div className="nav-caption">{t("nav.workspace")}</div>
          <NavItem
            active={downloadsActive("all")}
            label={t("nav.all")}
            icon={<LayoutList size={18} />}
            badge={counts.all > 0 ? counts.all : null}
            onClick={() => onNavigate({ kind: "downloads", filter: "all" })}
          />
          <NavItem
            active={downloadsActive("active")}
            label={t("nav.active")}
            icon={<Activity size={18} />}
            badge={counts.active > 0 ? counts.active : null}
            onClick={() => onNavigate({ kind: "downloads", filter: "active" })}
          />
          <NavItem
            active={downloadsActive("completed")}
            label={t("nav.completed")}
            icon={<CircleCheck size={18} />}
            badge={counts.completed > 0 ? counts.completed : null}
            onClick={() => onNavigate({ kind: "downloads", filter: "completed" })}
          />
          <NavItem
            active={view.kind === "grabber"}
            label={t("nav.grabber")}
            icon={<Inbox size={18} />}
            badge={grabberBadge}
            onClick={() => onNavigate({ kind: "grabber" })}
          />
        </div>

        <div className="nav-section">
          <div className="nav-caption">{t("nav.categories")}</div>
          {CATEGORIES.map((category) => (
            <NavItem
              key={category}
              active={downloadsActive(category)}
              label={t(`categories.${category}`)}
              icon={<CategoryTile category={category} size="xs" />}
              badge={counts.byCategory[category] > 0 ? counts.byCategory[category] : null}
              onClick={() => onNavigate({ kind: "downloads", filter: category })}
            />
          ))}
        </div>
      </nav>

      <div className="sidebar-footer">
        <div className="nav-section">
          <div className="nav-caption">{t("nav.tools")}</div>
          <NavItem
            active={view.kind === "extensions"}
            label={t("nav.extensions")}
            icon={<Puzzle size={18} />}
            onClick={() => onNavigate({ kind: "extensions" })}
          />
          <NavItem
            active={view.kind === "settings"}
            label={t("nav.settings")}
            icon={<SlidersHorizontal size={18} />}
            onClick={() => onNavigate({ kind: "settings" })}
          />
          <NavItem
            active={view.kind === "about"}
            label={t("nav.about")}
            icon={<Info size={18} />}
            dot={hasUpdate}
            onClick={() => onNavigate({ kind: "about" })}
          />
        </div>
        {version ? (
          <div className="sidebar-version" title={`Goliath Download Manager v${version}`}>
            <span className="sidebar-version-dot" aria-hidden="true" />
            <span className="sidebar-version-text">Goliath v{version}</span>
          </div>
        ) : null}
      </div>
    </aside>
  );
}
