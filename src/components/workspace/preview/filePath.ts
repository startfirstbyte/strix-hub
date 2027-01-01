/** Joins an attachment path, which is relative to the room folder, using the folder's separator. */
export function pathInFolder(folder: string, relative: string): string {
  const joined = `${folder.replace(/[\\/]+$/, "")}/${relative}`;
  return folder.includes("\\") ? joined.replaceAll("/", "\\") : joined;
}
