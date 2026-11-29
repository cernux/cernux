// Minimal i18n layer: English first (spec §2.3), ready for more locales.
// Add a locale by copying `en` and registering it in `locales`.

const en = {
  appName: "Cernux",
  "setup.title": "Create your Cernux master password",
  "setup.explain":
    "This password protects Cernux's local data (inventories, settings, API keys). It is NOT your KeePass or Bitwarden password and NOT an online account.",
  "setup.warning":
    "If you lose it, the local data cannot be recovered. Your external password managers are not affected.",
  "setup.password": "Master password",
  "setup.confirm": "Confirm master password",
  "setup.mismatch": "The passwords do not match.",
  "setup.create": "Create and continue",
  "setup.hint": "Use a long, unique passphrase. Spaces and any characters are allowed.",
  "unlock.title": "Cernux is locked",
  "unlock.password": "Master password",
  "unlock.button": "Unlock",
  "unlock.forgot": "Forgot the password?",
  "unlock.resetExplain":
    "Resetting permanently deletes Cernux's local data (inventories, settings, pairings). External vaults are not changed. Type RESET to confirm.",
  "unlock.reset": "Erase local data",
  "unlock.locked.inactivity": "Locked after inactivity.",
  "unlock.locked.suspend": "Locked because the system was suspended.",
  "unlock.legacyImported":
    "SSH Client is now Cernux. Your data was copied from SSH Client's folder (left unchanged): unlock with the same master password.",
  "main.search": "Search IP, hostname, inventory…",
  "main.manual": "Manual connections",
  "main.recent": "Recent",
  "main.add": "Add",
  "main.import": "Import",
  "main.settings": "Settings",
  "main.lock": "Lock",
  "main.empty":
    "Drop text files here (inventories, YAML, JSON, CSV, logs…) to discover IP addresses, or add a manual connection.",
  "main.noTabs": "Select a host on the left to connect.",
  tagline: "Where hosts meet credentials.",
  "menu.connect": "Connect",
  "menu.connectRoot": "Connect as root (sudo)",
  "menu.otherCredential": "Select another credential",
  "menu.searchAll": "Search all allowed managers",
  "menu.sftp": "SFTP (files)",
  "menu.clear": "Clear associations",
  "menu.edit": "Edit",
  "menu.remove": "Remove",
  "menu.duplicate": "Duplicate",
} as const;

export type MsgKey = keyof typeof en;
const locales: Record<string, Partial<Record<MsgKey, string>>> = { en };
let current = "en";

export function setLocale(l: string) {
  if (locales[l]) current = l;
}

export function t(key: MsgKey): string {
  return locales[current]?.[key] ?? en[key];
}
