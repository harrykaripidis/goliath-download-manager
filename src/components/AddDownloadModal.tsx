import { useId, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import {
  ArrowDownToLine,
  Check,
  ClipboardPaste,
  Copy,
  FileText,
  LoaderCircle,
  Sparkles,
  TriangleAlert,
  Upload,
  X,
} from "lucide-react";
import { useI18n } from "../i18n";
import { api } from "../lib/api";
import { CATEGORIES } from "../lib/categories";
import { localizeError } from "../lib/errors";
import { parseUrlList } from "../lib/urls";
import type { AddDownloadsRequest, Category, DownloadItem } from "../lib/types";
import { useToast } from "./Toast";
import { Modal } from "./Modal";
import { Switch } from "./Switch";
import { CategoryTile } from "./CategoryIcon";

function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  return /mac|iphone|ipad|ipod/i.test(nav.userAgentData?.platform || nav.platform || nav.userAgent || "");
}

export interface AddDownloadModalProps {
  onClose: () => void;
  addDownloads: (request: AddDownloadsRequest) => Promise<DownloadItem[]>;
  onCreated: (items: DownloadItem[]) => void;
}

export function AddDownloadModal({ onClose, addDownloads, onCreated }: AddDownloadModalProps) {
  const { t } = useI18n();
  const toast = useToast();
  const titleId = useId();
  const subtitleId = useId();
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  const [text, setText] = useState("");
  const [filename, setFilename] = useState("");
  const [category, setCategory] = useState<Category | null>(null);
  const [startNow, setStartNow] = useState(true);
  const [submitting, setSubmitting] = useState(false);
  const [pasting, setPasting] = useState(false);
  const [imported, setImported] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const parsed = useMemo(() => parseUrlList(text), [text]);
  const validCount = parsed.urls.length;
  const single = validCount === 1;

  const appendSnippet = (snippet: string): string => {
    const base = text.replace(/\s+$/, "");
    return base ? `${base}\n${snippet}` : snippet;
  };

  const focusTextareaEnd = () => {
    window.setTimeout(() => {
      const el = textareaRef.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(el.value.length, el.value.length);
    }, 30);
  };

  const handlePaste = async () => {
    if (pasting) return;
    setPasting(true);
    try {
      const clip = await api.readClipboardText();
      if (!clip || !clip.trim()) {
        toast.info(t("toast.clipboardEmpty"));
        return;
      }
      const combined = appendSnippet(clip.trim());
      const added = parseUrlList(combined).urls.length - validCount;
      setText(combined);
      setError(null);
      if (added > 0) toast.success(t("toast.pasted", { count: added }));
      else toast.info(t("toast.pasteNothing"));
      focusTextareaEnd();
    } catch {
      toast.error(t("toast.clipboardFailed"));
    } finally {
      setPasting(false);
    }
  };

  const handleFileChosen = async (file: File | null | undefined) => {
    if (!file) return;
    try {
      const content = await file.text();
      const found = parseUrlList(content).urls.length;
      if (found === 0) {
        toast.info(t("toast.importEmpty"));
        return;
      }
      setText(appendSnippet(content.trim()));
      setImported(true);
      setError(null);
      toast.success(t("toast.imported", { count: found, name: file.name }));
      focusTextareaEnd();
    } catch {
      toast.error(t("toast.importFailed"));
    }
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (submitting) return;
    if (validCount === 0) {
      setError(t("add.errorNone"));
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      const request: AddDownloadsRequest = {
        urls: parsed.urls,
        category,
        start: startNow,
        filename: single && filename.trim() ? filename.trim() : null,
        source: imported ? "import" : "manual",
      };
      const created = await addDownloads(request);
      if (!created || created.length === 0) {
        setError(t("errors.duplicate"));
        setSubmitting(false);
        return;
      }
      onCreated(created);
    } catch (err) {
      setError(t("add.errorGeneric", { detail: localizeError(err, t) }));
      setSubmitting(false);
    }
  };

  const handleTextareaKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
      e.preventDefault();
      e.currentTarget.form?.requestSubmit();
    }
  };

  const safeClose = () => {
    if (!submitting) onClose();
  };

  const modKey = isMacPlatform() ? "⌘" : "Ctrl";
  const submitLabel = validCount > 1 ? t("add.submitCount", { count: validCount }) : t("add.submit");

  return (
    <Modal onClose={safeClose} labelledBy={titleId} describedBy={subtitleId} size="lg">
      <form className="add-form" onSubmit={(e) => void handleSubmit(e)} noValidate>
        <header className="modal-head">
          <div className="modal-head-icon" aria-hidden="true">
            <ArrowDownToLine size={20} strokeWidth={2.3} />
          </div>
          <div className="modal-head-text">
            <h2 id={titleId} className="modal-title">
              {t("add.title")}
            </h2>
            <p id={subtitleId} className="modal-subtitle">
              {t("add.subtitle")}
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={safeClose}
            aria-label={t("add.close")}
            title={t("common.close")}
            disabled={submitting}
          >
            <X size={18} />
          </button>
        </header>

        <div className="modal-body add-body">
          {/* URLs */}
          <div className="field">
            <div className="field-head">
              <label className="field-label" htmlFor="add-urls">
                {t("add.urlsLabel")}
              </label>
              <div className="field-tools">
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={() => void handlePaste()}
                  disabled={pasting || submitting}
                >
                  {pasting ? (
                    <LoaderCircle size={14} className="spin" aria-hidden="true" />
                  ) : (
                    <ClipboardPaste size={14} aria-hidden="true" />
                  )}
                  {t("add.paste")}
                </button>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={() => fileRef.current?.click()}
                  disabled={submitting}
                >
                  <Upload size={14} aria-hidden="true" />
                  {t("add.import")}
                </button>
                <input
                  ref={fileRef}
                  type="file"
                  accept=".txt,text/plain"
                  className="sr-only"
                  tabIndex={-1}
                  aria-hidden="true"
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    e.target.value = "";
                    void handleFileChosen(file);
                  }}
                />
              </div>
            </div>
            <textarea
              id="add-urls"
              ref={textareaRef}
              className="textarea add-textarea"
              value={text}
              onChange={(e) => {
                setText(e.target.value);
                if (error) setError(null);
              }}
              onKeyDown={handleTextareaKeyDown}
              placeholder={t("add.urlsPlaceholder")}
              rows={6}
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              data-autofocus
              aria-describedby="add-urls-hint"
            />
            <div className="add-hints" id="add-urls-hint">
              {parsed.total === 0 ? (
                <span className="hint-chip is-muted">
                  <FileText size={13} aria-hidden="true" />
                  {t("add.emptyHint")}
                </span>
              ) : (
                <>
                  {validCount > 0 ? (
                    <span className="hint-chip is-success">
                      <Check size={13} aria-hidden="true" />
                      {t("add.valid", { count: validCount })}
                    </span>
                  ) : null}
                  {parsed.invalid.length > 0 ? (
                    <span className="hint-chip is-warning" title={parsed.invalid[0]}>
                      <TriangleAlert size={13} aria-hidden="true" />
                      {t("add.invalid", { count: parsed.invalid.length })}
                    </span>
                  ) : null}
                  {parsed.duplicates.length > 0 ? (
                    <span className="hint-chip is-muted" title={parsed.duplicates[0]}>
                      <Copy size={13} aria-hidden="true" />
                      {t("add.duplicates", { count: parsed.duplicates.length })}
                    </span>
                  ) : null}
                </>
              )}
            </div>
            {parsed.invalid.length > 0 ? <p className="field-hint">{t("add.invalidHint")}</p> : null}
          </div>

          {/* Category */}
          <div className="field">
            <span className="field-label" id="add-category-label">
              {t("add.categoryLabel")}
            </span>
            <div className="cat-picker" role="group" aria-labelledby="add-category-label">
              <button
                type="button"
                className={`cat-pick${category === null ? " is-active" : ""}`}
                aria-pressed={category === null}
                onClick={() => setCategory(null)}
              >
                <span className="cat-pick-auto" aria-hidden="true">
                  <Sparkles size={15} />
                </span>
                <span className="cat-pick-label">{t("add.categoryAuto")}</span>
              </button>
              {CATEGORIES.map((c) => (
                <button
                  key={c}
                  type="button"
                  className={`cat-pick${category === c ? " is-active" : ""}`}
                  aria-pressed={category === c}
                  onClick={() => setCategory(c)}
                >
                  <CategoryTile category={c} size="xs" />
                  <span className="cat-pick-label">{t(`categories.${c}`)}</span>
                </button>
              ))}
            </div>
            <p className="field-hint">{t("add.categoryHint")}</p>
          </div>

          {/* Filename + start now */}
          <div className="add-grid">
            <div className="field">
              <label className="field-label" htmlFor="add-filename">
                {t("add.filenameLabel")}
                <span className="field-optional">{t("add.filenameOptional")}</span>
              </label>
              <input
                id="add-filename"
                type="text"
                className="input"
                value={filename}
                onChange={(e) => setFilename(e.target.value)}
                placeholder={t("add.filenamePlaceholder")}
                disabled={!single || submitting}
                spellCheck={false}
                autoComplete="off"
              />
              <p className="field-hint">{single ? t("add.filenameHint") : t("add.filenameMultiHint")}</p>
            </div>

            <div className="add-toggle-card">
              <div className="add-toggle-text">
                <span className="field-label">{t("add.startNow")}</span>
                <p className="field-hint">{t("add.startNowHint")}</p>
              </div>
              <Switch
                checked={startNow}
                onChange={setStartNow}
                label={t("add.startNow")}
                disabled={submitting}
              />
            </div>
          </div>

          {error ? (
            <div className="form-error" role="alert">
              <TriangleAlert size={16} aria-hidden="true" />
              <span>{error}</span>
            </div>
          ) : null}
        </div>

        <footer className="modal-foot">
          <span className="modal-shortcut">
            <kbd className="kbd">{modKey}</kbd>
            <span aria-hidden="true">+</span>
            <kbd className="kbd">Enter</kbd>
          </span>
          <span className="modal-foot-spacer" />
          <button type="button" className="btn btn-ghost" onClick={safeClose} disabled={submitting}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="btn btn-primary" disabled={submitting}>
            {submitting ? (
              <LoaderCircle size={16} className="spin" aria-hidden="true" />
            ) : (
              <ArrowDownToLine size={16} aria-hidden="true" />
            )}
            {submitLabel}
          </button>
        </footer>
      </form>
    </Modal>
  );
}
