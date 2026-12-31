import { useId, type ReactNode } from "react";
import { LoaderCircle, TriangleAlert, type LucideIcon } from "lucide-react";
import { Modal } from "./Modal";

export interface ConfirmDialogProps {
  title: string;
  body: ReactNode;
  confirmLabel: string;
  cancelLabel: string;
  tone?: "danger" | "primary";
  icon?: LucideIcon;
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  /** Extra content between the body and the buttons (e.g. a checkbox). */
  children?: ReactNode;
  /** Optional label for the busy state on the confirm button. */
  busyLabel?: string;
}

export function ConfirmDialog({
  title,
  body,
  confirmLabel,
  cancelLabel,
  tone = "danger",
  icon: Icon = TriangleAlert,
  busy = false,
  onConfirm,
  onCancel,
  children,
  busyLabel,
}: ConfirmDialogProps) {
  const titleId = useId();
  const bodyId = useId();
  return (
    <Modal
      onClose={() => {
        if (!busy) onCancel();
      }}
      labelledBy={titleId}
      describedBy={bodyId}
      size="sm"
    >
      <div className="confirm">
        <div className={`confirm-icon tone-${tone}`} aria-hidden="true">
          <Icon size={24} strokeWidth={2} />
        </div>
        <h2 id={titleId} className="confirm-title">
          {title}
        </h2>
        <div id={bodyId} className="confirm-body">
          {body}
        </div>
        {children}
        <div className="confirm-actions">
          <button type="button" className="btn btn-ghost" onClick={onCancel} disabled={busy} data-autofocus>
            {cancelLabel}
          </button>
          <button
            type="button"
            className={`btn ${tone === "danger" ? "btn-danger" : "btn-primary"}`}
            onClick={onConfirm}
            disabled={busy}
          >
            {busy ? <LoaderCircle size={16} className="spin" aria-hidden="true" /> : null}
            {busy && busyLabel ? busyLabel : confirmLabel}
          </button>
        </div>
      </div>
    </Modal>
  );
}
