import type { CSSProperties } from "react";
import {
  File,
  FileArchive,
  FileText,
  Film,
  Image as ImageIcon,
  Music,
  Package,
  type LucideIcon,
} from "lucide-react";
import type { Category } from "../lib/types";
import { CATEGORY_ACCENT } from "../lib/categories";

export const CATEGORY_ICONS: Record<Category, LucideIcon> = {
  compressed: FileArchive,
  programs: Package,
  documents: FileText,
  videos: Film,
  audio: Music,
  images: ImageIcon,
  other: File,
};

export type TileSize = "xs" | "sm" | "md" | "lg";

export function CategoryTile({
  category,
  size = "md",
  muted = false,
  className = "",
}: {
  category: Category;
  size?: TileSize;
  muted?: boolean;
  className?: string;
}) {
  const Icon = CATEGORY_ICONS[category];
  const style = { "--cat-color": CATEGORY_ACCENT[category] } as CSSProperties;
  return (
    <span
      className={`cat-tile cat-tile-${size}${muted ? " is-muted" : ""} ${className}`.trim()}
      style={style}
      aria-hidden="true"
    >
      <Icon strokeWidth={2} />
    </span>
  );
}
