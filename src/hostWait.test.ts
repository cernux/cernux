import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostWait, RETRY_MS } from "./hostWait";

describe("waiting for a server (D50)", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  const setup = (answers: ({ ok: boolean; message: string } | Error)[]) => {
    const probe = vi.fn(async () => {
      const a = answers.shift() ?? { ok: false, message: "refused" };
      if (a instanceof Error) throw a;
      return a;
    });
    const onAnswer = vi.fn();
    const onError = vi.fn();
    const onMessage = vi.fn();
    const w = new HostWait(probe, onAnswer, onError, onMessage);
    return { w, probe, onAnswer, onError, onMessage };
  };

  it("checks every 30 s until the server answers, then stops checking", async () => {
    const { w, probe, onAnswer, onMessage } = setup([{ ok: false, message: "Could not connect: connection refused" }, { ok: true, message: "" }]);
    await vi.advanceTimersByTimeAsync(RETRY_MS - 1);
    expect(probe).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(probe).toHaveBeenCalledTimes(1);
    expect(onMessage).toHaveBeenCalledWith("Could not connect: connection refused");
    expect(w.active).toBe(true);
    await vi.advanceTimersByTimeAsync(RETRY_MS);
    expect(onAnswer).toHaveBeenCalledTimes(1);
    expect(w.active).toBe(false);
    await vi.advanceTimersByTimeAsync(10 * RETRY_MS);
    expect(probe).toHaveBeenCalledTimes(2);
  });

  it("goes on waiting when connecting after an answer did not reach it", async () => {
    const { w, probe, onAnswer } = setup([{ ok: true, message: "" }, { ok: true, message: "" }]);
    await vi.advanceTimersByTimeAsync(RETRY_MS);
    expect(onAnswer).toHaveBeenCalledTimes(1);
    w.resume();
    expect(w.active).toBe(true);
    await vi.advanceTimersByTimeAsync(RETRY_MS);
    expect(probe).toHaveBeenCalledTimes(2);
    expect(onAnswer).toHaveBeenCalledTimes(2);
  });

  it("stops for good, also with a check under way", async () => {
    const a = setup([{ ok: true, message: "" }]);
    a.w.stop();
    await vi.advanceTimersByTimeAsync(5 * RETRY_MS);
    expect(a.probe).not.toHaveBeenCalled();
    const b = setup([{ ok: true, message: "" }]);
    const running = b.w.check();
    b.w.stop();
    await running;
    expect(b.onAnswer).not.toHaveBeenCalled();
    b.w.resume();
    expect(b.w.active).toBe(false);
  });

  it("ends when the check itself fails (host removed, locked)", async () => {
    const { w, onError } = setup([new Error("not found")]);
    await vi.advanceTimersByTimeAsync(RETRY_MS);
    expect(onError).toHaveBeenCalledTimes(1);
    expect(w.active).toBe(false);
  });
});
