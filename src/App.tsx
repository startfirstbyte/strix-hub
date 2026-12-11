import { useEffect, useState } from "react";
import Nav from "./components/navigator/Nav";
import { pruneDrafts } from "./components/workspace/Chat";
import Lobby from "./components/workspace/Lobby";
import Room from "./components/workspace/Room";
import Connections from "./components/workspace/Connections";
import Roles from "./components/workspace/Roles";
import { hub, type RoomInfo } from "./lib/api";
import { usePoll } from "./stores/poll";

export type View = { kind: "lobby" } | { kind: "room"; code: string } | { kind: "connections" } | { kind: "roles" };

export default function App() {
  const [view, setView] = useState<View>({ kind: "lobby" });
  const rooms = usePoll<RoomInfo[]>(() => hub.rooms(), 5000, []);
  // Only clean when you've loaded the room list, so the temporary error doesn't erase the tower.
  const openCodes = rooms.data?.map((r) => r.code).join(",");
  useEffect(() => {
    if (openCodes !== undefined) pruneDrafts(openCodes ? openCodes.split(",") : []);
  }, [openCodes]);
  return (
    <div className="app">
      <Nav rooms={rooms.data ?? []} error={rooms.error} view={view} onView={setView}
        onPin={async (code, pinned) => {
          await hub.setPinned(code, pinned);
          await rooms.reload();
        }} />
      <div className="main">
        {view.kind === "lobby" && (
          <Lobby
            onCreated={(r) => {
              void rooms.reload();
              setView({ kind: "room", code: r.code });
            }}
          />
        )}
        {view.kind === "room" && <Room key={view.code} code={view.code} onOpenRoles={() => setView({ kind: "roles" })} />}
        {view.kind === "connections" && <Connections />}
        {view.kind === "roles" && <Roles />}
      </div>
    </div>
  );
}
