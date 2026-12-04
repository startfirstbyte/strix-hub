import { useState } from "react";
import Nav from "./components/navigator/Nav";
import Lobby from "./components/workspace/Lobby";
import Room from "./components/workspace/Room";
import Connections from "./components/workspace/Connections";
import { hub, type RoomInfo } from "./lib/api";
import { usePoll } from "./stores/poll";

export type View = { kind: "lobby" } | { kind: "room"; code: string } | { kind: "connections" };

export default function App() {
  const [view, setView] = useState<View>({ kind: "lobby" });
  const rooms = usePoll<RoomInfo[]>(() => hub.rooms(), 5000, []);
  return (
    <div className="app">
      <Nav rooms={rooms.data ?? []} error={rooms.error} view={view} onView={setView} />
      <div className="main">
        {view.kind === "lobby" && (
          <Lobby
            onCreated={(r) => {
              void rooms.reload();
              setView({ kind: "room", code: r.code });
            }}
          />
        )}
        {view.kind === "room" && <Room key={view.code} code={view.code} />}
        {view.kind === "connections" && <Connections />}
      </div>
    </div>
  );
}
