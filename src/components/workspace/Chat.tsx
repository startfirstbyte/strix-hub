import { useMemo, useRef, useState } from "react";
import { hub, type Attachment, type Member, type MessageSkill, type PermissionRequest, type QueuedRequest } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { HIDDEN_CRITICAL_POLL_MS, useHubQuery } from "../../stores/hubQueries";
import { type PermissionModeMenuProps } from "./PermissionModeMenu";
import { useRoomMessages } from "./useRoomMessages";
import Composer from "./chat/Composer";
import Timeline from "./chat/Timeline";
import QueuedMessages from "./chat/QueuedMessages";
import QuestionPrompt, { type QuestionPromptHandle } from "./chat/QuestionPrompt";
import { answerMessage, useQuestions, type PendingQuestion } from "./chat/useQuestions";
import { groupQueuedMessages } from "./chat/queueStatus";
import { useAttachments } from "./chat/useAttachments";
import SkillRevisionModal from "./skills/SkillRevisionModal";
import type { FileRef } from "../../lib/reply";

export type ChatEvent =
  | { kind: "messageSent"; hasAttachments: boolean }
  | { kind: "uploadDiscarded" }
  | { kind: "taskUpdated" };

export type ChatProps = {
  code: string;
  members: Member[];
  files: Attachment[];
  permissions: PermissionRequest[];
  /** Room data that failed to refresh, so cards and requests on screen may be missing or stale. */
  loadErrors?: readonly string[];
  /** Saved requests that have not started yet. */
  queued?: readonly QueuedRequest[];
  /** Opens New Room with a worktree of this room's project; absent when it cannot have one. */
  onOpenWorktree?: () => void;
  onPermissionDecided: () => Promise<boolean>;
  compact?: boolean;
  hasFolder?: boolean;
  general?: boolean;
  permissionMode?: PermissionModeMenuProps & { isSaving: () => boolean };
  onChatEvent: (event: ChatEvent) => void;
  onOpenFile: (f: Attachment) => void;
  /** Click the chip file in the agent's message: view the contents of the file on the machine. */
  onOpenPath: (f: FileRef) => void;
};

/** State here and below belongs to one room: the caller must remount it (`key={code}`) when `code` changes. */
export default function Chat(props: ChatProps) {
  const { code } = props;
  const { messages, error: messagesError, loading } = useRoomMessages(code);
  const queued = useMemo(() => groupQueuedMessages(props.queued ?? []), [props.queued]);
  const messagesById = useMemo(() => new Map(messages.map((message) => [message.id, message])), [messages]);
  const tasks = useHubQuery(["room", code, "tasks"], () => hub.tasks(code), 2000, {
    hidden: HIDDEN_CRITICAL_POLL_MS,
  });
  const [error, setError] = useState<string | null>(null);
  const [openSkill, setOpenSkill] = useState<MessageSkill | null>(null);
  const stick = useRef(true);
  const shell = useRef<HTMLDivElement>(null);
  const prompt = useRef<QuestionPromptHandle>(null);
  const questions = useQuestions(code, tasks.data, props.members);

  const attachments = useAttachments({
    code,
    hasFolder: props.hasFolder,
    general: props.general,
    onUploadDiscarded: () => props.onChatEvent({ kind: "uploadDiscarded" }),
    onError: setError,
  });

  /** The composer's draft is left alone: the answer is its own message. */
  async function answerQuestion(question: PendingQuestion, answer: string) {
    await hub.say(code, answerMessage(question.member, answer));
    questions.hide(question.key);
    stick.current = true;
    props.onChatEvent({ kind: "messageSent", hasAttachments: false });
  }

  function showQuestion(taskId: number) {
    const key = questions.unhide(taskId);
    if (key !== undefined) prompt.current?.show(key);
  }

  /** The task's "Show question" button if it is on screen, else the message box. */
  function focusAfterQuestion(taskId: number | null) {
    const link = taskId === null ? null : shell.current?.querySelector<HTMLElement>(`[data-show-question="${taskId}"]`);
    (link ?? shell.current?.querySelector<HTMLElement>("#msg"))?.focus({ preventScroll: true });
  }

  async function sendNow(request: QueuedRequest) {
    setError(null);
    try {
      await hub.sendNow(request.member_id, request.message_id);
    } catch (e) {
      setError(String(e));
    }
    props.onChatEvent({ kind: "taskUpdated" });
  }

  const providers = props.members.filter((m) => m.status !== "removed");
  const master = providers.find((m) => m.master);
  const loadErrors = [
    ...(messagesError ? [`Could not load messages: ${messagesError}`] : []),
    ...(tasks.error ? [`Could not load tasks: ${tasks.error}`] : []),
    ...(props.loadErrors ?? []),
  ];

  return (
    <div className="chat-shell" ref={shell} {...attachments.dragProps}>
      {attachments.dragging && (
        <div className="drop-overlay" aria-hidden="true">
          <div className="drop-box">
            {Icon.paperclip(24)}
            <span>Drop files or images here to attach</span>
          </div>
        </div>
      )}
      <Timeline
        members={props.members}
        files={props.files}
        permissions={props.permissions}
        onPermissionDecided={props.onPermissionDecided}
        compact={props.compact}
        onChatEvent={props.onChatEvent}
        onOpenFile={props.onOpenFile}
        onOpenPath={props.onOpenPath}
        messages={messages}
        messagesById={messagesById}
        queued={queued}
        loading={loading}
        failed={!!messagesError}
        master={master}
        plans={tasks.data}
        hideTaskMessages={tasks.data !== null && !tasks.error}
        reloadTasks={tasks.reload}
        stickRef={stick}
        onOpenSkill={setOpenSkill}
        onError={setError}
        onShowQuestion={showQuestion}
      />
      <Composer
        code={code}
        compact={props.compact}
        hasFolder={props.hasFolder}
        general={props.general}
        master={master}
        providers={providers}
        permissionMode={props.permissionMode}
        error={error}
        loadErrors={loadErrors}
        queued={<QueuedMessages groups={queued} messages={messagesById} files={props.files}
          onOpenFile={props.onOpenFile} onOpenPath={props.onOpenPath} onSendNow={sendNow}
          onOpenWorktree={props.onOpenWorktree} />}
        prompt={<QuestionPrompt ref={prompt} questions={questions.questions} onSend={answerQuestion}
          onDismiss={(question) => questions.hide(question.key)} onFocusLeft={focusAfterQuestion}
          onOpenPath={props.onOpenPath} />}
        attachments={attachments}
        onError={setError}
        onSent={(hasAttachments) => {
          stick.current = true;
          props.onChatEvent({ kind: "messageSent", hasAttachments });
        }}
      />
      {openSkill && (
        <SkillRevisionModal
          key={`${openSkill.skill_id}-${openSkill.revision}`}
          skill={openSkill}
          onClose={() => setOpenSkill(null)}
        />
      )}
    </div>
  );
}
