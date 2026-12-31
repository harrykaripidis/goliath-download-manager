import { useEffect, useRef, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { motion } from "motion/react";

/**
 * Tracks open modals so that only the topmost one reacts to Esc / Tab when two
 * dialogs are stacked (e.g. a confirmation dialog opening over another modal).
 */
const modalStack: symbol[] = [];

function getFocusable(root: HTMLElement): HTMLElement[] {
  const selector =
    'a[href], button:not([disabled]), textarea:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])';
  return Array.from(root.querySelectorAll<HTMLElement>(selector)).filter((el) => {
    if (el.getAttribute("aria-hidden") === "true") return false;
    return el.offsetWidth > 0 || el.offsetHeight > 0 || el.getClientRects().length > 0;
  });
}

export interface ModalProps {
  onClose: () => void;
  labelledBy: string;
  describedBy?: string;
  size?: "sm" | "md" | "lg";
  children: ReactNode;
  className?: string;
  /** Element to focus first instead of [data-autofocus]. */
  initialFocusRef?: RefObject<HTMLElement | null>;
}

/**
 * Accessible animated modal: portal, focus trap, Esc to close, focus restore,
 * overlay click to dismiss. Wrap the conditional render in <AnimatePresence>
 * to get the exit animation.
 */
export function Modal({
  onClose,
  labelledBy,
  describedBy,
  size = "md",
  children,
  className = "",
  initialFocusRef,
}: ModalProps) {
  const panelRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const panel = panelRef.current;
    const token = Symbol("modal");
    modalStack.push(token);

    const timer = window.setTimeout(() => {
      const explicit = initialFocusRef?.current ?? panel?.querySelector<HTMLElement>("[data-autofocus]");
      const target = explicit ?? (panel ? getFocusable(panel)[0] : null) ?? panel;
      target?.focus({ preventScroll: true });
    }, 45);

    const handleKey = (e: KeyboardEvent) => {
      if (modalStack[modalStack.length - 1] !== token) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (e.key === "Tab" && panel) {
        const items = getFocusable(panel);
        if (items.length === 0) {
          e.preventDefault();
          panel.focus();
          return;
        }
        const first = items[0];
        const last = items[items.length - 1];
        const active = document.activeElement as HTMLElement | null;
        if (e.shiftKey) {
          if (active === first || !panel.contains(active)) {
            e.preventDefault();
            last.focus();
          }
        } else if (active === last || !panel.contains(active)) {
          e.preventDefault();
          first.focus();
        }
      }
    };

    document.addEventListener("keydown", handleKey, true);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("keydown", handleKey, true);
      const index = modalStack.indexOf(token);
      if (index >= 0) modalStack.splice(index, 1);
      if (previous && document.contains(previous)) previous.focus({ preventScroll: true });
    };
    // Intentionally run once per modal mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (typeof document === "undefined") return null;

  return createPortal(
    <div className="modal-root">
      <motion.div
        className="modal-overlay"
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        exit={{ opacity: 0 }}
        transition={{ duration: 0.18, ease: "easeOut" }}
        onClick={(e) => {
          if (e.target === e.currentTarget) onCloseRef.current();
        }}
      />
      <motion.div
        ref={panelRef}
        className={`modal-panel modal-${size} ${className}`.trim()}
        role="dialog"
        aria-modal="true"
        aria-labelledby={labelledBy}
        aria-describedby={describedBy}
        tabIndex={-1}
        initial={{ opacity: 0, y: 20, scale: 0.955 }}
        animate={{ opacity: 1, y: 0, scale: 1 }}
        exit={{ opacity: 0, y: 14, scale: 0.965 }}
        transition={{ type: "spring", stiffness: 430, damping: 33, mass: 0.8 }}
      >
        {children}
      </motion.div>
    </div>,
    document.body,
  );
}
