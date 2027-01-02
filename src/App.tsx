import { useEffect, useEffectEvent, useRef, useState } from "react";
import AppHeader from "./components/navigator/AppHeader";
import Nav from "./components/navigator/Nav";
import { pruneDrafts } from "./components/workspace/chatDrafts";
import { pruneAttachmentDrafts } from "./components/workspace/chat/attachmentDrafts";
import Lobby from "./components/workspace/Lobby";
import { forgetPendingProjectRoom, forgetPendingRoom } from "./components/workspace/lobby/newRoomDraft";
import Room from "./components/workspace/Room";
import Connections from "./components/workspace/Connections";
import Skills from "./components/workspace/Skills";
import { useQueryClient } from "@tanstack/react-query";
import { hub, type RoomDetail, type RoomInfo } from "./lib/api";
import { useHubQuery } from "./stores/hubQueries";
import { setUiRoute } from "./lib/uiErrors";
import { withViewTransition } from "./lib/viewTransition";
import { noProviderConnected } from "./lib/providers";
import { fetchProviderCatalog, providerCatalogOptions } from "./stores/providerCatalog";
import { loadLastRoom, loadSidebarOpen, saveLastRoom, saveSidebarOpen } from "./lib/viewMemory";

export type View =
  | { kind: "lobby"; folder?: string; worktree?: boolean; general?: boolean }
  | { kind: "room"; code: string }
  | { kind: "connections" }
  | { kind: "skills" };

/** Strix starts in the room that was open last. The route is set before that view renders. */
function initialView(): View {
  const code = loadLastRoom();
  const view: View = code ? { kind: "room", code } : { kind: "lobby" };
  setUiRoute(view.kind);
  return view;
}

export default function App() {
  const client = useQueryClient();
  const [view, setView] = useState(initialView);
  // The view that was asked for last. A transition applies the state later, so `view` can lag behind it.
  const viewRef = useRef(view);
  // Checked against the first room list, then cleared: a room created later can be missing from a list.
  const restoredCode = useRef(view.kind === "room" ? view.code : null);
  const [sidebarOpen, setSidebarOpen] = useState(loadSidebarOpen);
  useEffect(() => saveSidebarOpen(sidebarOpen), [sidebarOpen]);
  // Counts the views asked for, so a slower request cannot replace a later one.
  const navigation = useRef(0);
  const [roomHeader, setRoomHeader] = useState<HTMLDivElement | null>(null);
  // The route is set before the new view renders, so a crash in that render is reported under it.
  const open = (next: View) => {
    setUiRoute(next.kind);
    // Connections and Skills are side trips: the next launch still starts in the room or Lobby before them.
    if (next.kind === "room") {
      saveLastRoom(next.code);
      forgetPendingRoom(next.code);
    } else if (next.kind === "lobby") saveLastRoom(null);
    const current = viewRef.current;
    viewRef.current = next;
    // Opening the room that is already open changes nothing, so it does not animate.
    if (next.kind === "room" && current.kind === "room" && next.code === current.code) return setView(next);
    withViewTransition(() => setView(next));
  };
  const showView = (next: View) => {
    const request = ++navigation.current;
    if (next.kind !== "lobby") return open(next);
    // A new room is useless without a connected provider, so send the user to sign in first.
    // Read a fresh catalog so a sign-in made outside the app counts; if the read fails, open the Lobby.
    const cached = client.getQueryData(providerCatalogOptions.queryKey);
    if (cached && !noProviderConnected(cached)) return open(next);
    // The user may ask for another screen while the catalog is read; the latest request wins.
    const openIfLatest = (target: View) => { if (navigation.current === request) open(target); };
    fetchProviderCatalog(client).then(
      (catalog) => openIfLatest(noProviderConnected(catalog) ? { kind: "connections" } : next),
      () => openIfLatest(next),
    );
  };
  const rooms = useHubQuery(["rooms"], hub.rooms, 5000);
  // Wait for the room list before pruning drafts and unsent files for closed rooms.
  const openCodes = rooms.data?.map((r) => r.code).join(",");
  useEffect(() => {
    if (openCodes === undefined) return;
    const codes = openCodes ? openCodes.split(",") : [];
    pruneDrafts(codes);
    pruneAttachmentDrafts(codes);
  }, [openCodes]);
  const leaveMissingRestoredRoom = useEffectEvent((list: RoomInfo[]) => {
    const code = restoredCode.current;
    restoredCode.current = null;
    const current = viewRef.current;
    if (current.kind !== "room" || current.code !== code || list.some((r) => r.code === code)) return;
    // Cleared here too: with no provider connected the redirect goes to Connections, which keeps it.
    saveLastRoom(null);
    showView({ kind: "lobby" });
  });
  useEffect(() => {
    if (rooms.data) leaveMissingRestoredRoom(rooms.data);
  }, [rooms.data]);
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
            forgetPendingRoom(code);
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
            forgetPendingProjectRoom(id);
            gone.forEach(forgetPendingRoom);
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
