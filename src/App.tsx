import { useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import AppHeader from "./components/navigator/AppHeader";
import Nav from "./components/navigator/Nav";
import { pruneDrafts } from "./components/workspace/chatDrafts";
import Lobby from "./components/workspace/Lobby";
import Room from "./components/workspace/Room";
import Connections from "./components/workspace/Connections";
import Skills from "./components/workspace/Skills";
import { useQueryClient } from "@tanstack/react-query";
import { hub, type RoomDetail, type RoomInfo } from "./lib/api";
import { useHubQuery } from "./stores/hubQueries";
import { setUiRoute } from "./lib/uiErrors";
import { noProviderConnected } from "./lib/providers";
import { fetchProviderCatalog, providerCatalogOptions } from "./stores/providerCatalog";

export type View = { kind: "lobby"; folder?: string; worktree?: boolean } | { kind: "room"; code: string } | { kind: "connections" } | { kind: "skills" };

/** Run a view change inside the shared main-area transition (docs/design/view-transition.md). */
function withViewTransition(change: () => void) {
  const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (reduce || !("startViewTransition" in document)) return change();
  document.startViewTransition(() => flushSync(change));
}

export default function App() {
  const client = useQueryClient();
  const [view, setView] = useState<View>({ kind: "lobby" });
  // The view that was asked for last. A transition applies the state later, so `view` can lag behind it.
  const viewRef = useRef(view);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [roomHeader, setRoomHeader] = useState<HTMLDivElement | null>(null);
  // The route is set before the new view renders, so a crash in that render is reported under it.
  const open = (next: View) => {
    setUiRoute(next.kind);
    const current = viewRef.current;
    viewRef.current = next;
    // Opening the room that is already open changes nothing, so it does not animate.
    if (next.kind === "room" && current.kind === "room" && next.code === current.code) return setView(next);
    withViewTransition(() => setView(next));
  };
  const showView = (next: View) => {
    if (next.kind !== "lobby") return open(next);
    // A new room is useless without a connected provider, so send the user to sign in first.
    // Read a fresh catalog so a sign-in made outside the app counts; if the read fails, open the Lobby.
    const cached = client.getQueryData(providerCatalogOptions.queryKey);
    if (cached && !noProviderConnected(cached)) return open(next);
    fetchProviderCatalog(client).then(
      (catalog) => open(noProviderConnected(catalog) ? { kind: "connections" } : next),
      () => open(next),
    );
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
            // Leave the deleted room with the same transition as any other screen change.
            const current = viewRef.current;
            if (current.kind === "room" && current.code === code) open({ kind: "lobby" });
            void client.cancelQueries({ queryKey: ["rooms"] });
            client.setQueryData<RoomInfo[]>(["rooms"], list => list?.filter(r => r.code !== code));
            client.removeQueries({ queryKey: ["room", code] });
          }}
          onUpdateProject={async (id, change) => {
            await hub.updateProject(id, change);
            await rooms.reload();
            // Room headers show the project folder, so refetch the open room details too.
            void client.invalidateQueries({ queryKey: ["room"] });
          }}
          onDeleteProject={async id => {
            const gone = new Set((rooms.data ?? []).filter(r => r.project_id === id).map(r => r.code));
            await hub.deleteProject(id);
            // Leave a deleted room with the same transition as any other screen change.
            const current = viewRef.current;
            if (current.kind === "room" && gone.has(current.code)) open({ kind: "lobby" });
            void client.cancelQueries({ queryKey: ["rooms"] });
            client.setQueryData<RoomInfo[]>(["rooms"], list => list?.filter(r => r.project_id !== id));
            for (const code of gone) client.removeQueries({ queryKey: ["room", code] });
          }}
          onPin={async (code, pinned) => {
            await hub.setPinned(code, pinned);
            await rooms.reload();
          }} />
        <main className="main">
          {view.kind === "lobby" && (
            <Lobby
              request={view}
              onOpenConnections={() => showView({ kind: "connections" })}
              onCreated={(r) => {
                void rooms.reload();
                showView({ kind: "room", code: r.code });
              }}
            />
          )}
          {view.kind === "room" && <Room header={roomHeader} key={view.code} code={view.code} onOpenConnections={() => showView({ kind: "connections" })}
            onOpenWorktree={(folder) => showView({ kind: "lobby", folder, worktree: true })} />}
          {view.kind === "connections" && <Connections />}
          {view.kind === "skills" && <Skills />}
        </main>
      </div>
    </div>
  );
}
