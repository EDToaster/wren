/**
 * Runs `task` every `periodMs`, counting from when the previous run settled,
 * so a slow run (an RPC waiting out its timeout) never stacks up behind
 * itself. Returns a function that stops polling; a run in flight finishes
 * but schedules nothing more.
 */
export function startPolling(task: () => Promise<unknown>, periodMs: number): () => void {
  let stopped = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const schedule = () => {
    if (!stopped) timer = setTimeout(run, periodMs);
  };
  const run = () => {
    timer = undefined;
    task().then(schedule, schedule);
  };
  schedule();
  return () => {
    stopped = true;
    if (timer !== undefined) clearTimeout(timer);
  };
}
