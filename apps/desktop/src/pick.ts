import { invoke } from "./ipc";

// The dialog plugin's JS API is a separate package; calling the command it exposes
// keeps the window free of another dependency.
async function open(options: Record<string, unknown>): Promise<string | null> {
  try {
    const picked = await invoke<string | { path?: string } | null>("plugin:dialog|open", {
      options: { multiple: false, ...options },
    });
    // A string on some plugin versions and { path } on others.
    return typeof picked === "string" ? picked : (picked?.path ?? null);
  } catch {
    return null;
  }
}

/** Ask for a file; null when the user cancels. */
export const pickFile = (extensions: string[]) =>
  open({ filters: [{ name: "Supported files", extensions }] });

/** Ask for a folder; null when the user cancels. */
export const pickFolder = () => open({ directory: true });
