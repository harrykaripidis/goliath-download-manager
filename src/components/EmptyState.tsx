import { useId, type ReactNode } from "react";
import type { LucideIcon } from "lucide-react";

export function EmptyState({
  icon: Icon,
  title,
  body,
  children,
  tone = "blue",
}: {
  icon: LucideIcon;
  title: string;
  body: string;
  children?: ReactNode;
  tone?: "blue" | "violet" | "cyan";
}) {
  const gradId = useId();
  return (
    <div className={`empty-state tone-${tone}`}>
      <div className="empty-art" aria-hidden="true">
        <svg viewBox="0 0 220 160" className="empty-svg" fill="none">
          <defs>
            <linearGradient id={gradId} x1="30" y1="20" x2="190" y2="150" gradientUnits="userSpaceOnUse">
              <stop stopColor="#4F7CFF" />
              <stop offset="0.55" stopColor="#22D3EE" />
              <stop offset="1" stopColor="#8B5CF6" />
            </linearGradient>
          </defs>
          <ellipse cx="110" cy="82" rx="94" ry="64" fill={`url(#${gradId})`} opacity="0.11" />
          <circle cx="110" cy="80" r="62" stroke={`url(#${gradId})`} strokeOpacity="0.4" strokeDasharray="4 7" />
          <circle cx="110" cy="80" r="46" fill="var(--surface-2)" stroke={`url(#${gradId})`} strokeOpacity="0.55" />
          <circle cx="172" cy="40" r="5" fill="#22D3EE" opacity="0.85" />
          <circle cx="46" cy="118" r="4" fill="#8B5CF6" opacity="0.85" />
          <circle cx="186" cy="112" r="3" fill="#4F7CFF" opacity="0.75" />
          <path d="M38 46l3.5 7.5L49 57l-7.5 3.5L38 68l-3.5-7.5L27 57l7.5-3.5z" fill="#22D3EE" opacity="0.6" />
        </svg>
        <span className="empty-art-icon">
          <Icon strokeWidth={1.9} />
        </span>
      </div>
      <h3 className="empty-title">{title}</h3>
      <p className="empty-body">{body}</p>
      {children ? <div className="empty-actions">{children}</div> : null}
    </div>
  );
}
