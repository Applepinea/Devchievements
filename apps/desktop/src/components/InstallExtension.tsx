import { useEffect, useState } from "react";
import { includesExtension, openExtensionFolder } from "../ipc";
import { t } from "../i18n";

/** How to load the browser extension that ships with the app. */
export function InstallExtension() {
  const [included, setIncluded] = useState<boolean | null>(null);
  const [notice, setNotice] = useState("");

  useEffect(() => {
    includesExtension().then(setIncluded, () => setIncluded(false));
  }, []);

  if (included === null) return null;
  if (!included) {
    return (
      <p className="muted">
        {t("This version does not include the extension. The version from the project's GitHub releases does.")}
      </p>
    );
  }
  return (
    <>
      <ol className="steps">
        <li>{t("Open edge://extensions or chrome://extensions in the browser.")}</li>
        <li>{t("Turn on Developer mode.")}</li>
        <li>{t("Choose Load unpacked and pick the extension folder that ships with this app.")}</li>
      </ol>
      <button className="secondary" onClick={() => void openExtensionFolder().catch((e) => setNotice(String(e)))}>
        {t("Open the extension folder")}
      </button>
      {notice ? <p className="notice">{notice}</p> : null}
    </>
  );
}
