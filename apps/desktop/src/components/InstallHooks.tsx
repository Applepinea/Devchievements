import { useState } from "react";
import { installHooks } from "../ipc";
import { t, tf } from "../i18n";

/** Folder field with an install button; asks before writing into a shared folder. */
export default function InstallHooks({
  onInstalled,
  disabled = false,
}: {
  onInstalled: (repoPath: string) => void;
  disabled?: boolean;
}) {
  const [folder, setFolder] = useState("");
  const [shared, setShared] = useState<string | null>(null);
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);

  const run = async (allowShared: boolean) => {
    const path = folder.trim();
    if (!path) {
      setNotice(t("Enter the path to a repository."));
      return;
    }
    setBusy(true);
    setNotice("");
    try {
      const result = await installHooks(path, allowShared);
      if (result.status === "needsConfirmation") {
        setShared(result.folder);
        return;
      }
      setShared(null);
      setNotice(t("Installed. Commits in this repository are now captured."));
      onInstalled(path);
    } catch (e) {
      setNotice(
        tf("Install failed: {error}", { error: e instanceof Error ? e.message : String(e) }),
      );
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <div className="row">
        <input
          value={folder}
          aria-label={t("Repository folder")}
          onChange={(e) => {
            setFolder(e.target.value);
            setShared(null);
          }}
          placeholder={t("C:\\path\\to\\repo")}
        />
        <button onClick={() => void run(false)} disabled={disabled || busy}>
          {t("Install")}
        </button>
      </div>
      {shared === null ? null : (
        <div role="alert">
          <p>
            {tf("Git runs the hooks of this repository from {folder}. That folder is committed or used by other repositories too, so the hooks would also run there, and may show up as a change to commit.", { folder: shared })}
          </p>
          <div className="row">
            <button onClick={() => void run(true)} disabled={busy}>
              {t("Install there anyway")}
            </button>
            <button className="ghost" onClick={() => setShared(null)}>
              {t("Cancel")}
            </button>
          </div>
        </div>
      )}
      <p className="notice" role="status">{notice}</p>
    </>
  );
}
