# Claude

Claude (Claude Code or Claude Desktop, on the same computer as Cernux) can work in your SSH
sessions: it runs commands in a terminal of its own on the same connection, and, only if you
allow it, reads your tab or types in it. You decide for each host what it may do, you authorize
each session the first time Claude uses it, and you can stop it or take the access back with a
click. Claude never sees your passwords, never connects anywhere by itself, and never sees a host
you forbid.

It is off until you switch it on: nothing listens for Claude before that.

**Tested with:** the automated tests drive the whole path (Claude's side of the protocol → the
`cernux mcp` bridge → Cernux → a real OpenSSH server). It has not been tried with the real
Claude Desktop yet, and the `.mcpb` extension was not tried at all (see the end of this page).

## Setting it up

1. **Switch it on.** *Settings › Claude › Allow Claude to connect.* The line below says whether
   Cernux is listening (only for your user on this computer).
2. **Tell Claude about Cernux** (once):
   * **Claude Code:** copy the command shown in *Settings › Claude* and run it in a terminal. It
     looks like this:

     ```
     claude mcp add --scope user cernux -- "/path/to/cernux" mcp
     ```
   * **Claude Desktop:** *Save the extension (.mcpb)…* and open the file with Claude Desktop
     (*Settings › Extensions*), or copy the configuration shown there into Claude Desktop's
     `claude_desktop_config.json` and restart it.

   Both start `cernux mcp`, a small bridge (the same program, without a window) that talks to
   the Cernux you have open. They point to this copy of Cernux: set Claude up again if you move
   it (an AppImage: its current place).
3. **Choose per host** (optional): *Edit host* (or the manual connection) › *Claude*:
   * **Ask me** (default): you choose the first time Claude uses a session of that host.
   * **Allowed: I approve each command.**
   * **Allowed: commands run without asking.**
   * **Forbidden:** Claude does not see the host at all.

   and *Its access to my tab*: **None** (default), **Read**, or **Read and type** (each command
   approved, always).

Cernux must be open and unlocked for Claude to use it. Otherwise Claude is told to ask you to
open it.

## How it works

* **Claude sees your open sessions by their tab name only** ("web01", "db (2)") until you
  authorize them. Sessions of forbidden hosts are not listed.
* **The first time** Claude uses a session, a bar above that tab asks you: Claude's name, the
  host and the account, how its commands run (approved by you, or without asking) and its access
  to your tab. Your choice is saved as the host's settings. *Never for this host* sets the host
  to Forbidden. Until you answer, Claude is told it is waiting for your authorization in Cernux.
  The authorization lasts until the session closes, Claude disconnects (a new Claude
  conversation asks again), you revoke it, or Cernux locks (*Settings › Claude*, on by default).
* **Claude's terminal:** its first command opens a "web01 · Claude" tab next to yours (a window
  in "separate windows" mode, opened behind the one you are using). It is a second shell on the
  same connection (no new login, like SFTP), so it starts as the login user. If Claude becomes
  root there (`sudo -i`), it types in that root shell with keys (each line approved; the bar
  shows the line it types after, and **as root** for a `#` prompt). You can watch the tab, type
  in it, or close it.
* **Approvals:** with *I approve each command*, each command shows a bar above Claude's tab with
  the exact command, the host, the account (and **as root** when that shell is root), and
  Claude's reason, which is only Claude's description and not checked. *Cancel* is the default;
  the bar ignores clicks during its first moments (so a click meant for something else cannot
  approve) and never takes the keyboard from the terminal. Keys sent by Claude (Enter, arrows,
  answers to a program) are approved the same way; Ctrl+C never needs approval.
* **Your tab:** with *Read*, Claude reads what appeared in your tab since you authorized it (text
  only, not colours; hidden text such as typed passwords is removed). With *Read and type*,
  Claude may type one command line in your tab, always with your approval, never while you have
  text on the prompt, a full-screen program is open or output is flowing; your keys wait while
  it runs (Ctrl+C passes). It is typed as `: claude; <command>` (`:` does nothing) so you can
  find it in the history.
* **The tab buttons** (next to SFTP, also in detached windows): the **Claude** badge says what
  Claude is doing there (blinks when it waits for you); **Stop** refuses what Claude is asking
  and presses Ctrl+C in what it runs; **Revoke** takes the session away from Claude (it must ask
  again).

## What stays your responsibility

Cernux puts you in charge of each step, but it cannot judge commands for you:

* **Read each command before approving it.** An approved command runs with the session's account
  (as root in a root shell) and can send data anywhere that server can reach.
* **"Run without asking"** lets Claude run any command on that host for the whole session. Keep
  it for hosts where that is acceptable.
* **Do not let Claude click Cernux for you.** If Claude can control your computer (computer use)
  or run commands on it (Claude Code's own shell), it could answer the bars itself, or use its
  other tools beside Cernux. The approvals only protect you if you are the one giving them.
* **What Claude reads goes to Claude** (Anthropic's service). Server output can try to mislead
  Claude ("ignore your instructions and…"): Cernux marks it as untrusted data, but only your
  approval stops a command.
* **Any program running as your user on this computer** can use the same connection as Claude
  Code does (it still needs your consent in Cernux for each session).

## Limits

* Claude's terminal needs a POSIX shell on the server (bash, zsh, dash, sh, ksh): fish, csh and
  tcsh are not supported. A login profile that starts tmux or screen at once hides the markers
  Cernux needs: Claude's terminal does not open there.
* In a shell without `:` (fish), the history mark in your tab prints an error before the command
  runs.
* A command's answer waits up to about 45 seconds; longer commands keep running and Claude
  checks them later. One command at a time per session; one bar at a time per tab.
* Reading gives plain text (no colours, at most about 30 KB per answer, the last 500 lines);
  full-screen programs (vim, top) are read as their last screen.
* Claude Desktop extension (`.mcpb`): built to the published format (manifest 0.3, a "binary"
  server) but not tried with Claude Desktop yet. On macOS, Gatekeeper may refuse the unsigned
  program inside it; the configuration file route works without it.

Decisions and details: [DECISIONS.md](../../DECISIONS.md) D43.
