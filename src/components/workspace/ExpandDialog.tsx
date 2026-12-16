import { useLayoutEffect, useRef, type KeyboardEvent, type ReactNode } from "react";

export default function ExpandDialog({ title, actions, children, onClose }: {
  title: string;
  actions: ReactNode;
  children: ReactNode;
  onClose: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);

  function cycleFocus(event: KeyboardEvent<HTMLDialogElement>) {
    if (event.key !== "Tab") return;
    // WebKit can skip buttons during native keyboard navigation on macOS.
    const controls = Array.from(event.currentTarget.querySelectorAll<HTMLElement>("button:enabled, [tabindex='0']"));
    const index = controls.findIndex((control) => control === document.activeElement);
    const next = index < 0 ? 0 : (index + (event.shiftKey ? -1 : 1) + controls.length) % controls.length;
    event.preventDefault();
    controls[next]?.focus();
  }

  return (
    <dialog ref={ref} className="expand-dialog" aria-label={title} onKeyDown={cycleFocus}
      onCancel={(event) => { event.preventDefault(); onClose(); }}
      onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
      <div className="md-frame">
        <div className="md-frame-head">
          <span>{title}</span>
          {actions}
          <button className="mini-act" type="button" onClick={onClose}>Close</button>
        </div>
        {children}
      </div>
    </dialog>
  );
}
