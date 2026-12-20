// Call the Hub via the Tauri `api` command. Each resource lives in `./api/`; import from here.
import { roomsApi } from "./api/rooms.ts";
import { membersApi } from "./api/members.ts";
import { rolesApi } from "./api/roles.ts";
import { skillsApi } from "./api/skills.ts";
import { messagesApi } from "./api/messages.ts";
import { tasksApi } from "./api/tasks.ts";
import { permissionsApi } from "./api/permissions.ts";
import { filesApi } from "./api/files.ts";
import { envApi } from "./api/env.ts";
import { canvasApi } from "./api/canvas.ts";
import { providersApi } from "./api/providers.ts";
import { diagnosticsApi } from "./api/diagnostics.ts";

export * from "./api/rooms.ts";
export * from "./api/members.ts";
export * from "./api/roles.ts";
export * from "./api/skills.ts";
export * from "./api/messages.ts";
export * from "./api/tasks.ts";
export * from "./api/permissions.ts";
export * from "./api/files.ts";
export * from "./api/env.ts";
export * from "./api/canvas.ts";
export * from "./api/providers.ts";
export * from "./api/diagnostics.ts";
export * from "./api/format.ts";

export const hub = {
  ...roomsApi,
  ...membersApi,
  ...rolesApi,
  ...skillsApi,
  ...messagesApi,
  ...tasksApi,
  ...permissionsApi,
  ...filesApi,
  ...envApi,
  ...canvasApi,
  ...providersApi,
  ...diagnosticsApi,
};
