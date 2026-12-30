// Mirrors of backend DTOs. None of these ever contain secrets.

export type ProviderKind = "keepassxc" | "keepass2_natmsg" | "bitwarden" | "onepassword" | "passbolt";
export type ProviderState =
  | "NOT_CONFIGURED"
  | "LOCKED"
  | "AUTH_REQUIRED"
  | "READY"
  | "DENIED"
  | "OFFLINE"
  | "ERROR"
  | "NOT_FOUND"
  | "CANCELLED";
export type ProviderAction = "enter_master_password" | "pair" | "open_external_app" | "configure" | "retry" | "sign_in";
export type AssociationStatus = "found" | "confirmed" | "stale" | "not_matching" | "provider_removed";

export interface AppErrorT {
  kind: string;
  message: string;
}

export interface VaultStatus {
  exists: boolean;
  unlocked: boolean;
  version: string;
  min_password_chars: number;
  /** The data was copied from SSH Client (the app's former name) at this start (D35). */
  legacy_imported: boolean;
}

export interface Context {
  id: string;
  name: string;
  allowed_providers: string[] | null;
}

export interface SourceFile {
  id: string;
  path: string;
  name: string;
  ip_count: number;
  last_sync: number;
  error: string | null;
}

export interface Inventory {
  id: string;
  context_id: string;
  name: string;
  sources: string[];
  created_at: number;
  updated_at: number;
  source_files: SourceFile[];
  live_sources: LiveSource[];
}

export type LiveSourceKind = "zabbix" | "proxmox";

/** A server whose API lists hosts (Zabbix, Proxmox VE). The token never reaches the UI. */
export interface LiveSource {
  id: string;
  kind: LiveSourceKind;
  name: string;
  url: string;
  token_id: string | null;
  filter: string[];
  ca_cert_path: string | null;
  cert_sha256: string | null;
  sync_minutes: number;
  last_sync: number;
  error: string | null;
  ip_count: number;
  skipped: number;
  has_token: boolean;
}

export interface LiveSourceSpec {
  id: string | null;
  inventory_id: string | null;
  context_id: string | null;
  new_context_name: string | null;
  list_name: string | null;
  kind: LiveSourceKind;
  name: string;
  url: string;
  token_id: string | null;
  filter: string[];
  ca_cert_path: string | null;
  cert_sha256: string | null;
  sync_minutes: number;
}

export interface LiveTestResult {
  ok: boolean;
  count: number;
  skipped: number;
  sample: string[];
  error: string | null;
  fingerprint: string | null;
  cert_changed: boolean;
}

export interface SyncReport {
  inventory_id: string;
  inventory_name: string;
  file_name: string;
  added: number;
  missing: number;
  ip_count: number;
  error: string | null;
}

export interface Association {
  provider_instance_id: string;
  credential_ref: string;
  status: AssociationStatus;
  last_verified_at: number | null;
}

/** Password typed into sudo's own prompt, only if sudo asks, once (D41); otherwise the user types it. */
/** Login password, or a password-manager entry learned for this host's sudo prompt (D42). */
export type SudoSource =
  | { type: "same_password" }
  | { type: "provider_ref"; provider_id: string; credential_ref: string; title?: string | null };

/** How to become root, typed in the shell: sudo -i, sudo -s, sudo su -, su - (root's password). */
export type SudoMethod = "sudo_i" | "sudo_s" | "sudo_su" | "su";

export interface SudoConfig {
  enabled: boolean;
  source: SudoSource;
  method: SudoMethod;
  /** sudo rejected this login credential's password here: not typed automatically again (D42). */
  login_rejected?: string | null;
}

export type LoginKey =
  | { type: "file"; path: string; passphrase_ref?: { provider_id: string; credential_ref: string } | null }
  | { type: "agent"; fingerprint: string };

export interface Host {
  id: string;
  context_id: string;
  address: string;
  port: number;
  hostname: string | null;
  label: string | null;
  username: string | null;
  inventory_ids: string[];
  associations: Association[];
  preferred_reference: { provider_id: string; credential_ref: string } | null;
  sudo: SudoConfig;
  login_key: LoginKey | null;
  /** Title of the password-manager entry last used (display only). */
  entry_title: string | null;
  /** No longer in any synced source file (awaiting review). */
  missing: boolean;
  /** What each registered AI assistant may do here (assistant id -> settings; absent = "ask"), D43. */
  ai?: Record<string, AiConfig>;
}

export type ProfileAuth =
  | { type: "search" }
  | { type: "ask_password" }
  | { type: "provider_ref"; provider_id: string; credential_ref: string }
  | {
      type: "key_file";
      path: string;
      passphrase_ref?: { provider_id: string; credential_ref: string } | null;
      /** Entry whose password is used when the server also wants a password after the key. */
      entry?: { provider_id: string; credential_ref: string } | null;
    }
  | { type: "agent"; fingerprint: string | null; entry?: { provider_id: string; credential_ref: string } | null }
  /** Password saved in Cernux (D34). */
  | { type: "saved_password" };

export interface Profile {
  id: string;
  name: string;
  context_id: string | null;
  address: string;
  port: number;
  username: string;
  auth: ProfileAuth;
  sudo: SudoConfig;
  login_key: LoginKey | null;
  /** Sidebar list (inventory id); null = Manual connections. */
  list_id: string | null;
  /** A password is saved in Cernux for this connection. */
  has_saved_password: boolean;
  /** "Don't ask again" was chosen when offered to save a typed password. */
  save_offer_declined: boolean;
  /** What each registered AI assistant may do here (assistant id -> settings; absent = "ask"), D43. */
  ai?: Record<string, AiConfig>;
}

/** The typed password worked: where may it be saved. */
export interface SaveOffer {
  token: string;
  title: string;
  providers: { id: string; name: string }[];
}

export interface ProviderView {
  id: string;
  kind: ProviderKind;
  name: string;
  enabled: boolean;
  endpoint: string | null;
  server_url: string | null;
  cli_path: string | null;
  ca_cert_path: string | null;
  use_system_ca: boolean;
  remember_master_password: boolean;
  account: string | null;
  vault: string | null;
  key_path: string | null;
  has_api_key: boolean;
  has_master_password: boolean;
  paired_databases: number;
}

export interface KnownHostKey {
  scope: string;
  host: string;
  port: number;
  algorithm: string;
  fingerprint: string;
  public_key: string;
  added_at: number;
}

export interface Settings {
  auto_lock_minutes: number;
  disconnect_on_lock: boolean;
  default_port: number;
  keepalive_secs: number;
  max_import_mib: number;
  /** Look for a new version once a day (D40). */
  check_updates: boolean;
  /** AI assistants may connect through Cernux's MCP server (D43). */
  ai_enabled: boolean;
  /** Locking withdraws every authorization given to AI assistants (D43). */
  ai_revoke_on_lock: boolean;
  /** A terminal whose connection was lost waits for the server and connects again by itself (D50). */
  reconnect_dropped: boolean;
}

/** A newer version found by the update check (D40). */
export interface UpdateInfo {
  version: string;
  current: string;
  /** Release notes, plain text. */
  notes: string;
  /** Publication day, YYYY-MM-DD. */
  date: string | null;
  /** How it installs here; null: this copy can only download it (built from source). */
  install: "nsis" | "msi" | "app" | "appimage" | "deb" | "rpm" | null;
  /** The Releases page. */
  url: string;
}

export interface StateView {
  contexts: Context[];
  inventories: Inventory[];
  hosts: Host[];
  profiles: Profile[];
  providers: ProviderView[];
  known_hosts: KnownHostKey[];
  settings: Settings;
  /** Recently connected: host ids or "p:" + manual connection id, most recent first. */
  recent: string[];
  /** Collapsed sidebar groups (list ids, "__manual", "__recent"). */
  collapsed: string[];
  /** "Separate windows" mode: every terminal in its own window, main window = sidebar only. */
  window_mode: boolean;
  /** Registered AI assistants (D43). */
  ai_clients: AiClientView[];
}

/** An SSH tunnel (local port forwarding, D52) as saved. */
export interface TunnelInput {
  /** null: a new one. */
  id: string | null;
  name: string;
  /** Host id, or "p:" + manual connection id. */
  target: string;
  dest_host: string;
  dest_port: number;
  local_port: number;
  autostart: boolean;
}

export interface TunnelView extends TunnelInput {
  id: string;
  /** Name of the server it goes through; null: removed from Cernux. */
  server: string | null;
  phase: "stopped" | "connecting" | "active" | "reconnecting" | "needs_you" | "failed";
  message: string | null;
  /** Why the last connection through it did not reach the destination. */
  problem: string | null;
  connections: number;
}

/** What a dialog window shows: kind "tunnels" | "settings" | "import" | "host" | "profile". */
export interface DialogInit {
  kind: string;
  id: string | null;
  paths: string[];
}

export interface Special {
  text: string;
  reason: string;
}

export interface ImportReport {
  inventory_id: string;
  context_id: string;
  file_name: string;
  added: number;
  already_present: number;
  special: Special[];
  truncated: boolean;
  missing: { host_id: string; address: string }[];
}

export interface CandidateView {
  credential_ref: string;
  title: string;
  username: string | null;
  location: string | null;
  associated: boolean;
  confirmed: boolean;
  preferred: boolean;
}

export interface ProviderResult {
  provider_id: string;
  provider_name: string;
  kind: ProviderKind;
  state: ProviderState;
  complete: boolean;
  skipped: boolean;
  message: string | null;
  action: ProviderAction | null;
  candidates: CandidateView[];
}

/** The entry a host logs in with: its reference and name, never the secret. */
export interface EntryChoice {
  provider_id: string;
  credential_ref: string;
  title: string | null;
}

/** A password manager that needs something first (its master password, an approval, opening it). */
export interface WaitingManager {
  id: string;
  name: string;
  action: ProviderAction | null;
  message: string | null;
}

export interface SearchResult {
  scope_used: "associated" | "all_allowed";
  complete: boolean;
  results: ProviderResult[];
  missing_associations: number;
}

export type SearchTarget =
  | { type: "host"; host_id: string }
  | { type: "address"; address: string; context_id: string | null };

export type Target = { type: "host"; host_id: string } | { type: "profile"; profile_id: string };

export type CredentialChoice =
  | { type: "provider_ref"; provider_id: string; credential_ref: string }
  | { type: "ask_password" }
  | {
      type: "key_file";
      path: string;
      passphrase_ref?: { provider_id: string; credential_ref: string } | null;
      /** Entry chosen with the key: username, first passphrase candidate, sudo password. */
      entry?: { provider_id: string; credential_ref: string } | null;
    }
  | { type: "agent"; fingerprint: string | null; entry?: { provider_id: string; credential_ref: string } | null }
  | { type: "saved_password" };

export interface ConnectRequest {
  target: Target;
  credential: CredentialChoice | null;
  username: string | null;
  sudo: SudoSource | null;
  sudo_method: SudoMethod;
  cols: number;
  rows: number;
  /** "sftp": open an SFTP session instead of a terminal (default "shell"). */
  purpose?: "shell" | "sftp" | "tunnel";
  /** Purpose "tunnel": the tunnel that gets the connection (D52). */
  tunnel?: string | null;
  /** "Replace key": the saved key `old` is replaced only if the server presents exactly `new`. */
  replace_key?: { old: string; new: string } | null;
  /** "Connect again" in a dropped tab: that ended session's output comes first (D50). */
  continues?: string | null;
}

export type InputKind = "username" | "password" | "key_passphrase";
export type SudoStatus = "started" | "password_sent" | "elevated" | "rejected" | "not_confirmed" | "cancelled" | "failed";

export interface AgentIdentityView {
  fingerprint: string;
  algorithm: string;
  comment: string;
}

export type ConnectEvent =
  | { type: "stage"; stage: string }
  | { type: "host_key_unknown"; request_id: string; host: string; port: number; algorithm: string; fingerprint: string }
  | {
      type: "host_key_changed";
      scope: string;
      host: string;
      port: number;
      algorithm: string;
      expected_fingerprint: string;
      presented_fingerprint: string;
    }
  | { type: "input_required"; request_id: string; kind: InputKind; label: string }
  | {
      type: "keyboard_interactive";
      request_id: string;
      name: string;
      instructions: string;
      prompts: { prompt: string; echo: boolean }[];
      can_use_credential: boolean;
    }
  | { type: "choose_agent_identity"; request_id: string; identities: AgentIdentityView[] }
  | { type: "choose_login_key"; request_id: string; keys: string[] }
  | { type: "save_offer"; token: string; title: string; providers: { id: string; name: string }[] }
  | { type: "connected"; session_id: string; title: string; summary: ConnSummary }
  | { type: "sftp_ready"; sftp_id: string; title: string }
  | { type: "tunnel_ready"; tunnel_id: string }
  /** Sent before "failed": the manager of the chosen entry gives it after `action`, done here. */
  | { type: "manager_not_ready"; provider_id: string; state: ProviderState; message: string; action: ProviderAction }
  /** Sent before "failed": the server could not be reached; the UI may wait for it (D50). */
  | { type: "unreachable" }
  | { type: "failed"; message: string; credential_status: string | null }
  | { type: "sudo"; status: SudoStatus; message: string }
  | { type: "passphrase_from_vault"; provider_id: string; credential_ref: string }
  | { type: "done" };

export type ConnectResponse =
  | { type: "host_key"; accept: boolean }
  | { type: "input"; value: string | null }
  | { type: "keyboard"; answers: { value: string; use_credential: boolean }[] | null }
  | { type: "agent_identity"; index: number | null }
  | { type: "login_key"; index: number | null };

export type TermEvent =
  /** Scrollback replayed on attach, before any live data: not acknowledged; answers xterm.js
   * would give to old queries in it are never sent to the server. `redraw`: a full-screen program
   * is shown and its start is not in it: it is asked to draw everything again. */
  | { type: "replay"; data: string; redraw?: boolean }
  /** The view fell too far behind heavy output: what it shows is replaced by the end of it. */
  | { type: "resync"; data: string; redraw?: boolean }
  /** Live output; `n` (bytes) is acknowledged with session_ack once the terminal processed it. */
  | { type: "data"; data: string; n: number }
  /** `lost`: the connection ended under the shell, seen as it happened: the view may connect
   * again by itself (D50). */
  | { type: "closed"; reason: string; lost?: boolean }
  | { type: "locked" }
  /** "Become root" bar above the terminal (null: none). */
  | { type: "sudo"; ui: SudoUi | null }
  /** An AI assistant's consent or approval bar above the terminal (null: none), D43. */
  | { type: "ai"; ui: AiUi | null };

/** What the "Become root" bar shows (D42). */
export type SudoUi =
  /** sudo/su waits for a password Cernux does not send by itself (for_user: whose, when known). */
  | { type: "needs_password"; command: string; for_user: string | null }
  /** The root shell opened with this entry, chosen by the user: remember it for this host? */
  | { type: "remember"; command: string; provider_id: string; credential_ref: string; title: string };

export interface ConnSummary {
  user: string;
  address: string;
  port: number;
  login: string;
  detail: string | null;
  host_key: string;
  sudo: string | null;
  /** Root shell started by "Become root" and not left yet. */
  elevated: boolean;
  connected_at: number;
}

export interface SessionInfo {
  id: string;
  title: string;
  closed: boolean;
  window: string | null;
  summary: ConnSummary;
  /** Sidebar item: host id, or "p:" + manual connection id. */
  subject: string;
  /** An AI assistant's terminal (D43): the session whose connection it uses. */
  ai_of: string | null;
}

export interface PasswordCandidate {
  provider_id: string;
  credential_ref: string;
  title: string;
  username: string | null;
  used_for_login: boolean;
}

export interface SftpEntry {
  name: string;
  is_dir: boolean;
  is_link: boolean;
  size: number;
  mtime: number;
}

export interface SftpListing {
  path: string;
  entries: SftpEntry[];
}

export interface SftpWindowInfo {
  /** Folders shown last time for this host (null: start at home). */
  remote_start: string | null;
  local_start: string | null;
  /** Recent folders for this host, most recent first (max 10 per side). */
  recent_remote: string[];
  recent_local: string[];
  sftp_id: string;
  title: string;
  remote_home: string;
  local_home: string;
}

export type TransferEvent =
  | { type: "progress"; file: string; done: number; total: number; files_done: number }
  | { type: "skipped"; name: string; reason: string }
  | { type: "finished"; files: number; bytes: number }
  | { type: "failed"; message: string }
  | { type: "cancelled"; files: number; bytes: number };

export interface BackupSummary {
  created_at: number;
  includes_secrets: boolean;
  contexts: number;
  inventories: number;
  hosts: number;
  profiles: number;
  providers: number;
  known_hosts: number;
  /** What it would change here that deserves a look (programs, servers, keys, assistants). */
  review: string[];
  /** Of the file checked: only that same file is restored. */
  digest: string;
}

/** What an AI assistant may do in a host's sessions (D43). */
export type AiAccess = "ask" | "forbidden" | "approve" | "free";
/** Settings applied once to a list's hosts and manual connections; absent = keep (D44). */
export interface ListApply {
  root?: boolean;
  method?: SudoMethod;
  /** null = automatic. */
  login_key?: LoginKey | null;
  ai: Record<string, AiAccess>;
}
/** Access to the user's own tab (typing is always approved). */
export type AiTabAccess = "none" | "read" | "read_write";
export interface AiConfig {
  access: AiAccess;
  tab: AiTabAccess;
  /** Its terminal opens as root (the host's "Become root" method). */
  root?: boolean;
}

export type AiKind = "claude_code" | "claude_desktop" | "cursor" | "vs_code" | "gemini_cli" | "codex" | "other";

/** A registered AI assistant (its key is never in the state). */
export interface AiClientView {
  id: string;
  name: string;
  kind: AiKind;
  enabled: boolean;
  /** False after restoring a backup without credentials: make a new key. */
  has_key: boolean;
}

/** An assistant's bar above a terminal. */
export type AiUi =
  | {
      type: "consent";
      id: number;
      /** Registered name. */
      ai: string;
      /** What the program says it is (not verified). */
      client: string;
      title: string;
      account: string;
      access: AiAccess;
      tab: AiTabAccess;
    }
  | {
      type: "approval";
      id: number;
      ai: string;
      place: "ai_terminal" | "user_tab";
      account: string;
      root: boolean;
      keys: boolean;
      /** "Become root" in the assistant's terminal (text: the command Cernux types). */
      become_root: boolean;
      text: string;
      reason: string;
      line: string | null;
      /** An earlier command started this shell: it may be on another server. */
      other_shell: boolean;
    };

/** The assistants' state in a tab. */
export interface AiTabStatus {
  session_id: string;
  state: "approval" | "asking" | "running" | "active";
  ais: { name: string; access: AiAccess; tab: AiTabAccess }[];
  /** This tab is the terminal of that assistant. */
  terminal_of: string | null;
  user_session: string;
}

export interface AiSetupStep {
  text: string;
  code: string | null;
}

/** An AI assistant asks the main window to open a connection (D43). */
export interface AiOpenRequest {
  id: number;
  /** Host id, or "p:" + manual connection id. */
  subject: string;
  as_root: boolean;
  /** The server is "Ask me" for this assistant: the user agrees before it connects. */
  ask?: boolean;
  ai: string;
  name: string;
  reason: string;
}

export interface AiSetupView {
  /** null: no key (make a new one). */
  setup: { exe: string; steps: AiSetupStep[]; bundle: boolean } | null;
  no_program: boolean;
}

export interface AiListening {
  listening: boolean;
  error: string | null;
}
