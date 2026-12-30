// Thin typed wrappers over the backend IPC allowlist. No secret is ever read back.
import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AgentIdentityView,
  AiAccess,
  AiConfig,
  AiKind,
  AiListening,
  AiSetupView,
  AiTabAccess,
  AiTabStatus,
  ConnectEvent,
  ConnectRequest,
  EntryChoice,
  ConnectResponse,
  DialogInit,
  ImportReport,
  SyncReport,
  LiveSourceSpec,
  LiveTestResult,
  BackupSummary,
  PasswordCandidate,
  SftpListing,
  SftpWindowInfo,
  TransferEvent,
  LoginKey,
  ProfileAuth,
  ProviderKind,
  ProviderAction,
  ProviderState,
  SearchResult,
  SearchTarget,
  SessionInfo,
  Settings,
  StateView,
  SudoConfig,
  Target,
  TermEvent,
  TunnelInput,
  TunnelView,
  UpdateInfo,
  VaultStatus,
  AppErrorT,
  ListApply,
} from "./types";

export function errorMessage(e: unknown): string {
  if (e && typeof e === "object" && "message" in e) return String((e as AppErrorT).message);
  return String(e);
}

/** The backend's error kind ("invalid", "not_found", "locked"...), or null. */
export function errorKind(e: unknown): string | null {
  return e && typeof e === "object" && typeof (e as AppErrorT).kind === "string" ? (e as AppErrorT).kind : null;
}

export const api = {
  vaultStatus: () => invoke<VaultStatus>("vault_status"),
  vaultCreate: (password: string) => invoke<void>("vault_create", { password }),
  vaultUnlock: (password: string) => invoke<void>("vault_unlock", { password }),
  vaultLock: () => invoke<void>("vault_lock"),
  vaultChangePassword: (current: string, next: string) => invoke<void>("vault_change_password", { current, new: next }),
  vaultReset: (confirm: string) => invoke<void>("vault_reset", { confirm }),
  activity: () => invoke<void>("activity"),
  backupExport: (masterPassword: string, backupPassword: string, includeSecrets: boolean, path: string) =>
    invoke<void>("backup_export", { masterPassword, backupPassword, includeSecrets, path }),
  backupRestore: (masterPassword: string, backupPassword: string, path: string, restore: boolean, digest: string | null) =>
    invoke<BackupSummary>("backup_restore", { masterPassword, backupPassword, path, restore, digest }),

  stateGet: () => invoke<StateView>("state_get"),
  /** Only these settings change, over the latest ones (other windows may change others). */
  settingsPatch: (patch: Partial<Settings>) => invoke<void>("settings_patch", { patch }),
  /** The update found by the last check (main window). */
  updateStatus: () => invoke<UpdateInfo | null>("update_status"),
  /** "Check now": null when this is the latest version. */
  updateCheck: () => invoke<UpdateInfo | null>("update_check"),
  /** Download, verify, install and restart (returns only on failure). */
  updateInstall: () => invoke<void>("update_install"),
  /** What "Update and restart" closes (for its confirmation). */
  updateOpenWork: () => invoke<{ sessions: number; transfers: number; tunnels: number; windows: number; dialogs: number }>("update_open_work"),
  /** Why the last installation could not start (Windows; once, after the restart). */
  updateTakeFailure: () => invoke<string | null>("update_take_failure"),
  uiSetCollapsed: (ids: string[]) => invoke<void>("ui_set_collapsed", { ids }),

  contextCreate: (name: string) => invoke<string>("context_create", { name }),
  contextUpdate: (id: string, name: string, allowedProviders: string[] | null) =>
    invoke<void>("context_update", { id, name, allowedProviders }),
  contextDelete: (id: string) => invoke<void>("context_delete", { id }),

  importFile: (
    bytes: Uint8Array,
    meta: {
      file_name: string;
      inventory_id?: string | null;
      context_id?: string | null;
      new_context_name?: string | null;
      inventory_name?: string | null;
      replace?: boolean;
    },
  ) =>
    invoke<ImportReport>("inventory_import", bytes, {
      headers: { "x-import-meta": encodeURIComponent(JSON.stringify(meta)) },
    }),
  importPath: (
    path: string,
    meta: {
      inventory_id?: string | null;
      context_id?: string | null;
      new_context_name?: string | null;
      inventory_name?: string | null;
      replace?: boolean;
    },
  ) => invoke<ImportReport>("inventory_import_path", { path, meta: { file_name: "", ...meta } }),
  sourceSync: (inventoryId: string, sourceId: string) => invoke<SyncReport>("source_sync", { inventoryId, sourceId }),
  sourceRemove: (inventoryId: string, sourceId: string) => invoke<void>("source_remove", { inventoryId, sourceId }),
  liveSourceTest: (spec: LiveSourceSpec, token: string | null) => invoke<LiveTestResult>("live_source_test", { spec, token }),
  liveSourceSave: (spec: LiveSourceSpec, token: string | null) => invoke<[string, string]>("live_source_save", { spec, token }),
  liveSourceSync: (inventoryId: string, sourceId: string) => invoke<SyncReport>("live_source_sync", { inventoryId, sourceId }),
  liveSourceRemove: (inventoryId: string, sourceId: string) => invoke<void>("live_source_remove", { inventoryId, sourceId }),
  hostsKeep: (hostIds: string[]) => invoke<void>("hosts_keep", { hostIds }),
  inventoryRename: (id: string, name: string) => invoke<void>("inventory_rename", { id, name }),
  inventoryDelete: (id: string) => invoke<void>("inventory_delete", { id }),
  inventoryRemoveHosts: (inventoryId: string, hostIds: string[]) =>
    invoke<void>("inventory_remove_hosts", { inventoryId, hostIds }),
  /** The same settings for every host and manual connection of a list; returns how many. */
  inventoryApply: (inventoryId: string, apply: ListApply) => invoke<number>("inventory_apply", { inventoryId, apply }),

  hostUpdate: (
    hostId: string,
    patch: {
      port: number;
      hostname: string | null;
      label: string | null;
      username: string | null;
      /** undefined = keep */
      sudo?: SudoConfig;
      /** undefined = keep, null = forget */
      login_key?: LoginKey | null;
      /** undefined = keep, null = none (searched when connecting) */
      entry?: EntryChoice | null;
      /** The assistants changed; the others keep theirs. */
      ai?: Record<string, AiConfig>;
    },
  ) => invoke<void>("host_update", { hostId, patch }),
  hostSetSudo: (hostId: string, sudo: SudoConfig) => invoke<void>("host_set_sudo", { hostId, sudo }),
  hostRemove: (hostId: string) => invoke<void>("host_remove", { hostId }),
  hostClearAssociations: (hostId: string) => invoke<void>("host_clear_associations", { hostId }),
  associationConfirm: (hostId: string, providerId: string, credentialRef: string, title: string | null, remember = true) =>
    invoke<void>("association_confirm", { hostId, providerId, credentialRef, title, remember }),

  credentialsSearch: (target: SearchTarget, scope: "associated" | "all_allowed", skip: string[]) =>
    invoke<SearchResult>("credentials_search", { target, scope, skip }),

  providerSave: (input: {
    id: string | null;
    kind: ProviderKind;
    name: string;
    enabled: boolean;
    endpoint: string | null;
    server_url: string | null;
    cli_path: string | null;
    ca_cert_path: string | null;
    use_system_ca: boolean;
    remember_master_password: boolean;
    client_id: string | null;
    client_secret: string | null;
    account?: string | null;
    vault?: string | null;
    key_path?: string | null;
  }) => invoke<string>("provider_save", { input }),
  providerDelete: (id: string) => invoke<void>("provider_delete", { id }),
  /** Password managers found on this computer (KeePassXC running, bw/op/passbolt installed). */
  providersDetect: () => invoke<ProviderKind[]>("providers_detect"),
  providerForgetPairing: (id: string) => invoke<void>("provider_forget_pairing", { id }),
  providerStatus: (id: string) =>
    invoke<{ state: ProviderState; message: string | null; action: ProviderAction | null }>("provider_status", { id }),
  /** Forget that a manager did not answer: its next use tries it again. */
  providerRetry: (id: string) => invoke<void>("provider_retry", { id }),
  providerAuthenticate: (id: string, password: string | null) =>
    invoke<{ state: ProviderState; message: string | null }>("provider_authenticate", { id, password }),
  providerLock: (id: string) => invoke<void>("provider_lock", { id }),

  profileSave: (input: {
    id: string | null;
    name: string;
    context_id: string | null;
    address: string;
    port: number;
    /** undefined = keep (existing connections) */
    username?: string;
    auth?: ProfileAuth;
    sudo?: SudoConfig;
    /** undefined = keep, null = forget */
    login_key?: LoginKey | null;
    list_id?: string | null;
    new_list_name?: string | null;
    /** The assistants changed; the others keep theirs. */
    ai?: Record<string, AiConfig>;
  }) => invoke<string>("profile_save", { input }),
  /** Remember the entry that worked for a manual connection (login, or a key's passphrase). */
  profileRememberEntry: (profileId: string, providerId: string, credentialRef: string, passphrase: boolean) =>
    invoke<void>("profile_remember_entry", { profileId, providerId, credentialRef, passphrase }),
  profileDuplicate: (id: string) => invoke<string>("profile_duplicate", { id }),
  profileDelete: (id: string) => invoke<void>("profile_delete", { id }),
  /** Save (or forget, with null) a manual connection's password in Cernux (D34). */
  profileSetPassword: (id: string, password: string | null) => invoke<void>("profile_set_password", { id, password }),
  /** Answer to "save the password you typed?": manager, Cernux, both, or never ask again. */
  passwordSave: (token: string, providerId: string | null, app: boolean, never: boolean) =>
    invoke<void>("password_save", { token, providerId, app, never }),
  knownHostRemove: (scope: string, host: string, port: number) => invoke<void>("known_host_remove", { scope, host, port }),
  agentIdentities: () => invoke<AgentIdentityView[]>("agent_identities"),

  connectStart: (request: ConnectRequest, onEvent: (e: ConnectEvent) => void) => {
    const ch = new Channel<ConnectEvent>();
    ch.onmessage = onEvent;
    return invoke<string>("connect_start", { request, onEvent: ch });
  },
  connectRespond: (requestId: string, response: ConnectResponse) =>
    invoke<void>("connect_respond", { requestId, response }),
  connectCancel: (connectId: string) => invoke<void>("connect_cancel", { connectId }),
  /** Does an SSH server answer at this host's address now (D50)? Nothing else is sent. Rejects
   * when the host or connection no longer exists. */
  hostProbe: (target: Target) => invoke<{ ok: boolean; message: string }>("host_probe", { target }),

  sessionAttach: (sessionId: string, onEvent: (e: TermEvent) => void) => {
    const ch = new Channel<TermEvent>();
    ch.onmessage = onEvent;
    return invoke<void>("session_attach", { sessionId, onEvent: ch });
  },
  sessionInput: (sessionId: string, data: string) => invoke<void>("session_input", { sessionId, data }),
  dialogTakePaths: () => invoke<string[]>("dialog_take_paths"),
  sourcesReportsTake: () => invoke<SyncReport[]>("sources_reports_take"),
  /** Flow control: `bytes` of live output (the `n` of data events) were processed by the terminal. */
  sessionAck: (sessionId: string, bytes: number) => invoke<void>("session_ack", { sessionId, bytes }),
  sessionResize: (sessionId: string, cols: number, rows: number) => invoke<void>("session_resize", { sessionId, cols, rows }),
  sessionClose: (sessionId: string) => invoke<void>("session_close", { sessionId }),
  /** "Become root" in an open tab; resolves with what happened when it ends. */
  /** `confirmed`: the user was told that the tab may be on another server (error "confirm"). */
  sessionBecomeRoot: (sessionId: string, confirmed: boolean) => invoke<string>("session_become_root", { sessionId, confirmed }),
  sessionList: () => invoke<SessionInfo[]>("session_list"),

  /** `background`: the terminal's "#rrggbb" background, shown while the new window loads. */
  windowDetach: (sessionId: string, title: string, atCursor = false, background?: string, unfocused = false) =>
    invoke<void>("window_detach", {
      sessionId,
      title,
      atCursor,
      background: /^#[0-9a-f]{6}$/i.test(background ?? "") ? background : null,
      unfocused,
    }),
  /** Detached window: its tab handle is dragged ("move"), dropped ("drop": true = re-attached) or not ("cancel"). */
  windowTabDrag: (phase: "move" | "drop" | "cancel") => invoke<boolean>("window_tab_drag", { phase }),
  windowSession: () => invoke<string | null>("window_session"),
  windowReattach: () => invoke<void>("window_reattach"),
  /** Terminal window: its session can connect again when it ends (D50). */
  windowCanReconnect: () => invoke<boolean>("window_can_reconnect"),
  /** Terminal window: its ended session connects again through the main window (now: Enter; else lost: wait). */
  windowReconnect: (now: boolean) => invoke<void>("window_reconnect", { now }),
  /** Main window: a terminal window's ended session is (no longer) trying to connect again. */
  windowSessionWaiting: (sessionId: string, waiting: boolean) => invoke<void>("window_session_waiting", { sessionId, waiting }),
  /** Main window: the new session takes the window of the ended one it replaces (false: no such window). */
  windowSessionSwap: (oldId: string, newId: string) => invoke<boolean>("window_session_swap", { oldId, newId }),
  /** "Separate windows" mode (remembered in the vault). */
  uiSetWindowMode: (enabled: boolean) => invoke<void>("ui_set_window_mode", { enabled }),
  windowModeGet: () => invoke<boolean>("window_mode_get"),
  /** Main window size: only the sidebar (width in logical pixels) or the normal layout. */
  mainWindowLayout: (sidebarOnly: boolean, width: number) => invoke<void>("main_window_layout", { sidebarOnly, width }),
  windowsReattachAll: () => invoke<void>("windows_reattach_all"),
  /** Separate-windows mode: arrange the windows (all = "Organize windows"; otherwise only the
   * windows without a remembered place). `order`: session ids in tab order. */
  windowsArrange: (all: boolean, order: string[], sidebarWidth: number) => invoke<void>("windows_arrange", { all, order, sidebarWidth }),
  /** Where the tab bar is (logical px in the main window's content; null: no tab bar). */
  mainTabbarRect: (rect: [number, number, number, number] | null) => invoke<void>("main_tabbar_rect", { rect }),
  /** Detached windows can be re-attached by dragging their title bar (Windows, Linux/X11). */
  windowDragSupport: () => invoke<boolean>("window_drag_support"),
  /** Open (or focus) a dialog window: settings, import (with dropped files), host / profile editor. */
  dialogOpen: (kind: "settings" | "import" | "tunnels" | "host" | "profile", id: string | null = null, paths: string[] | null = null) =>
    invoke<void>("dialog_open", { kind, id, paths }),
  dialogInit: () => invoke<DialogInit>("dialog_init"),
  windowCloseSelf: () => invoke<void>("window_close_self"),

  sessionPasswordCandidates: (sessionId: string) =>
    invoke<{ prompt: string | null; candidates: PasswordCandidate[] }>("session_password_candidates", { sessionId }),
  sessionSendPassword: (sessionId: string, providerId: string, credentialRef: string) =>
    invoke<void>("session_send_password", { sessionId, providerId, credentialRef }),
  /** "Become root" bar: remember the entry that opened the root shell (true), or close the bar. */
  sessionSudoAnswer: (sessionId: string, remember: boolean) => invoke<void>("session_sudo_answer", { sessionId, remember }),

  /** AI assistants (D43): each tab's state (main window: all; a terminal window: its own). */
  aiStatus: () => invoke<AiTabStatus[]>("ai_status"),
  aiConsent: (sessionId: string, id: number, answer: { allow: boolean; access: AiAccess; tab: AiTabAccess; never: boolean }) =>
    invoke<void>("ai_consent", { sessionId, id, answer }),
  aiApprove: (sessionId: string, id: number, run: boolean) => invoke<void>("ai_approve", { sessionId, id, run }),
  aiOpenDone: (id: number) => invoke<void>("ai_open_done", { id }),
  /** Refuse what is asked and press Ctrl+C in what runs (an assistant's tab: that assistant only). */
  aiStop: (sessionId: string) => invoke<void>("ai_stop", { sessionId }),
  /** The session is asked again next time (an assistant's tab: that assistant only). */
  aiRevoke: (sessionId: string) => invoke<void>("ai_revoke", { sessionId }),
  aiListening: () => invoke<AiListening>("ai_listening"),
  aiClientAdd: (kind: AiKind, name: string) => invoke<string>("ai_client_add", { kind, name }),
  aiClientUpdate: (id: string, change: { name?: string; enabled?: boolean }) =>
    invoke<void>("ai_client_update", { id, name: change.name ?? null, enabled: change.enabled ?? null }),
  aiClientNewKey: (id: string) => invoke<void>("ai_client_new_key", { id }),
  aiClientRemove: (id: string) => invoke<void>("ai_client_remove", { id }),
  /** Setup instructions (they contain the assistant's key). */
  aiClientSetup: (id: string) => invoke<AiSetupView>("ai_client_setup", { id }),
  aiBundleSave: (id: string, path: string) => invoke<void>("ai_bundle_save", { id, path }),

  /** Tunnels (D52): the Tunnels window. "tunnels-changed" says when to ask again. */
  tunnelsList: () => invoke<TunnelView[]>("tunnels_list"),
  tunnelSave: (input: TunnelInput) => invoke<string>("tunnel_save", { input }),
  tunnelRemove: (id: string) => invoke<void>("tunnel_remove", { id }),
  tunnelStart: (id: string) => invoke<void>("tunnel_start", { id }),
  tunnelStop: (id: string) => invoke<void>("tunnel_stop", { id }),
  /** The main window asks what a tunnel that "needs you" waits for. */
  tunnelAnswer: (id: string) => invoke<void>("tunnel_answer", { id }),
  /** `wanted` if it is free on this computer, else the next free port. */
  tunnelFreePort: (wanted: number) => invoke<number | null>("tunnel_free_port", { wanted }),
  /** Start Cernux when the user signs in to this computer (kept by the system, not the vault). */
  autostartGet: () => invoke<boolean>("autostart_get"),
  autostartSet: (on: boolean) => invoke<void>("autostart_set", { on }),

  sftpFromSession: (sessionId: string) => invoke<void>("sftp_from_session", { sessionId }),
  sftpOpenWindow: (sftpId: string) => invoke<void>("sftp_open_window", { sftpId }),
  /** Close an SFTP connection whose window will not be opened (cancelled as it became ready). */
  sftpDiscard: (sftpId: string) => invoke<void>("sftp_discard", { sftpId }),
  sftpWindowInfo: () => invoke<SftpWindowInfo>("sftp_window_info"),
  /** Remember the folders shown for this host (encrypted vault). */
  sftpSavePaths: (sftpId: string, local: string | null, remote: string | null) =>
    invoke<void>("sftp_save_paths", { sftpId, local, remote }),
  sftpListRemote: (sftpId: string, path: string) => invoke<SftpListing>("sftp_list_remote", { sftpId, path }),
  sftpListLocal: (path: string) => invoke<SftpListing>("sftp_list_local", { path }),
  sftpMkdir: (sftpId: string, dir: string, name: string) => invoke<void>("sftp_mkdir", { sftpId, dir, name }),
  sftpRename: (sftpId: string, dir: string, from: string, to: string) => invoke<void>("sftp_rename", { sftpId, dir, from, to }),
  sftpRemove: (sftpId: string, dir: string, names: string[]) => invoke<void>("sftp_remove", { sftpId, dir, names }),
  /** Copy local files/folders into a server folder; `transferId` identifies it for sftpCancel. */
  sftpUpload: (sftpId: string, locals: string[], remoteDir: string, overwrite: boolean, transferId: string, onEvent: (e: TransferEvent) => void) => {
    const ch = new Channel<TransferEvent>();
    ch.onmessage = onEvent;
    return invoke<void>("sftp_upload", { sftpId, locals, remoteDir, overwrite, transferId, onEvent: ch });
  },
  /** Delete local files (SFTP window): to the Recycle Bin / Trash, or permanently. */
  sftpDeleteLocal: (dir: string, names: string[], permanent: boolean) => invoke<void>("sftp_delete_local", { dir, names, permanent }),
  /** New local folder (SFTP window). */
  sftpMkdirLocal: (dir: string, name: string) => invoke<void>("sftp_mkdir_local", { dir, name }),
  /** Rename a local file/folder (SFTP window; never replaces an existing item). */
  sftpRenameLocal: (dir: string, from: string, to: string) => invoke<void>("sftp_rename_local", { dir, from, to }),
  /** Stop a running transfer (false: it had already ended). */
  sftpCancel: (sftpId: string, transferId: string) => invoke<boolean>("sftp_cancel", { sftpId, transferId }),
  /** Add a folder to this host's recent folders of one side (or remove it); returns the list. */
  sftpRecent: (sftpId: string, side: "local" | "remote", path: string, remove: boolean) =>
    invoke<string[]>("sftp_recent", { sftpId, side, path, remove }),
  sftpDownload: (
    sftpId: string,
    remoteDir: string,
    names: string[],
    localDir: string,
    overwrite: boolean,
    transferId: string,
    onEvent: (e: TransferEvent) => void,
  ) => {
    const ch = new Channel<TransferEvent>();
    ch.onmessage = onEvent;
    return invoke<void>("sftp_download", { sftpId, remoteDir, names, localDir, overwrite, transferId, onEvent: ch });
  },
  /** Open a file of this computer with its default application (D45). */
  sftpOpenLocal: (dir: string, name: string) => invoke<void>("sftp_open_local", { dir, name }),
  /** Open a server file: a read-only copy on this computer, opened with its default application
   * (progress like a download). "folder": it is a folder (a link to one), show it instead;
   * "too_big": nothing copied, ask the user and call again with `allowUpTo` = that size. */
  sftpOpenRemote: (sftpId: string, dir: string, name: string, allowUpTo: number, transferId: string, onEvent: (e: TransferEvent) => void) => {
    const ch = new Channel<TransferEvent>();
    ch.onmessage = onEvent;
    return invoke<{ type: "opened" | "cancelled" | "folder" } | { type: "too_big"; size: number }>("sftp_open_remote", {
      sftpId,
      dir,
      name,
      allowUpTo,
      transferId,
      onEvent: ch,
    });
  },
};
