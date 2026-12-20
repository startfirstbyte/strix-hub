import { toolLabel } from "../../lib/activity";

/** One tool call as text: the provider's title when it wrote one, else the short command; hover shows the full command. */
export function ToolText({ run, className, suffix }: {
  run: { detail: string; title?: string | null };
  className?: string;
  suffix?: string;
}) {
  const { text, hover, titled } = toolLabel(run);
  const classes = [className, "mono", titled && "tool-title"].filter(Boolean).join(" ");
  return <span className={classes} title={hover}>{text}{suffix}</span>;
}
