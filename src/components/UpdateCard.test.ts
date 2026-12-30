import { closingText } from "./UpdateCard";

describe("update confirmation", () => {
  it("says what the restart closes, with counts", () => {
    expect(closingText({ sessions: 0, transfers: 0, tunnels: 0, windows: 0, dialogs: 0 })).toBe("Cernux");
    expect(closingText({ sessions: 1, transfers: 0, tunnels: 0, windows: 0, dialogs: 0 })).toBe("Cernux closes 1 SSH session,");
    expect(closingText({ sessions: 2, transfers: 1, tunnels: 2, windows: 3, dialogs: 1 })).toBe(
      "Cernux closes 2 SSH sessions, stops 1 running SFTP transfer, stops 2 tunnels, closes 3 terminal or SFTP windows and closes 1 open dialog (unsaved changes there are lost),",
    );
  });

  it("falls back to a general warning when the counts are not available", () => {
    expect(closingText(null)).toMatch(/SSH sessions, tunnels, SFTP transfers and other windows/);
  });
});
