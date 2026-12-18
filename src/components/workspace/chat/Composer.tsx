import { useEffect, useRef, useState, type ReactNode } from "react";
import { hub, type Member, type ProjectFile } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { clearSentDraft, loadDraft, saveDraft } from "../chatDrafts";
import PermissionModeMenu, { type PermissionModeMenuProps } from "../PermissionModeMenu";
import AttachmentStrip from "./AttachmentStrip";
import MentionSuggestions from "./MentionSuggestions";
import ProjectPicker, { SensitiveFileDialog } from "./ProjectPicker";
import type { useAttachments } from "./useAttachments";
import { useComposerDock } from "./useComposerDock";
import { useMentions } from "./useMentions";

function composerPlaceholder({
  isLabels,
  compact,
  master,
}: {
  isLabels?: boolean;
  compact?: boolean;
  master?: Member;
}): string {
  if (isLabels) {
    if (compact) {
      return master ? `Message ${master.label}, or @` : "Message, or @";
    }
    return master
      ? `Message ${master.label} (Master), or @Claude / @Antigravity (paste image or drop files)`
      : "Message the room (paste image or drop files)";
  }
  if (master) {
    return compact
      ? "Message Master, or @role (paste image or drop files)"
      : "Message Master, or @role to reach another agent (paste image or drop files)";
  }
  return compact ? "Message, or @role" : "Message the room, or @role to wake one agent (paste image or drop files)";
}

export default function Composer({
  code,
  isLabels,
  compact,
  hasFolder,
  master,
  providers,
  permissionMode,
  error,
  loadErrors,
  queued,
  attachments,
  onError,
  onSent,
}: {
  code: string;
  isLabels?: boolean;
  compact?: boolean;
  hasFolder?: boolean;
  master?: Member;
  providers: Member[];
  permissionMode?: PermissionModeMenuProps & { isSaving: () => boolean };
  error: string | null;
  loadErrors: string[];
  queued: ReactNode;
  attachments: ReturnType<typeof useAttachments>;
  onError: (message: string | null) => void;
  onSent: (hasAttachments: boolean) => void;
}) {
  const [text, setText] = useState(() => loadDraft(code));
  const [sending, setSending] = useState(false);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [confirmation, setConfirmation] = useState<{ files: ProjectFile[]; mention?: ProjectFile }>();
  const attachMenu = useRef<HTMLDetailsElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const mounted = useRef(true);
  const dockRef = useRef<HTMLDivElement>(null);
  useComposerDock(dockRef, inputRef, text);

  function edit(value: string) {
    setText(value);
    saveDraft(code, value);
  }

  const mentions = useMentions({
    code,
    hasFolder,
    onFile: file => chooseFiles([file], file),
    onBrowse: openPicker,
    text,
    isLabels,
    providers,
    inputRef,
    onEdit: edit,
  });

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const { pending, readyFiles, hasUploading, addFiles, removePending, retryPending, handlePaste, markSending, clearSent, restoreUnsent } =
    attachments;

  function focusMessage() {
    requestAnimationFrame(() => inputRef.current?.focus());
  }

  function openPicker() {
    if (attachMenu.current) attachMenu.current.open = false;
    setPickerOpen(true);
    mentions.dismissMention();
  }

  function applyFiles(files: ProjectFile[], mention: ProjectFile | undefined, confirmed: boolean) {
    attachments.addLinked(files, confirmed);
    if (mention) mentions.insertAutocompleteMention(mention.name);
    focusMessage();
  }

  function chooseFiles(files: ProjectFile[], mention?: ProjectFile) {
    setPickerOpen(false);
    if (files.some(file => file.sensitive)) {
      setConfirmation({ files, mention });
      return;
    }
    applyFiles(files, mention, false);
  }

  async function send() {
    const t = text.trim();
    if ((!t && readyFiles.length === 0) || sending || hasUploading || permissionMode?.isSaving()) return;
    setSending(true);
    onError(null);
    const room = code;
    const clearDraft = clearSentDraft(room);
    const sentIds = readyFiles.map((file) => file.attachment.id);
    const sentLocalIds = new Set(readyFiles.map((p) => p.localId));
    markSending(sentLocalIds);
    try {
      await hub.say(room, t, sentIds);
      const cleared = clearDraft();
      if (!mounted.current) return;
      if (cleared) {
        setText("");
        mentions.resetMentions();
      }
      clearSent(readyFiles, sentLocalIds);
      onSent(sentIds.length > 0);
    } catch (e) {
      restoreUnsent(readyFiles, mounted.current);
      if (mounted.current) onError(String(e));
    } finally {
      if (mounted.current) setSending(false);
    }
  }

  const placeholder = composerPlaceholder({ isLabels, compact, master });

  return (
    <div className="composer" ref={dockRef}>
      {error && (
        <p className="err small" role="alert" style={{ margin: "0 0 6px" }}>
          {error}{" "}
          <button
            type="button"
            className="attach-act"
            aria-label="Dismiss error"
            title="Dismiss"
            onClick={() => {
              onError(null);
              inputRef.current?.focus();
            }}
          >
            {Icon.x(14)}
          </button>
        </p>
      )}
      {loadErrors.map((message) => (
        <p key={message} className="err small" role="alert" style={{ margin: "0 0 6px" }}>
          {message}
        </p>
      ))}
      {queued}
      <MentionSuggestions
        suggestOpen={mentions.suggestOpen}
        suggestMatches={mentions.suggestMatches}
        activeSuggestIdx={mentions.activeSuggestIdx}
        isLabels={isLabels}
        compact={compact}
        providers={providers}
        onHover={mentions.setSuggestIdx}
        fileMatches={mentions.fileMatches}
        showProjectFiles={mentions.showProjectFiles}
        onSelect={mentions.selectSuggestion}
        onSelectChip={mentions.insertChipMention}
      />
      <form
        className="chat-composer"
        onSubmit={(e) => {
          e.preventDefault();
          void send();
        }}
      >
        <input
          ref={fileInput}
          type="file"
          multiple
          className="sr"
          tabIndex={-1}
          onChange={(e) => {
            const list = Array.from(e.target.files ?? []);
            if (list.length) addFiles(list);
            e.target.value = "";
          }}
        />
        <AttachmentStrip pending={pending} sending={sending} onRetry={retryPending} onRemove={removePending} />
        <label htmlFor="msg" className="sr">
          Message
        </label>
        <textarea
          ref={inputRef}
          id="msg"
          rows={1}
          value={text}
          placeholder={placeholder}
          onChange={(e) => {
            const el = e.currentTarget;
            edit(el.value);
            mentions.setCursor(el.selectionStart ?? el.value.length);
            mentions.setSuggestIdx(0);
          }}
          onSelect={(e) => mentions.setCursor(e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
          onClick={(e) => mentions.setCursor(e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
          onKeyUp={(e) => mentions.setCursor(e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
          onPaste={handlePaste}
          onKeyDown={(e) => {
            if (mentions.handleMentionKeyDown(e)) return;
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              void send();
            }
          }}
        />
        <div className="composer-actions">
          <details className="project-attach-menu" ref={attachMenu}
            onKeyDown={event => {
              if (event.key === "Escape" && attachMenu.current?.open) {
                attachMenu.current.open = false;
                focusMessage();
              }
            }}>
            <summary className="composer-attach" aria-label="Attach files" title="Attach files (or paste/drop)">
              {Icon.plus(16)}
            </summary>
            <div className="project-attach-options">
              <button type="button" className="btn" disabled={!hasFolder}
                aria-describedby={!hasFolder ? "missing-project-folder" : undefined}
                onClick={openPicker}>From project folder</button>
              {!hasFolder && <small id="missing-project-folder">Set a project folder for this room to link files.</small>}
              <button type="button" className="btn" onClick={() => {
                if (attachMenu.current) attachMenu.current.open = false;
                fileInput.current?.click();
              }}>From this computer</button>
            </div>
          </details>
          <div className="composer-submit">
            {permissionMode && <PermissionModeMenu {...permissionMode} />}
            <button
              className="composer-send"
              aria-label="Send"
              title="Send"
              disabled={sending || hasUploading || permissionMode?.saving || (!text.trim() && readyFiles.length === 0)}
            >
              {Icon.arrowUp(15)}
            </button>
          </div>
        </div>
      </form>
      {pickerOpen && <ProjectPicker code={code} onAdd={chooseFiles} onClose={() => {
        setPickerOpen(false);
        focusMessage();
      }} />}
      {confirmation && <SensitiveFileDialog files={confirmation.files.filter(file => file.sensitive)}
        onClose={() => { setConfirmation(undefined); focusMessage(); }}
        onConfirm={() => {
          applyFiles(confirmation.files, confirmation.mention, true);
          setConfirmation(undefined);
        }} />}
      {permissionMode?.error ? (
        <div className="composer-hint err" role="alert">
          {permissionMode.error}
        </div>
      ) : (
        permissionMode?.working && <div className="composer-hint">Permission mode changes apply to the next turn.</div>
      )}
    </div>
  );
}
