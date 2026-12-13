import { useEffect, useState } from "react";
import Nav, { AppHeader } from "./components/navigator/Nav";
import { pruneDrafts } from "./components/workspace/chatDrafts";
import Lobby from "./components/workspace/Lobby";
import Room from "./components/workspace/Room";
import Connections from "./components/workspace/Connections";
import Roles from "./components/workspace/Roles";
import { hub } from "./lib/api";
import { useHubQuery } from "./stores/hubQueries";

export type View = { kind: "lobby" } | { kind: "room"; code: string } | { kind: "connections" } | { kind: "roles" };

export default function App() {
  const [view, setView] = useState<View>({ kind: "lobby" });
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [roomHeader, setRoomHeader] = useState<HTMLDivElement | null>(null);
  const rooms = useHubQuery(["rooms"], hub.rooms, 5000);
  // Wait for the room list before pruning drafts for closed rooms.
  const openCodes = rooms.data?.map((r) => r.code).join(",");
  useEffect(() => {
    if (openCodes !== undefined) pruneDrafts(openCodes ? openCodes.split(",") : []);
  }, [openCodes]);
  return (
    <div className="app">
      <AppHeader open={sidebarOpen} onToggle={() => setSidebarOpen(open => !open)} roomHeader={setRoomHeader} />
      <div className="app-body">
        <Nav open={sidebarOpen} rooms={rooms.data ?? []} error={rooms.error} view={view} onView={setView}
          onPin={async (code, pinned) => {
            await hub.setPinned(code, pinned);
            await rooms.reload();
          }} />
        <main className="main">
          {view.kind === "lobby" && (
            <Lobby
              onCreated={(r) => {
                void rooms.reload();
                setView({ kind: "room", code: r.code });
              }}
            />
          )}
          {view.kind === "room" && <Room header={roomHeader} key={view.code} code={view.code} onOpenRoles={() => setView({ kind: "roles" })} />}
          {view.kind === "connections" && <Connections />}
          {view.kind === "roles" && <Roles />}
        </main>
      </div>
    </div>
  );
}
