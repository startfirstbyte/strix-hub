import { useEffect, useRef, useState } from "react";
import { hub, type Member } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { clearSentDraft, loadDraft, saveDraft } from "../chatDrafts";
import PermissionModeMenu, { type PermissionModeMenuProps } from "../PermissionModeMenu";
import AttachmentStrip from "./AttachmentStrip";
import MentionSuggestions from "./MentionSuggestions";
import type { ReadyFile, useAttachments } from "./useAttachments";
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
  attachments: ReturnType<typeof useAttachments>;
  onError: (message: string | null) => void;
  onSent: (hasAttachments: boolean) => void;
}) {
  const [text, setText] = useState(() => loadDraft(code));
  const [sending, setSending] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const mounted = useRef(true);
  const roomRef = useRef(code);

  function edit(value: string) {
    setText(value);
    saveDraft(code, value);
  }

  const mentions = useMentions({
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

  useEffect(() => {
    if (roomRef.current === code) return;
    roomRef.current = code;
    setText(loadDraft(code));
    mentions.resetMentions();
  }, [code]);

  const { pending, readyFiles, hasUploading, addFiles, removePending, retryPending, handlePaste, markSending, clearSent, restoreUnsent } =
    attachments;

  async function send() {
    const t = text.trim();
    if ((!t && readyFiles.length === 0) || sending || hasUploading || permissionMode?.isSaving()) return;
    setSending(true);
    onError(null);
    const room = code;
    const clearDraft = clearSentDraft(room);
    const composerIsActive = () => mounted.current && roomRef.current === room;
    const sentIds = readyFiles.map((file) => file.attachment.id);
    const sentLocalIds = new Set(readyFiles.map((p) => p.localId));
    markSending(sentLocalIds);
    try {
      await hub.say(room, t, sentIds);
      const cleared = clearDraft();
      if (!composerIsActive()) return;
      if (cleared) {
        setText("");
        mentions.resetMentions();
      }
      clearSent(readyFiles as ReadyFile[], sentLocalIds);
      onSent(sentIds.length > 0);
    } catch (e) {
      restoreUnsent(room, readyFiles as ReadyFile[], composerIsActive());
      if (composerIsActive()) onError(String(e));
    } finally {
      if (composerIsActive()) setSending(false);
    }
  }

  const placeholder = composerPlaceholder({ isLabels, compact, master });

  return (
    <div className="composer">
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
      <AttachmentStrip pending={pending} sending={sending} onRetry={retryPending} onRemove={removePending} />
      <MentionSuggestions
        suggestOpen={mentions.suggestOpen}
        suggestMatches={mentions.suggestMatches}
        activeSuggestIdx={mentions.activeSuggestIdx}
        isLabels={isLabels}
        compact={compact}
        providers={providers}
        onHover={mentions.setSuggestIdx}
        onSelectAutocomplete={mentions.insertAutocompleteMention}
        onSelectChip={mentions.insertChipMention}
      />
      <form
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
        <button
          type="button"
          className="btn icon-btn"
          aria-label="Attach files"
          title={hasFolder === false ? "Room has no project folder" : "Attach files (or paste/drop)"}
          onClick={() => fileInput.current?.click()}
        >
          {Icon.paperclip(18)}
        </button>
        <label htmlFor="msg" className="sr">
          Message
        </label>
        <textarea
          ref={inputRef}
          id="msg"
          className="field"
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
        {permissionMode && <PermissionModeMenu {...permissionMode} />}
        <button
          className="pri icon-btn"
          style={{ padding: 0, display: "inline-flex", alignItems: "center", justifyContent: "center" }}
          aria-label="Send"
          disabled={sending || hasUploading || permissionMode?.saving || (!text.trim() && readyFiles.length === 0)}
        >
          {Icon.send()}
        </button>
      </form>
      {permissionMode?.error ? (
        <div className="composer-hint err" role="alert">
          {permissionMode.error}
        </div>
      ) : (
        permissionMode?.working && <div className="composer-hint">Permission mode changes apply to the next turn.</div>
      )}
      {isLabels && master && !compact && (
        <div className="composer-hint">Without @, your message goes to {master.label} (Master).</div>
      )}
    </div>
  );
}
