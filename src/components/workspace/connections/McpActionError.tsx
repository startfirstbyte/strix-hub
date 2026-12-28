export default function McpActionError({ error, onDismiss }: { error: string | null; onDismiss: () => void }) {
  if (!error) return null;
  return (
    <div className="row mcp-wrap" role="alert">
      <span className="small err mcp-text">{error}</span>
      <button type="button" className="btn-sm" onClick={onDismiss}>
        Dismiss
      </button>
    </div>
  );
}
