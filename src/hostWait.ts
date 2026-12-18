/**
 * Waiting for a server to answer again (D50): a terminal whose connection was lost, or a
 * connection that could not reach its server. Every `RETRY_MS`, `probe` checks whether an SSH
 * server answers there (a connection and its greeting; nothing else is sent: no password manager
 * is asked, no login is tried). Once it answers, `onAnswer` connects for real, with the usual
 * dialogs; if that cannot reach it either, `resume` goes on waiting.
 */

export const RETRY_MS = 30_000;

export type Probe = () => Promise<{ ok: boolean; message: string }>;

export class HostWait {
  private timer: ReturnType<typeof setTimeout> | undefined;
  private stopped = false;
  /** "answered": the server answered and the connection is being made. */
  private phase: "waiting" | "checking" | "answered" = "waiting";

  /**
   * @param onError the check itself failed (the host was removed, Cernux locked): the wait ends.
   * @param onMessage why the last check did not reach it.
   */
  constructor(
    private readonly probe: Probe,
    private readonly onAnswer: () => void,
    private readonly onError: (e: unknown) => void,
    private readonly onMessage: (message: string) => void = () => {},
  ) {
    this.schedule();
  }

  /** Still waiting (not stopped, not connecting after an answer). */
  get active(): boolean {
    return !this.stopped && this.phase !== "answered";
  }

  async check(): Promise<void> {
    if (this.stopped || this.phase !== "waiting") return;
    clearTimeout(this.timer);
    this.phase = "checking";
    let r: { ok: boolean; message: string };
    try {
      r = await this.probe();
    } catch (e) {
      if (this.stopped) return;
      this.stop();
      this.onError(e);
      return;
    }
    if (this.stopped) return;
    if (r.ok) {
      this.phase = "answered";
      this.onAnswer();
    } else {
      this.onMessage(r.message);
      this.waitAgain();
    }
  }

  /** It answered, but connecting did not reach it either: wait again. */
  resume(): void {
    if (this.stopped || this.phase === "checking") return;
    this.waitAgain();
  }

  stop(): void {
    this.stopped = true;
    clearTimeout(this.timer);
  }

  private waitAgain() {
    this.phase = "waiting";
    this.schedule();
  }

  private schedule() {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => void this.check(), RETRY_MS);
  }
}
