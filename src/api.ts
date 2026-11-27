// Thin typed wrappers over the backend IPC allowlist. No secret is ever read back.
import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AgentIdentityView,
  ConnectEvent,
  ConnectRequest,
  ConnectResponse,
  ImportReport,
  SyncReport,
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
  TermEvent,
  VaultStatus,
  AppErrorT,
} from "./types";

export function errorMessage(e: unknown): string {
  if (e && typeof e === "object" && "message" in e) return String((e as AppErrorT).message);
  return String(e);
}

export function isLockedError(e: unknown): boolean {
  return !!e && typeof e === "object" && (e as AppErrorT).kind === "locked";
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
  backupRestore: (masterPassword: string, backupPassword: string, path: string, restore: boolean) =>
    invoke<BackupSummary>("backup_restore", { masterPassword, backupPassword, path, restore }),

  stateGet: () => invoke<StateView>("state_get"),
  settingsUpdate: (settings: Settings) => invoke<void>("settings_update", { settings }),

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
  hostsKeep: (hostIds: string[]) => invoke<void>("hosts_keep", { hostIds }),
  inventoryRename: (id: string, name: string) => invoke<void>("inventory_rename", { id, name }),
  inventoryDelete: (id: string) => invoke<void>("inventory_delete", { id }),
  inventoryRemoveHosts: (inventoryId: string, hostIds: string[]) =>
    invoke<void>("inventory_remove_hosts", { inventoryId, hostIds }),

  hostUpdate: (
    hostId: string,
    patch: {
      port: number;
      hostname: string | null;
      label: string | null;
      username: string | null;
      sudo: SudoConfig;
      /** undefined = keep, null = forget */
      login_key?: LoginKey | null;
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
  }) => invoke<string>("provider_save", { input }),
  providerDelete: (id: string) => invoke<void>("provider_delete", { id }),
  providerForgetPairing: (id: string) => invoke<void>("provider_forget_pairing", { id }),
  providerStatus: (id: string) =>
    invoke<{ state: ProviderState; message: string | null; action: ProviderAction | null }>("provider_status", { id }),
  providerAuthenticate: (id: string, password: string | null) =>
    invoke<{ state: ProviderState; message: string | null }>("provider_authenticate", { id, password }),
  providerLock: (id: string) => invoke<void>("provider_lock", { id }),

  profileSave: (input: {
    id: string | null;
    name: string;
    context_id: string | null;
    address: string;
    port: number;
    username: string;
    auth: ProfileAuth;
    sudo: SudoConfig;
    /** undefined = keep, null = forget */
    login_key?: LoginKey | null;
    list_id?: string | null;
    new_list_name?: string | null;
  }) => invoke<string>("profile_save", { input }),
  profileDuplicate: (id: string) => invoke<string>("profile_duplicate", { id }),
  profileDelete: (id: string) => invoke<void>("profile_delete", { id }),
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

  sessionAttach: (sessionId: string, onEvent: (e: TermEvent) => void) => {
    const ch = new Channel<TermEvent>();
    ch.onmessage = onEvent;
    return invoke<void>("session_attach", { sessionId, onEvent: ch });
  },
  sessionInput: (sessionId: string, data: string) => invoke<void>("session_input", { sessionId, data }),
  sessionResize: (sessionId: string, cols: number, rows: number) => invoke<void>("session_resize", { sessionId, cols, rows }),
  sessionClose: (sessionId: string) => invoke<void>("session_close", { sessionId }),
  sessionList: () => invoke<SessionInfo[]>("session_list"),

  windowDetach: (sessionId: string, title: string) => invoke<void>("window_detach", { sessionId, title }),
  windowSession: () => invoke<string | null>("window_session"),
  windowReattach: () => invoke<void>("window_reattach"),
  windowCloseSelf: () => invoke<void>("window_close_self"),

  sessionPasswordCandidates: (sessionId: string) =>
    invoke<{ prompt: string | null; candidates: PasswordCandidate[] }>("session_password_candidates", { sessionId }),
  sessionSendPassword: (sessionId: string, providerId: string, credentialRef: string) =>
    invoke<void>("session_send_password", { sessionId, providerId, credentialRef }),

  sftpFromSession: (sessionId: string) => invoke<void>("sftp_from_session", { sessionId }),
  sftpOpenWindow: (sftpId: string) => invoke<void>("sftp_open_window", { sftpId }),
  sftpWindowInfo: () => invoke<SftpWindowInfo>("sftp_window_info"),
  sftpListRemote: (sftpId: string, path: string) => invoke<SftpListing>("sftp_list_remote", { sftpId, path }),
  sftpListLocal: (path: string) => invoke<SftpListing>("sftp_list_local", { path }),
  sftpMkdir: (sftpId: string, dir: string, name: string) => invoke<void>("sftp_mkdir", { sftpId, dir, name }),
  sftpRename: (sftpId: string, dir: string, from: string, to: string) => invoke<void>("sftp_rename", { sftpId, dir, from, to }),
  sftpRemove: (sftpId: string, dir: string, names: string[]) => invoke<void>("sftp_remove", { sftpId, dir, names }),
  sftpUpload: (sftpId: string, locals: string[], remoteDir: string, overwrite: boolean, onEvent: (e: TransferEvent) => void) => {
    const ch = new Channel<TransferEvent>();
    ch.onmessage = onEvent;
    return invoke<void>("sftp_upload", { sftpId, locals, remoteDir, overwrite, onEvent: ch });
  },
  sftpDownload: (
    sftpId: string,
    remoteDir: string,
    names: string[],
    localDir: string,
    overwrite: boolean,
    onEvent: (e: TransferEvent) => void,
  ) => {
    const ch = new Channel<TransferEvent>();
    ch.onmessage = onEvent;
    return invoke<void>("sftp_download", { sftpId, remoteDir, names, localDir, overwrite, onEvent: ch });
  },
};
