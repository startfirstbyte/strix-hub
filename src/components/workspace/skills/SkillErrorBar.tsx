/** A failed skill action, until the user dismisses it. */
export default function SkillErrorBar({ message, onDismiss }: { message: string; onDismiss: () => void }) {
  return (
    <div className="row skill-error-bar" role="alert">
      <span className="small err">{message}</span>
      <button type="button" className="btn-sm" onClick={onDismiss}>
        Dismiss
      </button>
    </div>
  );
}
