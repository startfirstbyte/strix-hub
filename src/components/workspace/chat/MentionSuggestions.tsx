import type { Member, ProjectFile } from "../../../lib/api";

const PROVIDER_COLOR_CLASS: Record<string, string> = {
  codex: "c-codex",
  claude_code: "c-claude",
  antigravity: "c-agy",
};

function providerColorClass(app: string | null | undefined): string {
  return (app && PROVIDER_COLOR_CLASS[app]) || "c-agy";
}

export default function MentionSuggestions({
  suggestOpen,
  suggestMatches,
  activeSuggestIdx,
  isLabels,
  compact,
  providers,
  onHover,
  fileMatches,
  showProjectFiles,
  onSelect,
  onSelectChip,
}: {
  suggestOpen: boolean;
  suggestMatches: Member[];
  activeSuggestIdx: number;
  isLabels?: boolean;
  compact?: boolean;
  providers: Member[];
  onHover: (idx: number) => void;
  fileMatches: ProjectFile[];
  showProjectFiles: boolean;
  onSelect: (index: number) => void;
  onSelectChip: (label: string) => void;
}) {
  if (suggestOpen) {
    return (
      <div className="suggest-bar" role="listbox" aria-label="Mention a provider, role or project file">
        {suggestMatches.map((m, i) => {
          const labelsText = m.labels?.length ? m.labels.map((l) => l.name).join(", ") : "No labels";
          return (
            <button
              key={m.id}
              type="button"
              className="sug"
              role="option"
              aria-selected={i === activeSuggestIdx}
              onMouseEnter={() => onHover(i)}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => onSelect(i)}
            >
              <span className={`pdot ${providerColorClass(m.app)}`} />
              <b>@{isLabels ? m.label : m.role?.replace(/\s/g, "")}</b>
              <span className="muted">{m.master ? `Master · ${labelsText}` : labelsText}</span>
            </button>
          );
        })}
        {fileMatches.map((file, index) => {
          const i = suggestMatches.length + index;
          return (
            <button key={file.path} type="button" className="sug" role="option"
              aria-selected={i === activeSuggestIdx} onMouseEnter={() => onHover(i)}
              onMouseDown={event => event.preventDefault()} onClick={() => onSelect(i)}>
              <b>{file.name}</b><span className="muted">{file.path}</span>
            </button>
          );
        })}
        {showProjectFiles && (
          <button type="button" className="sug" role="option"
            aria-selected={activeSuggestIdx === suggestMatches.length + fileMatches.length}
            onMouseEnter={() => onHover(suggestMatches.length + fileMatches.length)}
            onMouseDown={event => event.preventDefault()}
            onClick={() => onSelect(suggestMatches.length + fileMatches.length)}>Browse project folder…</button>
        )}
      </div>
    );
  }

  if (isLabels && compact && providers.length > 0) {
    return (
      <div className="suggest-bar" aria-label="Mention a provider">
        {providers.map((m) => (
          <button
            key={m.id}
            type="button"
            className="sug-chip"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => onSelectChip(m.label)}
          >
            <span className={`pdot ${providerColorClass(m.app)}`} />
            @{m.label}
          </button>
        ))}
      </div>
    );
  }

  return null;
}
