import { t } from "../i18n";
import { pickFolder } from "../pick";

/** A repository folder, typed or chosen in the Windows dialog. */
export default function FolderField({
  value,
  onChange,
}: {
  value: string;
  onChange: (folder: string) => void;
}) {
  return (
    <>
      <input
        className="path"
        value={value}
        aria-label={t("Repository folder")}
        onChange={(e) => onChange(e.target.value)}
        placeholder={t("C:\\path\\to\\repo")}
      />
      <button
        className="secondary"
        onClick={() => void pickFolder().then((folder) => folder && onChange(folder))}
      >
        {t("Browse…")}
      </button>
    </>
  );
}
