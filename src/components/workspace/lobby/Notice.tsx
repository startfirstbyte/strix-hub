import type { ReactNode } from "react";
import { Icon } from "../../../lib/icons";

export default function Notice({ title, err = true, actions, children }: {
  title: string;
  err?: boolean;
  actions: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className={err ? "notice err" : "notice"} role="alert">
      {Icon.warning(18)}
      <div className="notice-body">
        <div>
          <strong>{title}</strong>
          <p className="small setup-notice-text">{children}</p>
        </div>
        <div className="notice-actions">{actions}</div>
      </div>
    </div>
  );
}
