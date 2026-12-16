import { useEffect, useState } from "react";
import Nav, { AppHeader } from "./components/navigator/Nav";
import { pruneDrafts } from "./components/workspace/chatDrafts";
import Lobby from "./components/workspace/Lobby";
import Room from "./components/workspace/Room";
import Connections from "./components/workspace/Connections";
import Roles from "./components/workspace/Roles";
import { useQueryClient } from "@tanstack/react-query";
import { hub, type RoomDetail, type RoomInfo } from "./lib/api";
import { useHubQuery } from "./stores/hubQueries";
import { setUiRoute } from "./lib/uiErrors";
import { noProviderConnected } from "./lib/providers";
import { providerCatalogOptions } from "./stores/providerCatalog";

export type View = { kind: "lobby"; folder?: string } | { kind: "room"; code: string } | { kind: "connections" } | { kind: "roles" };

export default function App() {
  const client = useQueryClient();
  const [view, setView] = useState<View>({ kind: "lobby" });
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [roomHeader, setRoomHeader] = useState<HTMLDivElement | null>(null);
  // The route is set before the new view renders, so a crash in that render is reported under it.
  const showView = (next: View) => {
    // A new room is useless without a connected provider, so send the user to sign in first.
    const catalog = client.getQueryData(providerCatalogOptions.queryKey);
    const target: View = next.kind === "lobby" && catalog && noProviderConnected(catalog) ? { kind: "connections" } : next;
    setUiRoute(target.kind);
    setView(target);
  };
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
        <Nav open={sidebarOpen} rooms={rooms.data ?? []} error={rooms.error} view={view} onView={showView}
          onRename={async (code, name) => {
            const updated = await hub.renameRoom(code, name);
            const detail = ["room", code, "detail"];
            void client.cancelQueries({ queryKey: detail });
            void client.cancelQueries({ queryKey: ["rooms"] });
            client.setQueryData<RoomInfo[]>(["rooms"], list => list?.map(r => r.code === code ? updated : r));
            client.setQueryData<RoomDetail>(detail, data => data && { ...data, room: updated });
          }}
          onDelete={async code => {
            await hub.deleteRoom(code);
            setView(current => {
              if (current.kind !== "room" || current.code !== code) return current;
              // Set here because only the updater knows the current view; repeating it is harmless.
              setUiRoute("lobby");
              return { kind: "lobby" };
            });
            void client.cancelQueries({ queryKey: ["rooms"] });
            client.setQueryData<RoomInfo[]>(["rooms"], list => list?.filter(r => r.code !== code));
            client.removeQueries({ queryKey: ["room", code] });
          }}
          onPin={async (code, pinned) => {
            await hub.setPinned(code, pinned);
            await rooms.reload();
          }} />
        <main className="main">
          {view.kind === "lobby" && (
            <Lobby
              request={view}
              onCreated={(r) => {
                void rooms.reload();
                showView({ kind: "room", code: r.code });
              }}
            />
          )}
          {view.kind === "room" && <Room header={roomHeader} key={view.code} code={view.code} onOpenRoles={() => showView({ kind: "roles" })}
            onOpenConnections={() => showView({ kind: "connections" })} />}
          {view.kind === "connections" && <Connections />}
          {view.kind === "roles" && <Roles />}
        </main>
      </div>
    </div>
  );
}
