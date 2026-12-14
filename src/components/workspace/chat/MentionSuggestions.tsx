import type { Member } from "../../../lib/api";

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
  onSelectAutocomplete,
  onSelectChip,
}: {
  suggestOpen: boolean;
  suggestMatches: Member[];
  activeSuggestIdx: number;
  isLabels?: boolean;
  compact?: boolean;
  providers: Member[];
  onHover: (idx: number) => void;
  onSelectAutocomplete: (label: string) => void;
  onSelectChip: (label: string) => void;
}) {
  if (suggestOpen) {
    return (
      <div className="suggest-bar" role="listbox" aria-label="Mention a provider">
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
              onClick={() => onSelectAutocomplete(m.label)}
            >
              <span className={`pdot ${providerColorClass(m.app)}`} />
              <b>@{m.label}</b>
              <span className="muted">{m.master ? `Master · ${labelsText}` : labelsText}</span>
            </button>
          );
        })}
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
