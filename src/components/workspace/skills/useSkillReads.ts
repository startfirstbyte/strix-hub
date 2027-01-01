import { useQuery } from "@tanstack/react-query";
import { foldText } from "../../../lib/api";
import { useStickyError } from "../../../stores/hubQueries";
import { skillListOptions, skillOptions } from "../../../stores/libraryQueries";

/** The active or archived skills, and those among them whose name matches the search. */
export function useSkillList(archived: boolean, search: string) {
  const options = skillListOptions(archived);
  const query = useQuery(options);
  const error = useStickyError(options.queryKey, query.error, query.data !== undefined);
  const skills = query.data ?? [];
  const needle = foldText(search.trim());
  return {
    skills,
    visible: needle ? skills.filter((item) => foldText(item.name).includes(needle)) : skills,
    loading: query.isPending && !error,
    failed: error !== null && query.data === undefined,
    error,
    retry: () => void query.refetch(),
  };
}

/** The skill the detail pane shows, once it has been read since the screen opened it. */
export function useSkillDetail(id: number | null) {
  const options = skillOptions(id ?? 0);
  const query = useQuery({ ...options, enabled: id !== null });
  const error = useStickyError(
    options.queryKey,
    id !== null ? query.error : null,
    id === null || query.data !== undefined,
  );
  return {
    // The editor copies the skill once, when it mounts. A detail cached by an earlier visit can
    // miss newer scripts, so the editor waits for this read.
    skill: query.isFetchedAfterMount ? query.data : undefined,
    error,
    retry: () => void query.refetch(),
  };
}
