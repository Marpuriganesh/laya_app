// Runs one render at a time and keeps only the newest request waiting. A fast stream of pointer moves or slider
// changes therefore costs at most one call in flight plus one queued call, and the last request always wins.

export interface LatestRunner<Job> {
  /** Asks for `job` to run. If a render is already running, `job` replaces any job still waiting. */
  request(job: Job): void;
}

export function createLatestRunner<Job>(run: (job: Job) => Promise<void>): LatestRunner<Job> {
  let running = false;
  let waiting: { job: Job } | null = null;

  const drain = async (): Promise<void> => {
    running = true;
    try {
      while (waiting) {
        const { job } = waiting;
        waiting = null;
        try {
          await run(job);
        } catch (error) {
          // A failed render must not stop later requests; the caller decides how to show it.
          console.warn("brush render failed", error);
        }
      }
    } finally {
      running = false;
    }
  };

  return {
    request(job: Job) {
      waiting = { job };
      if (!running) void drain();
    },
  };
}
