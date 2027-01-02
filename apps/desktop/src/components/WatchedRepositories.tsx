import { useCallback, useEffect, useState } from "react";
import {
  getSettings,
  installHooks,
  uninstallHooks,
  watchedRepositories,
  type WatchedRepository,
} from "../ipc";
import { t, tf } from "../i18n";
import InstallHooks from "./InstallHooks";

function stateText(state: WatchedRepository["state"]): string {
  if (state === "installed") return t("Recording new commits");
  if (state === "incomplete") return t("Hooks missing or replaced");
  return t("Folder not found");
}

/** Where the hooks are installed, and the only place to remove them. */
export default function WatchedRepositories() {
  const [repos, setRepos] = useState<WatchedRepository[]>([]);
  const [hideNames, setHideNames] = useState(true);
  const [notice, setNotice] = useState("");

  const fail = (e: unknown) => setNotice(e instanceof Error ? e.message : String(e));
  const load = useCallback(async () => {
    const [list, settings] = await Promise.all([watchedRepositories(), getSettings()]);
    setRepos(list);
    setHideNames(settings.privacy === "privacy");
  }, []);

  useEffect(() => {
    load().catch(fail);
  }, [load]);

  const repair = async (path: string) => {
    setNotice("");
    try {
      // Listed because the user already agreed to this folder.
      await installHooks(path, true);
      await load();
    } catch (e) {
      fail(e);
    }
  };

  const remove = async (path: string) => {
    setNotice("");
    try {
      const left = await uninstallHooks(path);
      setNotice(
        left.length === 0
          ? t("Hooks removed. What was already recorded stays.")
          : tf("Left in place because it was edited by hand: {files}", { files: left.join(", ") }),
      );
      await load();
    } catch (e) {
      fail(e);
    }
  };

  return (
    <>
      <h3>{t("Record new commits")}</h3>
      <p className="muted">
        {t("Installs a small Git hook in the repository. A hook you already have keeps running.")}
      </p>
      <InstallHooks onInstalled={() => void load().catch(fail)} />
      {repos.length === 0 ? null : (
        <ul className="list">
          {repos.map((repo, index) => (
            <li key={repo.path} className="row spread">
              <span>
                <span className="mono">
                  {hideNames ? tf("Repository {n}", { n: index + 1 }) : repo.path}
                </span>{" "}
                <span className={repo.state === "installed" ? "muted" : "error"}>
                  {stateText(repo.state)}
                </span>
              </span>
              <span className="row">
                {repo.state === "incomplete" ? (
                  <button onClick={() => void repair(repo.path)}>{t("Repair")}</button>
                ) : null}
                <button className="ghost" onClick={() => void remove(repo.path)}>
                  {repo.state === "missing" ? t("Remove from list") : t("Remove hooks")}
                </button>
              </span>
            </li>
          ))}
        </ul>
      )}
      <p className="notice" role="status">{notice}</p>
    </>
  );
}
