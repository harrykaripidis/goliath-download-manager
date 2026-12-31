import { useI18n } from "../i18n";
import type { DownloadStatus } from "../lib/types";

export function StatusChip({ status }: { status: DownloadStatus }) {
  const { t } = useI18n();
  return (
    <span className={`status-chip status-${status}`}>
      <span className="status-dot" aria-hidden="true" />
      {t(`status.${status}`)}
    </span>
  );
}
