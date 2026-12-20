import type { RoomModelUsage, RoomUsage } from "../../lib/api";
import { PROVIDERS } from "../../lib/providers";
import type { useRoomUsage } from "../../stores/roomUsage";
import { claudeTotal, listPrice, modelDetails, modelName, tokenCount, unmeasuredText } from "./usage";

/** Tokens by model over the finished turns of this room. */
export default function RoomUsageSection({ usage }: { usage: ReturnType<typeof useRoomUsage> }) {
  const { data, error } = usage;
  return (
    <div className="usage-provider" role="group" aria-label="This room">
      <div className="usage-name">
        This room
        <span className="usage-meta">Tokens by model</span>
      </div>
      {error && <div className="usage-note">Could not read room usage: {error}</div>}
      {!data && !error && <div className="usage-note">Checking…</div>}
      {data && <RoomUsageBody usage={data} />}
    </div>
  );
}

function RoomUsageBody({ usage }: { usage: RoomUsage }) {
  const { models, unmeasured } = usage;
  const uncounted = unmeasuredText(unmeasured);
  if (models.length === 0 && !uncounted) return <div className="usage-note">No turns yet.</div>;
  return (
    <>
      {models.length > 0 && <ModelTable models={models} />}
      {models.length > 0 && (
        <div className="usage-note">
          Input includes cached tokens. List price is the API price, not your plan&apos;s bill.
        </div>
      )}
      {uncounted && <div className="usage-note">{uncounted}</div>}
    </>
  );
}

function ModelTable({ models }: { models: RoomModelUsage[] }) {
  const total = claudeTotal(models);
  return (
    <table className="usage-table">
      <thead>
        <tr>
          <th scope="col">Model</th>
          <th scope="col" className="usage-num">Input</th>
          <th scope="col" className="usage-num">Output</th>
          <th scope="col" className="usage-num">List price</th>
        </tr>
      </thead>
      <tbody>
        {models.map((usage) => {
          const meta = PROVIDERS.find((item) => item.id === usage.provider);
          return (
            <tr key={`${usage.provider}:${usage.model ?? ""}`} title={modelDetails(usage)}>
              <th scope="row" className="usage-model">
                <span className={`pdot-sm ${meta?.dotClass ?? ""}`} aria-hidden="true" />
                {modelName(usage.model)}
              </th>
              <td className="usage-num">{tokenCount(usage.input_tokens)}</td>
              <td className="usage-num">{tokenCount(usage.output_tokens)}</td>
              <td className="usage-num">{listPrice(usage.cost_usd)}</td>
            </tr>
          );
        })}
      </tbody>
      {total !== null && (
        <tfoot>
          <tr>
            <th scope="row" colSpan={3}>Claude total</th>
            <td className="usage-num">{listPrice(total)}</td>
          </tr>
        </tfoot>
      )}
    </table>
  );
}
