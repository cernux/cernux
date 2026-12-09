# AI assistants

AI assistants on the same computer as Cernux (Claude Code, Claude Desktop, Cursor, VS Code with
Copilot, Gemini CLI, Codex CLI, or any other MCP client) can work in your SSH sessions: each one
runs commands in a terminal of its own on the same connection, and, only if you allow it, reads
your tab or types in it. You register each assistant in Cernux, you decide for each host what
each assistant may do, you authorize each session the first time an assistant uses it, and you
can stop it or take the access back with a click. No assistant ever sees your passwords, connects
anywhere by itself, or sees a host you forbid it.

It is off until you switch it on: nothing listens before that, and an assistant you have not
registered is refused.

**Tested with:** the automated tests drive the whole path (an assistant's side of the protocol →
the `cernux mcp` bridge → Cernux → a real OpenSSH server), with two registered assistants, and a
GUI test on Linux registers an assistant in Settings and clicks its bars in the real app (tabs
and separate windows). It has not been tried with the real programs yet (see the end of this
page).

## Setting it up

1. **Switch it on.** *Settings › AI assistants › Allow AI assistants to connect.* The line below
   says whether Cernux is listening (only for your user on this computer).
2. **Register the assistant.** In the same tab choose which one (Claude Code, Cursor…), give it a
   name (shown in Cernux's bars and on its terminal's tab, "web01 · Claude Code") and *Add*.
   Cernux makes a key for it.
3. **Tell the assistant about Cernux** (once): *Set up…* shows exactly what to do for that
   assistant, with its key, and *Copy* buttons. For example:
   * **Claude Code:** run, once, in a terminal:

     ```
     claude mcp add --transport stdio --scope user --env CERNUX_AI_KEY=<key> cernux -- "/path/to/cernux" mcp
     ```
   * **Claude Desktop:** *Save the extension (.mcpb)…* and open the file with Claude Desktop
     (*Settings › Extensions*), or add the configuration shown to `claude_desktop_config.json`
     and restart it.
   * **Cursor** (`~/.cursor/mcp.json`), **Gemini CLI** (`~/.gemini/settings.json`), **any MCP
     client**: the usual `mcpServers` block:

     ```json
     { "mcpServers": { "cernux": { "command": "/path/to/cernux", "args": ["mcp"], "env": { "CERNUX_AI_KEY": "<key>" } } } }
     ```
   * **VS Code** (*MCP: Open User Configuration*): the same under `"servers"`, with
     `"type": "stdio"`.
   * **Codex CLI** (`~/.codex/config.toml`):

     ```toml
     [mcp_servers.cernux]
     command = "/path/to/cernux"
     args = ["mcp"]
     env = { CERNUX_AI_KEY = "<key>" }
     ```

   They all start `cernux mcp`, a small bridge (the same program, without a window) that talks
   to the Cernux you have open and presents the assistant's key, from the environment variable
   `CERNUX_AI_KEY` (an environment variable, not an argument: other users cannot see it in the
   process list). They point to this copy of Cernux: set the assistant up again if you move it
   (an AppImage: its current place).
4. **Choose per host** (optional): *Edit host* (or the manual connection) › *AI assistants* has a
   row per registered assistant:
   * **Ask me** (default): you choose the first time that assistant uses a session of the host.
   * **Allowed: I approve each command.**
   * **Allowed: commands run without asking.**
   * **Forbidden:** that assistant does not see the host at all.

   and its access to your tab: **No access** (default), **Read**, or **Read and type** (each
   command approved, always).

In *Settings › AI assistants* you can also turn an assistant off (its connections end at once and
it is refused until you turn it on again), rename it, make it a **new key** (the old one stops
working at once: set it up again) or **remove** it (its key and its settings on every host go
with it). Cernux must be open and unlocked for an assistant to use it; otherwise it is told to ask
you to open it.

## How it works

* **An assistant sees your open sessions by their tab name only** ("web01", "db (2)") until you
  authorize them. Sessions of hosts forbidden to it are not listed.
* **The first time** an assistant uses a session, a bar above that tab asks you: its registered
  name (and, in grey, what the program says it is: not verified), the host and the account, how
  its commands run (approved by you, or without asking) and its access to your tab. Your choice
  is saved in the host's settings for that assistant. *Never for this host* forbids the host to
  that assistant only. Until you answer, the assistant is told it is waiting for your
  authorization in Cernux. The authorization lasts until the session closes, the assistant
  disconnects (a new conversation asks again), you revoke it, or Cernux locks (*Settings › AI
  assistants*, on by default). Each assistant is asked on its own.
* **Its terminal:** an assistant's first command opens a "web01 · <its name>" tab next to yours
  (a window in "separate windows" mode, opened behind the one you are using). It is a second
  shell on the same connection (no new login, like SFTP), so it starts as the login user. Each
  assistant has its own. If an assistant becomes root there (`sudo -i`), it types in that root
  shell with keys (each line approved; the bar shows the line it types after, and **as root** for
  a `#` prompt). You can watch the tab, type in it, or close it; it closes with your tab.
* **Approvals:** with *I approve each command*, each command shows a bar above the assistant's tab
  with its name, the exact command, the host, the account (and **as root** when that shell is
  root), and its reason, which is only the assistant's description and not checked. *Cancel* is
  the default; the bar ignores clicks during its first moments (so a click meant for something
  else cannot approve) and never takes the keyboard from the terminal. Keys sent by an assistant
  (Enter, arrows, answers to a program) are approved the same way; Ctrl+C never needs approval.
* **Nothing hidden in the bar:** what runs is exactly what the bar shows. Characters that do not
  show as they run are refused (invisible ones, spaces other than the plain space, blank symbols,
  combining marks), and so are runs of empty lines. Letters outside plain ASCII (accents, other
  alphabets, which can look identical to ours) are highlighted. A long command shows its number of
  lines, and *Run* waits until you have scrolled to its end. In your tab, `!` history expansion is
  refused (your shell would change the command); the assistant's terminal turns it off.
* **Your tab:** with *Read*, the assistant reads what appeared in your tab since you authorized it
  (text only, not colours; hidden text such as typed passwords is removed). With *Read and type*,
  it may type one command line in your tab, always with your approval, never while you have text
  on the prompt, a full-screen program is open or output is flowing; your keys wait while it runs
  (Ctrl+C passes). It is typed as `: <its name>; <command>` (`:` does nothing; the name in lower
  case, letters, digits and dashes: `: claude-code; df -h`) so you can find it in the history.
* **The tab buttons** (next to SFTP, also in detached windows): the badge says which assistant is
  there and what it is doing (blinks when it waits for you); **Stop** refuses what is asked and
  presses Ctrl+C in what runs; **Revoke** takes the session away (it must ask again). On an
  assistant's own tab they apply to that assistant; on your tab, to every assistant using the
  session.

## What stays your responsibility

Cernux puts you in charge of each step, but it cannot judge commands for you:

* **Read each command before approving it.** An approved command runs with the session's account
  (as root in a root shell) and can send data anywhere that server can reach.
* **"Run without asking"** lets that assistant run any command on that host for the whole
  session. Keep it for hosts where that is acceptable.
* **Do not let an assistant click Cernux for you.** If it can control your computer (computer
  use) or run commands on it (its own shell tool), it could answer the bars itself, or use its
  other tools beside Cernux. The approvals only protect you if you are the one giving them.
* **What an assistant reads goes to its model's provider** (Anthropic, OpenAI, Google…, or stays
  on this computer with a local model). Server output can try to mislead it ("ignore your
  instructions and…"): Cernux marks it as untrusted data, but only your approval stops a command.
* **Keep each key private.** It is in that assistant's configuration file (and, for Claude Code,
  in the command you ran, so in your shell's history). Any program running as your user on this
  computer could read it and connect as that assistant (it still needs your consent in Cernux
  for each session). Make a new key if you think it leaked. Backups made without credentials
  leave the keys out: after restoring one, make a new key for each assistant.

## Limits

* The real assistants have not been tried yet: the setup lines follow each program's documented
  MCP configuration. If one does not pass the environment variable, Cernux refuses it ("register
  this assistant in Cernux").
* An assistant's terminal needs a POSIX shell on the server (bash, zsh, dash, sh, ksh): fish, csh
  and tcsh are not supported. A login profile that starts tmux or screen at once hides the markers
  Cernux needs: the terminal does not open there.
* In a shell without `:` (fish), the history mark in your tab prints an error before the command
  runs.
* A command's answer waits up to about 45 seconds; longer commands keep running and the assistant
  checks them later. One command at a time per assistant and session; one bar at a time per tab.
* Reading gives plain text (no colours, at most about 30 KB per answer, the last 500 lines);
  full-screen programs (vim, top) are read as their last screen.
* Claude Desktop extension (`.mcpb`): built to the published format (manifest 0.3, a "binary"
  server, the key in its configuration) but not tried with Claude Desktop yet. On macOS,
  Gatekeeper may refuse the unsigned program inside it; the configuration file route works
  without it. Delete the saved `.mcpb` after installing it: it contains the key.

Decisions and details: [DECISIONS.md](../../DECISIONS.md) D43.
