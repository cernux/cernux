import { api } from "../../api";

/** Sessions whose SFTP window is being opened. */
const opening = new Set<string>();

/** SFTP on an open connection. A double-click on the button opens one window, not two. */
export async function openSftp(sessionId: string): Promise<void> {
  if (opening.has(sessionId)) return;
  opening.add(sessionId);
  try {
    await api.sftpFromSession(sessionId);
  } finally {
    window.setTimeout(() => opening.delete(sessionId), 600);
  }
}
