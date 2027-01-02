import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { hub, type Member, type ProjectFile } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { clearSentDraft, loadDraft, saveDraft } from "../chatDrafts";
import PermissionModeMenu, { type PermissionModeMenuProps } from "../PermissionModeMenu";
import AttachmentStrip from "./AttachmentStrip";
import { beginSend, onAttachmentDraftEvent } from "./attachmentDrafts";
import MentionSuggestions from "./MentionSuggestions";
import ProjectPicker, { SensitiveFileDialog } from "./ProjectPicker";
import type { useAttachments } from "./useAttachments";
import PermissionModeHint, { type OutdatedTurn } from "./PermissionModeHint";
import { useComposerDock } from "./useComposerDock";
import { useMentions } from "./useMentions";

function composerPlaceholder({ compact, master }: { compact?: boolean; master?: Member }): string {
  if (compact) {
    return master ? `Message ${master.label}, or @` : "Message, or @";
  }
  return master
    ? `Message ${master.label} (Master), or @Claude / @Antigravity (paste image or drop files)`
    : "Message the room (paste image or drop files)";
}

export default function Composer({
  code,
  compact,
  hasFolder,
  general,
  master,
  providers,
  permissionMode,
  error,
  loadErrors,
  queued,
  prompt,
  attachments,
  onError,
  onSent,
}: {
  code: string;
  compact?: boolean;
  hasFolder?: boolean;
  general?: boolean;
  master?: Member;
  providers: Member[];
  permissionMode?: PermissionModeMenuProps & { isSaving: () => boolean; outdatedTurn?: OutdatedTurn };
  error: string | null;
  loadErrors: string[];
  queued: ReactNode;
  /** A question waiting for the user, shown above the message box. */
  prompt?: ReactNode;
  attachments: ReturnType<typeof useAttachments>;
  onError: (message: string | null) => void;
  onSent: (hasAttachments: boolean) => void;
}) {
  const [text, setText] = useState(() => loadDraft(code));
  const [pickerOpen, setPickerOpen] = useState(false);
  const [confirmation, setConfirmation] = useState<{ files: ProjectFile[]; mention?: ProjectFile }>();
  const attachMenu = useRef<HTMLDetailsElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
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
    providers,
    inputRef,
    onEdit: edit,
  });

  const { pending, sending, readyFiles, hasUploading, addFiles, removePending, retryPending, handlePaste } = attachments;

  // A send can settle after its composer is gone, so the mounted one reacts to it. A layout effect
  // subscribes in the same commit that read the draft, leaving no gap to miss the result.
  useLayoutEffect(() => onAttachmentDraftEvent(code, (event) => {
    if (event.kind === "sendFailed") onError(event.error);
    if (event.kind !== "sent") return;
    if (event.draftCleared) {
      setText("");
      mentions.resetMentions();
    }
    onSent(event.hasAttachments);
  }));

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
    if ((!t && readyFiles.length === 0) || hasUploading || permissionMode?.isSaving()) return;
    // Refused while the room is already sending, even if an earlier composer started that send.
    const sendState = beginSend(code);
    if (!sendState) return;
    onError(null);
    const clearDraft = clearSentDraft(code);
    try {
      await hub.say(code, t, readyFiles.map((file) => file.attachment.id));
      sendState.succeed(readyFiles, clearDraft());
    } catch (e) {
      sendState.fail(String(e));
    }
  }

  const placeholder = composerPlaceholder({ compact, master });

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
      {prompt}
      <MentionSuggestions
        suggestOpen={mentions.suggestOpen}
        suggestMatches={mentions.suggestMatches}
        activeSuggestIdx={mentions.activeSuggestIdx}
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
              {!general && (
                <>
                  <button type="button" className="btn" disabled={!hasFolder}
                    aria-describedby={!hasFolder ? "missing-project-folder" : undefined}
                    onClick={openPicker}>From project folder</button>
                  {!hasFolder && <small id="missing-project-folder">Set a project folder for this room to link files.</small>}
                </>
              )}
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
      {permissionMode && <PermissionModeHint error={permissionMode.error} working={permissionMode.working}
        fullAccessTurn={permissionMode.fullAccessTurn} outdatedTurn={permissionMode.outdatedTurn} />}
    </div>
  );
}
