import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion } from "motion/react";
import { CircleAlert, CircleCheck, Info, X } from "lucide-react";
import { useI18n } from "../i18n";
import type { ToastKind } from "../lib/types";

interface ToastItem {
  id: number;
  kind: ToastKind;
  message: string;
}

interface ToastContextValue {
  push: (toast: { kind?: ToastKind; message: string; duration?: number }) => void;
  success: (message: string) => void;
  error: (message: string) => void;
  info: (message: string) => void;
}

const noop = () => {};
const ToastContext = createContext<ToastContextValue>({
  push: noop,
  success: noop,
  error: noop,
  info: noop,
});

const MAX_TOASTS = 4;

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const timers = useRef(new Map<number, number>());
  const nextId = useRef(1);
  const { t } = useI18n();

  const dismiss = useCallback((id: number) => {
    const timer = timers.current.get(id);
    if (timer != null) {
      window.clearTimeout(timer);
      timers.current.delete(id);
    }
    setToasts((prev) => prev.filter((toast) => toast.id !== id));
  }, []);

  const push = useCallback(
    ({ kind = "info", message, duration }: { kind?: ToastKind; message: string; duration?: number }) => {
      if (!message) return;
      const id = nextId.current;
      nextId.current += 1;
      setToasts((prev) => [...prev.slice(-(MAX_TOASTS - 1)), { id, kind, message }]);
      const ms = duration ?? (kind === "error" ? 6000 : 4200);
      const timer = window.setTimeout(() => dismiss(id), ms);
      timers.current.set(id, timer);
    },
    [dismiss],
  );

  useEffect(() => {
    const map = timers.current;
    return () => {
      for (const timer of map.values()) window.clearTimeout(timer);
      map.clear();
    };
  }, []);

  const value = useMemo<ToastContextValue>(
    () => ({
      push,
      success: (message: string) => push({ kind: "success", message }),
      error: (message: string) => push({ kind: "error", message }),
      info: (message: string) => push({ kind: "info", message }),
    }),
    [push],
  );

  return (
    <ToastContext.Provider value={value}>
      {children}
      {typeof document !== "undefined"
        ? createPortal(
            <div className="toast-viewport">
              <AnimatePresence initial={false}>
                {toasts.map((toast) => {
                  const Icon = toast.kind === "success" ? CircleCheck : toast.kind === "error" ? CircleAlert : Info;
                  return (
                    <motion.div
                      key={toast.id}
                      layout
                      initial={{ opacity: 0, y: 18, scale: 0.94 }}
                      animate={{ opacity: 1, y: 0, scale: 1 }}
                      exit={{ opacity: 0, x: 28, scale: 0.95 }}
                      transition={{ type: "spring", stiffness: 480, damping: 34, mass: 0.7 }}
                      className={`toast toast-${toast.kind}`}
                      role={toast.kind === "error" ? "alert" : "status"}
                    >
                      <span className="toast-icon" aria-hidden="true">
                        <Icon size={18} strokeWidth={2.2} />
                      </span>
                      <span className="toast-message">{toast.message}</span>
                      <button
                        type="button"
                        className="toast-close"
                        aria-label={t("common.close")}
                        onClick={() => dismiss(toast.id)}
                      >
                        <X size={14} />
                      </button>
                    </motion.div>
                  );
                })}
              </AnimatePresence>
            </div>,
            document.body,
          )
        : null}
    </ToastContext.Provider>
  );
}

export function useToast(): ToastContextValue {
  return useContext(ToastContext);
}
