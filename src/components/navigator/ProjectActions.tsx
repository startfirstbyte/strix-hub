import { useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { rememberFolder } from "../workspace/lobby/FolderPicker";
import ActionMenu, { type ActionMenuHandle } from "./ActionMenu";

export interface ProjectHandlers {
  onUpdateProject: (id: number, change: { name?: string; folder?: string }) => Promise<void>;
  onDeleteProject: (id: number) => Promise<void>;
}

interface ProjectSummary {
  id: number;
  name: string;
  folder: string;
  openRooms: number;
  /** The project folder no longer exists on disk. */
  folderMissing: boolean;
  /** A room of the project works in a Git worktree. */
  hasWorktrees: boolean;
}

/** Position of "Change folder" in the menu. */
const CHANGE_FOLDER = 2;

export default function ProjectActions({ project, onNewRoom, onUpdateProject, onDeleteProject }:
  ProjectHandlers & { project: ProjectSummary; onNewRoom: () => void }) {
  const menu = useRef<ActionMenuHandle>(null);
  const [name, setName] = useState("");
  const [folder, setFolder] = useState("");
  const [browseError, setBrowseError] = useState("");
  const trimmedName = name.trim();
  const trimmedFolder = folder.trim();
  const invalidName = !trimmedName || Array.from(trimmedName).length > 100;
  const invalidFolder = !trimmedFolder || trimmedFolder === project.folder;
  const rooms = `${project.openRooms} open ${project.openRooms === 1 ? "room" : "rooms"}`;

  async function browse() {
    try {
      const chosen = await open({ directory: true, multiple: false, defaultPath: project.folder });
      if (typeof chosen === "string") setFolder(chosen);
    } catch (reason) {
      setBrowseError(String(reason));
    }
  }

  return <>
    {project.folderMissing && <button className="nav-pin nav-project-warning is-warn"
      aria-label={`Folder of ${project.name} is missing. Change folder`} title="Folder not found — change folder"
      onClick={() => menu.current?.openDialog(CHANGE_FOLDER)}>⚠</button>}
    <ActionMenu ref={menu} className="nav-pin nav-project-more" ariaLabel={`More actions for project ${project.name}`}
      title="Project actions" menuLabel="Project actions" actions={[
        { label: "New room", onSelect: onNewRoom },
        { label: "Rename", dialog: {
          title: "Rename project", action: "rename", confirm: "Save", disabled: invalidName,
          onOpen: () => setName(project.name),
          onConfirm: () => onUpdateProject(project.id, { name: trimmedName }),
          body: <label>Project name (1–100 characters)
            <input className="field" value={name} onChange={event => setName(event.target.value)} />
          </label>
        } },
        { label: "Change folder", dialog: {
          title: "Change project folder", action: "change folder", confirm: "Save", disabled: invalidFolder,
          onOpen: () => {
            setFolder(project.folder);
            setBrowseError("");
          },
          onConfirm: async () => {
            await onUpdateProject(project.id, { folder: trimmedFolder });
            rememberFolder(trimmedFolder);
          },
          body: <>
            {project.folderMissing && <p>The folder {project.folder} no longer exists. Choose where the project moved.</p>}
            <p>Point this project at the folder its code moved to. Its rooms, history and permission rules follow.
              Strix agents start a new session in the new folder. Stop running agents first.</p>
            {project.hasWorktrees && <p>Some rooms work in Git worktrees. If you moved the repository,
              run <code>git worktree repair</code> in the new folder.</p>}
            <label>Project folder
              <input className="field" value={folder} onChange={event => setFolder(event.target.value)} />
            </label>
            {browseError && <p className="small err" role="alert">Could not browse: {browseError}</p>}
            <div className="row">
              <button className="btn" onClick={browse}>Browse…</button>
            </div>
          </>
        } },
        { label: "Delete", danger: true, dialog: {
          title: "Delete project?", action: "delete", confirm: "Delete project",
          onConfirm: () => onDeleteProject(project.id),
          body: <p>Deleting “{project.name}” will delete its {rooms} and any closed rooms,
            stop their agents and remove its saved permission rules. This cannot be undone. The folder{" "}
            {project.folder} and its files stay on disk.
            {project.hasWorktrees && " Room worktrees with work in them stay too."}</p>
        } }
      ]} />
  </>;
}
