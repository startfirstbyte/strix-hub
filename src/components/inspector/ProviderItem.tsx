import type { ReactNode } from "react";
import { Icon, ProviderBadge } from "../../lib/icons";

/** Put focus back on a row whose button is about to be disabled or removed. */
export function focusRow(inside: Element) {
  inside.closest(".prov-item")?.querySelector<HTMLButtonElement>(".prov-line")?.focus();
}

/** One provider in the room menu: a summary row that opens its settings in place. */
export default function ProviderItem(props: {
  app: string;
  name: string;
  summary: string;
  summaryError?: boolean;
  master?: boolean;
  missing?: boolean;
  open: boolean;
  onToggle: () => void;
  status?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className={props.open ? "prov-item is-open" : "prov-item"}>
      <button
        type="button"
        className={props.missing ? "prov-line is-missing" : "prov-line"}
        aria-expanded={props.open}
        onClick={props.onToggle}
      >
        <ProviderBadge name={props.app} />
        <span className="prov-line-text">
          <span className="prov-line-name">
            {props.name}
            {props.master && (
              <span role="img" aria-label="Master" title="Master">{Icon.star(12, true)}</span>
            )}
          </span>
          <span className={props.summaryError ? "prov-line-sub is-err" : "prov-line-sub"}>{props.summary}</span>
        </span>
        {props.status}
        {!props.missing && <span className="prov-line-chev">{Icon.chevronDown(12)}</span>}
      </button>
      {props.open && <div className="prov-body">{props.children}</div>}
    </div>
  );
}
