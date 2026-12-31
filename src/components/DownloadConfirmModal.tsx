import { useEffect, useId, useRef, useState } from "react";
import {
  ChevronDown,
  Clock,
  Copy,
  Download,
  FileDown,
  FolderOpen,
  Globe,
  Link2,
  LoaderCircle,
  RotateCcw,
  TriangleAlert,
  X,
  Zap,
} from "lucide-react";
import { useI18n } from "../i18n";
import { CATEGORIES } from "../lib/categories";
import { localizeError } from "../lib/errors";
import { breakablePath, formatBytes } from "../lib/format";
import type {
  Category,
  CategorySaveDir,
  ConfirmDownloadRequest,
  CopyKind,
  DownloadConfirmationDetails,
  DownloadItem,
  PendingConfirmation,
} from "../lib/types";
import { CategoryTile } from "./CategoryIcon";
import { Modal } from "./Modal";
import { useToast } from "./Toast";

export interface DownloadConfirmModalProps {
  pending: PendingConfirmation;
  prepare: (id: string) => Promise<DownloadConfirmationDetails>;
  confirm: (request: ConfirmDownloadRequest) => Promise<DownloadItem>;
  cancel: (id: string) => Promise<void>;
  getCategorySaveDir: (category: Category) => Promise<CategorySaveDir>;
  getFreeSpace: (path: string) => Promise<number>;
  pickFolder: (defaultPath?: string) => Promise<string | null>;
  onCopy: (text: string, kind?: CopyKind) => void;
}

function stripExtension(filename: string): string {
  const dot = filename.lastIndexOf(".");
  return dot > 0 ? filename.slice(0, dot) : filename;
}

/** Append a sanitized folder name to a directory using the directory's own separator. */
function joinDir(base: string, part: string): string {
  const sep = base.includes("\\") ? "\\" : "/";
  const cleanBase = base.replace(/[\\/]+$/, "");
  const cleanPart = part
    // eslint-disable-next-line no-control-regex
    .replace(/[<>:"/\\|?*\u0000-\u001f]/g, "")
    .replace(/[. ]+$/g, "")
    .trim();
  return cleanPart ? `${cleanBase}${sep}${cleanPart}` : cleanBase;
}

const NOTE_MAX_LENGTH = 200;

/**
 * "Download file" dialog shown for browser-captured downloads (SPEC 1.1.0).
 * Closing the dialog (X, Esc, overlay click or Cancel) discards the pending
 * capture; Start / Download later create the real download.
 */
export function DownloadConfirmModal({
  pending,
  prepare,
  confirm,
  cancel,
  getCategorySaveDir,
  getFreeSpace,
  pickFolder,
  onCopy,
}: DownloadConfirmModalProps) {
  const { t } = useI18n();
  const toast = useToast();
  const titleId = useId();
  const subtitleId = useId();
  const tRef = useRef(t);
  tRef.current = t;
  const mountedRef = useRef(true);

  const [loadNonce, setLoadNonce] = useState(0);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [details, setDetails] = useState<DownloadConfirmationDetails | null>(null);

  const [category, setCategory] = useState<Category>("other");
  const [saveDir, setSaveDir] = useState("");
  const [freeSpaceBytes, setFreeSpaceBytes] = useState(0);
  const [rememberFolder, setRememberFolder] = useState(false);
  const [ownFolder, setOwnFolder] = useState(false);
  const [noteEnabled, setNoteEnabled] = useState(true);
  const [note, setNote] = useState("");

  const [folderBusy, setFolderBusy] = useState(false);
  const [submitting, setSubmitting] = useState<"start" | "later" | null>(null);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const closingRef = useRef(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Probe the pending capture when the dialog opens (or when retried).
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setLoadError(null);
    setDetails(null);
    prepare(pending.id)
      .then((d) => {
        if (cancelled) return;
        setDetails(d);
        setCategory(d.category);
        setSaveDir(d.saveDir);
        setFreeSpaceBytes(d.freeSpaceBytes);
        setLoading(false);
      })
      .catch((err) => {
        if (cancelled) return;
        setLoadError(localizeError(err, tRef.current));
        setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [pending.id, prepare, loadNonce]);

  const busy = submitting !== null || cancelling;

  const handleCancel = async () => {
    if (busy || closingRef.current) return;
    closingRef.current = true;
    setCancelling(true);
    try {
      await cancel(pending.id);
    } catch {
      // The parent reports cancel failures and removes the pending item anyway.
    } finally {
      if (mountedRef.current) {
        setCancelling(false);
        closingRef.current = false;
      }
    }
  };

  const handleCategoryChange = async (next: Category) => {
    if (!details || next === category || folderBusy || busy) return;
    setCategory(next);
    setSubmitError(null);
    setFolderBusy(true);
    try {
      const res = await getCategorySaveDir(next);
      if (!mountedRef.current) return;
      setSaveDir(res.saveDir);
      setFreeSpaceBytes(res.freeSpaceBytes);
    } catch (err) {
      toast.error(localizeError(err, tRef.current));
    } finally {
      if (mountedRef.current) setFolderBusy(false);
    }
  };

  const handleBrowse = async () => {
    if (folderBusy || busy) return;
    setFolderBusy(true);
    try {
      const picked = await pickFolder(saveDir || details?.saveDir);
      if (picked) {
        setSaveDir(picked);
        try {
          const bytes = await getFreeSpace(picked);
          if (mountedRef.current) setFreeSpaceBytes(bytes);
        } catch {
          /* keep the previous free-space estimate */
        }
      }
    } catch (err) {
      toast.error(localizeError(err, tRef.current));
    } finally {
      if (mountedRef.current) setFolderBusy(false);
    }
  };

  const handleResetFolder = async () => {
    if (folderBusy || busy || !details) return;
    setFolderBusy(true);
    try {
      const res = await getCategorySaveDir(category);
      if (!mountedRef.current) return;
      setSaveDir(res.saveDir);
      setFreeSpaceBytes(res.freeSpaceBytes);
    } catch (err) {
      toast.error(localizeError(err, tRef.current));
    } finally {
      if (mountedRef.current) setFolderBusy(false);
    }
  };

  const handleSubmit = async (start: boolean) => {
    if (!details || busy || folderBusy) return;
    setSubmitError(null);
    setSubmitting(start ? "start" : "later");
    const trimmedNote = noteEnabled ? note.trim() : "";
    try {
      await confirm({
        id: pending.id,
        category,
        saveDir: saveDir.trim() || details.saveDir,
        ownFolder,
        rememberFolder,
        note: trimmedNote ? trimmedNote.slice(0, NOTE_MAX_LENGTH) : null,
        start,
      });
      // On success the parent removes the pending item from the queue, which
      // unmounts this dialog. Nothing else to do here.
    } catch (err) {
      if (!mountedRef.current) return;
      setSubmitError(localizeError(err, tRef.current));
      setSubmitting(null);
    }
  };

  const effectivePath = details
    ? ownFolder
      ? joinDir(saveDir || details.saveDir, stripExtension(details.filename))
      : saveDir || details.saveDir
    : "";

  const displayUrl = breakablePath(details?.url ?? pending.url);
  const mimeLabel = details ? details.mimeType ?? t("confirmDownload.unknownType") : "";
  const host = details?.host ?? pending.host;
  const sizeLabel = details
    ? details.size > 0
      ? formatBytes(details.size)
      : t("confirmDownload.unknownSize")
    : "";

  return (
    <Modal
      onClose={() => void handleCancel()}
      labelledBy={titleId}
      describedBy={subtitleId}
      size="md"
      className="modal-confirm-download"
    >
      <header className="modal-head">
        <div className="modal-head-icon" aria-hidden="true">
          <FileDown size={20} strokeWidth={2.2} />
        </div>
        <div className="modal-head-text">
          <h2 id={titleId} className="modal-title">
            {t("confirmDownload.title")}
          </h2>
          <p id={subtitleId} className="modal-subtitle">
            {t("confirmDownload.subtitle")}
          </p>
        </div>
        <button
          type="button"
          className="icon-btn"
          onClick={() => void handleCancel()}
          aria-label={t("common.close")}
          title={t("common.close")}
          disabled={busy}
        >
          {cancelling ? <LoaderCircle size={17} className="spin" aria-hidden="true" /> : <X size={18} />}
        </button>
      </header>

      {loading ? (
        <div className="confirm-dl-body">
          <div className="confirm-loading" role="status" aria-live="polite">
            <div className="confirm-skeleton" aria-hidden="true">
              <span className="skel skel-line" />
              <span className="skel skel-card" />
              <span className="skel skel-row" />
              <span className="skel skel-row" />
            </div>
            <span className="confirm-loading-text">
              <LoaderCircle size={16} className="spin" aria-hidden="true" />
              {t("confirmDownload.preparing")}
            </span>
          </div>
        </div>
      ) : loadError || !details ? (
        <>
          <div className="confirm-dl-body">
            <div className="form-error" role="alert">
              <TriangleAlert size={16} aria-hidden="true" />
              <span>
                {t("confirmDownload.prepareFailed")}: {loadError ?? t("errors.unknown")}
              </span>
            </div>
          </div>
          <footer className="modal-foot">
            <span className="modal-foot-spacer" />
            <button type="button" className="btn btn-ghost" onClick={() => void handleCancel()} disabled={busy}>
              {t("common.cancel")}
            </button>
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => setLoadNonce((n) => n + 1)}
              disabled={busy || cancelling}
            >
              {t("common.retry")}
            </button>
          </footer>
        </>
      ) : (
        <>
          <div className="confirm-dl-body">
            {/* Address */}
            <div className="field">
              <span className="field-label">{t("confirmDownload.address")}</span>
              <div className="path-box address-box">
                <Link2 size={15} className="address-icon" aria-hidden="true" />
                <span className="path-text address-text" title={details.url}>
                  {displayUrl}
                </span>
                <button
                  type="button"
                  className="path-copy"
                  aria-label={t("confirmDownload.copyLink")}
                  title={t("confirmDownload.copyLink")}
                  onClick={() => onCopy(details.url, "url")}
                >
                  <Copy size={14} />
                </button>
              </div>
            </div>

            {/* File info card */}
            <div className="confirm-file-card">
              <CategoryTile category={category} size="lg" />
              <div className="confirm-file-main">
                <div className="confirm-filename" title={details.filename}>
                  {details.filename}
                </div>
                <div className="confirm-badges">
                  {details.resumable ? (
                    <span className="pill is-ok">
                      <Zap size={11} aria-hidden="true" />
                      {t("confirmDownload.resumable")}
                    </span>
                  ) : null}
                  <span className="pill is-muted" title={mimeLabel}>
                    <span className="pill-text">{mimeLabel}</span>
                  </span>
                  {host ? (
                    <span className="pill is-muted" title={host}>
                      <Globe size={11} aria-hidden="true" />
                      <span className="pill-text">{host}</span>
                    </span>
                  ) : null}
                </div>
              </div>
              <div className="confirm-size">
                <span className="confirm-size-value">{sizeLabel}</span>
                <span className="confirm-free">
                  {t("confirmDownload.freeSpace", { size: formatBytes(freeSpaceBytes) })}
                </span>
              </div>
            </div>

            {/* Save to */}
            <div className="confirm-row">
              <label className="confirm-row-label" htmlFor="confirm-save-dir">
                {t("confirmDownload.saveTo")}
              </label>
              <div className="confirm-save-control">
                <input
                  id="confirm-save-dir"
                  type="text"
                  className="input is-mono confirm-save-input"
                  value={effectivePath}
                  readOnly
                  title={effectivePath}
                  spellCheck={false}
                />
                <button
                  type="button"
                  className="btn btn-secondary confirm-browse"
                  onClick={() => void handleBrowse()}
                  disabled={folderBusy || busy}
                >
                  {folderBusy ? (
                    <LoaderCircle size={15} className="spin" aria-hidden="true" />
                  ) : (
                    <FolderOpen size={15} aria-hidden="true" />
                  )}
                  {t("confirmDownload.browse")}
                </button>
                <button
                  type="button"
                  className="btn btn-secondary btn-icon"
                  onClick={() => void handleResetFolder()}
                  disabled={folderBusy || busy}
                  aria-label={t("confirmDownload.resetFolder")}
                  title={t("confirmDownload.resetFolder")}
                >
                  <RotateCcw size={15} className={folderBusy ? "spin" : undefined} aria-hidden="true" />
                </button>
              </div>
            </div>

            {/* Category */}
            <div className="confirm-row">
              <label className="confirm-row-label" htmlFor="confirm-category">
                {t("confirmDownload.category")}
              </label>
              <div className="select-wrap confirm-cat-wrap">
                <select
                  id="confirm-category"
                  className="select"
                  value={category}
                  disabled={folderBusy || busy}
                  onChange={(e) => void handleCategoryChange(e.target.value as Category)}
                >
                  {CATEGORIES.map((c) => (
                    <option key={c} value={c}>
                      {t(`categories.${c}`)}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            {/* Options */}
            <div className="confirm-options">
              <label className="option-check">
                <input
                  type="checkbox"
                  checked={rememberFolder}
                  onChange={(e) => setRememberFolder(e.target.checked)}
                  disabled={busy}
                />
                <span>{t("confirmDownload.rememberFolder", { category: t(`categories.${category}`) })}</span>
              </label>
              <label className="option-check">
                <input
                  type="checkbox"
                  checked={ownFolder}
                  onChange={(e) => setOwnFolder(e.target.checked)}
                  disabled={busy}
                />
                <span>{t("confirmDownload.ownFolder")}</span>
              </label>
            </div>

            {/* Description / note */}
            <div className="confirm-desc">
              <div className="confirm-desc-head">
                <label className="option-check">
                  <input
                    type="checkbox"
                    checked={noteEnabled}
                    onChange={(e) => {
                      setNoteEnabled(e.target.checked);
                      if (!e.target.checked) setNote("");
                    }}
                    disabled={busy}
                  />
                  <span>{t("confirmDownload.description")}</span>
                </label>
                {noteEnabled ? (
                  <span className="confirm-note-count" aria-hidden="true">
                    {note.length}/{NOTE_MAX_LENGTH}
                  </span>
                ) : null}
              </div>
              {noteEnabled ? (
                <textarea
                  className="textarea confirm-note"
                  value={note}
                  onChange={(e) => setNote(e.target.value.slice(0, NOTE_MAX_LENGTH))}
                  placeholder={t("confirmDownload.notePlaceholder")}
                  aria-label={t("confirmDownload.notePlaceholder")}
                  maxLength={NOTE_MAX_LENGTH}
                  rows={2}
                  disabled={busy}
                />
              ) : null}
            </div>

            {submitError ? (
              <div className="form-error" role="alert">
                <TriangleAlert size={16} aria-hidden="true" />
                <span>{submitError}</span>
              </div>
            ) : null}
          </div>

          <footer className="modal-foot confirm-dl-foot">
            <button
              type="button"
              className="btn btn-secondary confirm-later"
              onClick={() => void handleSubmit(false)}
              disabled={busy || folderBusy}
            >
              {submitting === "later" ? (
                <LoaderCircle size={15} className="spin" aria-hidden="true" />
              ) : (
                <Clock size={15} aria-hidden="true" />
              )}
              {t("confirmDownload.downloadLater")}
              <ChevronDown size={14} className="confirm-later-chevron" aria-hidden="true" />
            </button>
            <span className="modal-foot-spacer" />
            <button
              type="button"
              className="btn btn-ghost"
              onClick={() => void handleCancel()}
              disabled={busy}
            >
              {t("common.cancel")}
            </button>
            <button
              type="button"
              className="btn btn-primary confirm-start"
              onClick={() => void handleSubmit(true)}
              disabled={busy || folderBusy}
            >
              {submitting === "start" ? (
                <LoaderCircle size={16} className="spin" aria-hidden="true" />
              ) : (
                <Download size={16} aria-hidden="true" />
              )}
              {t("confirmDownload.start")}
            </button>
          </footer>
        </>
      )}
    </Modal>
  );
}
