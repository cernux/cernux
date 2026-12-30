import { describe, expect, it } from "vitest";
import { tunnelState } from "./TunnelsWindow";
import type { TunnelView } from "../types";

const t = (x: Partial<TunnelView>): TunnelView => ({
  id: "t", name: "", target: "h", dest_host: "db", dest_port: 5432, local_port: 5432, autostart: false,
  server: "web", phase: "stopped", message: null, problem: null, connections: 0, ...x,
});

describe("what a tunnel's row says", () => {
  it("counts connections", () => {
    expect(tunnelState(t({ phase: "active" })).text).toBe("Active");
    expect(tunnelState(t({ phase: "active", connections: 1 })).text).toBe("Active, 1 connection");
    expect(tunnelState(t({ phase: "active", connections: 3 })).text).toBe("Active, 3 connections");
  });
  it("shows why the destination was not reached, and a removed server first", () => {
    expect(tunnelState(t({ phase: "active", problem: "No." }))).toEqual({ text: "No.", bad: true });
    expect(tunnelState(t({ server: null, phase: "failed", message: "x" })).text).toContain("was removed");
  });
  it("says that it tries again, or what it waits for", () => {
    expect(tunnelState(t({ phase: "reconnecting", message: "Connection lost." })).text).toBe("Connection lost. Trying again every 30 s.");
    expect(tunnelState(t({ phase: "needs_you", message: "Password for a@b" })).text).toBe("Needs you: Password for a@b");
  });
});
